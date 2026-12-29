// SPDX-FileCopyrightText: 2026 John Rudolf Lewis (N0YPR)
// SPDX-License-Identifier: GPL-3.0-or-later
//! One UDP link to the radio. The radio has three (control, CI-V, audio), each its own port
//! and each run the same way:
//!
//! * a handshake gives both ends each other's session id;
//! * both ends ping each other, and a link that goes quiet is dead;
//! * data packets carry a sequence number and are kept for a while after sending, so the radio
//!   can ask for one again, as it does when Wi-Fi drops one;
//! * received data packets are put back in order and missing ones asked for again; one that
//!   never comes is given up on after [`HOLD`], so audio keeps flowing.
//!
//! A thread per link reads the socket and does the housekeeping; data comes out of a channel in
//! order. The channel closes when the link dies.

use super::wire::{self, kind, Header, Ids};
use super::IcomError;
use std::collections::{HashMap, VecDeque};
use std::net::{SocketAddr, UdpSocket};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Receiver, Sender};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

/// How long a missing packet is waited for before the ones after it are let through.
pub const HOLD: Duration = Duration::from_millis(100);
/// How long sent data packets are kept for the radio to ask for again.
const KEEP: Duration = Duration::from_secs(3);
/// How often we ping.
const PING_EVERY: Duration = Duration::from_millis(500);
/// A link that has heard nothing at all for this long is dead.
const DEAD_AFTER: Duration = Duration::from_secs(5);
/// Keep-alives on a link that sends them: often while there is traffic, then slowly.
const IDLE_BUSY: Duration = Duration::from_millis(100);
const IDLE_QUIET: Duration = Duration::from_secs(1);
const QUIET_AFTER: Duration = Duration::from_secs(1);

/// A connected link. Cloning shares it; [`close`](Self::close) says goodbye to the radio.
#[derive(Clone)]
pub struct Link {
    inner: Arc<Inner>,
}

struct Inner {
    name: &'static str,
    sock: UdpSocket,
    ids: Mutex<Ids>,
    tx: Mutex<Sent>,
    closed: AtomicBool,
}

/// Our side of the sequence numbers.
struct Sent {
    next: u16,
    history: VecDeque<(u16, Vec<u8>, Instant)>,
    last_data: Option<Instant>,
}

impl Link {
    /// Connect to `remote` and handshake within `timeout`. With `keepalive`, idle packets go out
    /// while nothing else does (the control and CI-V links; audio has its own traffic).
    pub fn connect(name: &'static str, remote: SocketAddr, timeout: Duration, keepalive: bool) -> Result<(Link, Receiver<Vec<u8>>), IcomError> {
        let any: SocketAddr = if remote.is_ipv4() { "0.0.0.0:0" } else { "[::]:0" }.parse().unwrap();
        let sock = UdpSocket::bind(any).map_err(|e| IcomError::Network(format!("{name}: {e}")))?;
        sock.connect(remote).map_err(|e| IcomError::Network(format!("{name}: {e}")))?;
        sock.set_read_timeout(Some(Duration::from_millis(20))).map_err(|e| IcomError::Network(e.to_string()))?;
        let local = sock.local_addr().map_err(|e| IcomError::Network(e.to_string()))?;
        let mut ids = Ids { local: wire::local_id(local), remote: 0 };

        // Handshake: are you there -> I am here (their id) -> are you ready -> ready.
        let deadline = Instant::now() + timeout;
        let mut buf = [0u8; 1600];
        let mut step = kind::ARE_YOU_THERE;
        let mut last_ask = Instant::now() - Duration::from_secs(1);
        while step != 0 {
            if Instant::now() > deadline {
                return Err(IcomError::Timeout(format!("{name}: no answer from the radio at {remote}")));
            }
            if last_ask.elapsed() >= Duration::from_millis(250) {
                let seq = if step == kind::ARE_YOU_THERE { 0 } else { 1 };
                let p = wire::control(step, seq, ids);
                let _ = sock.send(&p);
                let _ = sock.send(&p);
                last_ask = Instant::now();
            }
            let Ok(n) = sock.recv(&mut buf) else { continue };
            let Some(h) = Header::parse(&buf[..n]).filter(|_| n == wire::HEADER) else { continue };
            match (step, h.kind) {
                (kind::ARE_YOU_THERE, kind::I_AM_HERE) => {
                    ids.remote = h.sender;
                    step = kind::ARE_YOU_READY;
                    last_ask = Instant::now() - Duration::from_secs(1);
                }
                (kind::ARE_YOU_READY, kind::ARE_YOU_READY) => step = 0,
                _ => {}
            }
        }

        let link = Link {
            inner: Arc::new(Inner {
                name,
                sock,
                ids: Mutex::new(ids),
                tx: Mutex::new(Sent { next: 1, history: VecDeque::new(), last_data: None }),
                closed: AtomicBool::new(false),
            }),
        };
        let (out, rx) = mpsc::channel();
        let l = link.clone();
        std::thread::Builder::new()
            .name(format!("icom-{name}"))
            .spawn(move || l.run(out, keepalive))
            .map_err(|e| IcomError::Network(e.to_string()))?;
        Ok((link, rx))
    }

    pub fn ids(&self) -> Ids {
        *self.inner.ids.lock().unwrap()
    }

    /// The radio may renumber the control link when it opens the others.
    pub fn set_ids(&self, ids: Ids) {
        *self.inner.ids.lock().unwrap() = ids;
    }

    /// Send a data packet built by `build` (given the current ids), numbering it and keeping it
    /// in case the radio asks for it again.
    pub fn send_data(&self, build: impl FnOnce(Ids) -> Vec<u8>) -> Result<(), IcomError> {
        let mut p = build(self.ids());
        let mut tx = self.inner.tx.lock().unwrap();
        let seq = tx.next;
        tx.next = tx.next.wrapping_add(1);
        wire::set_seq(&mut p, seq);
        let now = Instant::now();
        if !wire::is_idle(&p) {
            tx.last_data = Some(now);
        }
        while tx.history.front().is_some_and(|(_, _, t)| now - *t > KEEP) {
            tx.history.pop_front();
        }
        self.inner.sock.send(&p).map_err(|e| IcomError::Network(format!("{}: {e}", self.inner.name)))?;
        tx.history.push_back((seq, p, now));
        Ok(())
    }

    /// Say goodbye and stop the link's thread.
    pub fn close(&self) {
        if !self.inner.closed.swap(true, Ordering::SeqCst) {
            let p = wire::control(kind::DISCONNECT, 0, self.ids());
            let _ = self.inner.sock.send(&p);
            let _ = self.inner.sock.send(&p);
        }
    }

    pub fn is_closed(&self) -> bool {
        self.inner.closed.load(Ordering::SeqCst)
    }

    /// The link's thread: read, answer, reorder, keep alive.
    fn run(self, out: Sender<Vec<u8>>, keepalive: bool) {
        let mut buf = [0u8; 1600];
        let mut order = Reorder::default();
        let mut heard = Instant::now();
        let mut pinged = Instant::now() - PING_EVERY;
        let mut ping_seq: u16 = 0;
        let mut idled = Instant::now();
        while !self.is_closed() {
            let now = Instant::now();
            if now - heard > DEAD_AFTER {
                log::warn(self.inner.name, "the radio stopped answering");
                self.inner.closed.store(true, Ordering::SeqCst);
                break;
            }
            if now - pinged >= PING_EVERY {
                let token = [rand_byte(), ping_seq as u8, (ping_seq >> 8) as u8, 0x06];
                let _ = self.inner.sock.send(&wire::ping(ping_seq, self.ids(), false, token));
                ping_seq = ping_seq.wrapping_add(1);
                pinged = now;
            }
            if keepalive {
                let busy = self.inner.tx.lock().unwrap().last_data.is_some_and(|t| now - t < QUIET_AFTER);
                if now - idled >= if busy { IDLE_BUSY } else { IDLE_QUIET } {
                    let _ = self.send_data(|ids| wire::control(kind::DATA, 0, ids));
                    idled = now;
                }
            }
            for p in order.poll(now) {
                if !wire::is_idle(&p) && out.send(p).is_err() {
                    return;
                }
            }

            let Ok(n) = self.inner.sock.recv(&mut buf) else { continue };
            let p = &buf[..n];
            let Some(h) = Header::parse(p) else { continue };
            heard = Instant::now();
            if let Some((seq, token, reply)) = wire::parse_ping(p) {
                if !reply {
                    let _ = self.inner.sock.send(&wire::ping(seq, self.ids(), true, token));
                }
                continue;
            }
            match h.kind {
                kind::RETRANSMIT => {
                    for seq in wire::retransmit_request(p).unwrap_or_default() {
                        self.resend(seq);
                    }
                }
                kind::DATA => {
                    let (ready, ask) = order.push(h.seq, p.to_vec(), heard);
                    if let Some((first, last)) = ask {
                        let r = wire::build_retransmit(first, last, self.ids());
                        let _ = self.inner.sock.send(&r);
                        let _ = self.inner.sock.send(&r);
                    }
                    for p in ready {
                        if !wire::is_idle(&p) && out.send(p).is_err() {
                            return;
                        }
                    }
                }
                kind::DISCONNECT => {
                    log::warn(self.inner.name, "the radio closed the link");
                    self.inner.closed.store(true, Ordering::SeqCst);
                }
                _ => {}
            }
        }
    }

    /// Send `seq` again, or, if it is too old to have kept, an idle packet in its place so the
    /// radio stops waiting for it.
    fn resend(&self, seq: u16) {
        let p = {
            let tx = self.inner.tx.lock().unwrap();
            tx.history.iter().rev().find(|(s, _, _)| *s == seq).map(|(_, p, _)| p.clone())
        };
        let p = p.unwrap_or_else(|| wire::control(kind::DATA, seq, self.ids()));
        let _ = self.inner.sock.send(&p);
        let _ = self.inner.sock.send(&p);
    }
}

/// Puts received data packets back in sequence order.
#[derive(Default)]
pub struct Reorder {
    next: Option<u16>,
    held: HashMap<u16, Vec<u8>>,
    /// When the current gap was first seen.
    gap_since: Option<Instant>,
}

impl Reorder {
    /// A packet arrived. Returns the packets now in order, and a range to ask for again when this
    /// one opened a gap.
    pub fn push(&mut self, seq: u16, p: Vec<u8>, now: Instant) -> (Vec<Vec<u8>>, Option<(u16, u16)>) {
        let Some(next) = self.next else {
            self.next = Some(seq.wrapping_add(1));
            return (vec![p], None);
        };
        let ahead = seq.wrapping_sub(next) as i16;
        if ahead < 0 {
            return (Vec::new(), None); // a duplicate, or a resend that came too late
        }
        if ahead as usize > 500 {
            // Far ahead: the radio started over. Follow it.
            self.held.clear();
            self.gap_since = None;
            self.next = Some(seq.wrapping_add(1));
            return (vec![p], None);
        }
        self.held.insert(seq, p);
        let ready = self.drain();
        let mut ask = None;
        if !self.held.is_empty() && self.gap_since.is_none() {
            self.gap_since = Some(now);
            ask = Some((self.next.unwrap(), seq.wrapping_sub(1)));
        }
        (ready, ask)
    }

    /// Give up on a gap that has waited [`HOLD`]: let the packets after it through.
    pub fn poll(&mut self, now: Instant) -> Vec<Vec<u8>> {
        match self.gap_since {
            Some(t) if now - t >= HOLD => {
                let next = self.next.unwrap();
                if let Some(&first) = self.held.keys().min_by_key(|&&s| s.wrapping_sub(next)) {
                    self.next = Some(first);
                }
                let ready = self.drain();
                self.gap_since = (!self.held.is_empty()).then_some(now);
                ready
            }
            _ => Vec::new(),
        }
    }

    fn drain(&mut self) -> Vec<Vec<u8>> {
        let mut out = Vec::new();
        let mut next = self.next.unwrap();
        while let Some(p) = self.held.remove(&next) {
            out.push(p);
            next = next.wrapping_add(1);
        }
        self.next = Some(next);
        if self.held.is_empty() {
            self.gap_since = None;
        }
        out
    }
}

fn rand_byte() -> u8 {
    use std::hash::{BuildHasher, Hasher};
    let mut h = std::collections::hash_map::RandomState::new().build_hasher();
    h.write_u128(Instant::now().elapsed().as_nanos());
    h.finish() as u8
}

/// The link's few messages go to stderr, as the rest of the server's do.
mod log {
    pub fn warn(link: &str, msg: &str) {
        eprintln!("icom {link}: {msg}");
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn pkt(seq: u16) -> Vec<u8> {
        vec![seq as u8]
    }

    #[test]
    fn in_order_packets_pass_straight_through() {
        let mut r = Reorder::default();
        let t = Instant::now();
        for s in [10u16, 11, 12] {
            assert_eq!(r.push(s, pkt(s), t), (vec![pkt(s)], None));
        }
    }

    #[test]
    fn a_gap_is_asked_for_and_filled() {
        let mut r = Reorder::default();
        let t = Instant::now();
        r.push(1, pkt(1), t);
        assert_eq!(r.push(4, pkt(4), t), (vec![], Some((2, 3))));
        assert_eq!(r.push(5, pkt(5), t), (vec![], None), "asked once per gap");
        assert_eq!(r.push(2, pkt(2), t).0, vec![pkt(2)]);
        assert_eq!(r.push(3, pkt(3), t).0, vec![pkt(3), pkt(4), pkt(5)]);
        assert_eq!(r.push(3, pkt(3), t).0, Vec::<Vec<u8>>::new(), "a duplicate resend is dropped");
    }

    #[test]
    fn a_packet_that_never_comes_is_given_up_on() {
        let mut r = Reorder::default();
        let t = Instant::now();
        r.push(1, pkt(1), t);
        r.push(3, pkt(3), t);
        assert!(r.poll(t + HOLD / 2).is_empty());
        assert_eq!(r.poll(t + HOLD), vec![pkt(3)]);
        assert_eq!(r.push(4, pkt(4), t + HOLD).0, vec![pkt(4)]);
        assert_eq!(r.push(2, pkt(2), t + HOLD).0, Vec::<Vec<u8>>::new(), "too late now");
    }

    #[test]
    fn sequence_numbers_wrap() {
        let mut r = Reorder::default();
        let t = Instant::now();
        r.push(0xffff, pkt(0xff), t);
        assert_eq!(r.push(1, pkt(1), t), (vec![], Some((0, 0))));
        assert_eq!(r.push(0, pkt(0), t).0, vec![pkt(0), pkt(1)]);
    }

    #[test]
    fn a_radio_that_starts_over_is_followed() {
        let mut r = Reorder::default();
        let t = Instant::now();
        r.push(100, pkt(100), t);
        assert_eq!(r.push(30_000, pkt(48), t), (vec![pkt(48)], None));
        assert_eq!(r.push(30_001, pkt(49), t).0, vec![pkt(49)]);
    }
}
