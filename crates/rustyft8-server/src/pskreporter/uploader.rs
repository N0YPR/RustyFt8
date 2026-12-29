// SPDX-FileCopyrightText: 2026 John Rudolf Lewis (N0YPR)
// SPDX-License-Identifier: GPL-3.0-or-later
//! Sending our decodes to PSKReporter, as WSJT-X does (`Network/PSKReporter.cpp`).
//!
//! Spots are queued and sent in a batch every two minutes over UDP to
//! `report.pskreporter.info:4739`. A callsign is reported at most once every five minutes
//! (except above 49 MHz), the templates go with the first three sends and again every hour
//! (UDP has no session, so the collector may have lost them), and at most 2048 spots wait.

use super::ipfix::{build_packets, Packet, Receiver, Spot, MAX_UDP_PAYLOAD};
use std::collections::{HashMap, VecDeque};
use std::net::UdpSocket;
use std::sync::{Arc, Mutex, Weak};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

/// PSKReporter's collector.
pub const HOST: &str = "report.pskreporter.info";
pub const PORT: u16 = 4739;
/// Seconds between sends (WSJT-X: MIN_SEND_INTERVAL + 1).
pub const SEND_INTERVAL: u64 = 121;
const REPEAT_AFTER: u64 = 300;
const MAX_PENDING: usize = 2048;

/// Queues spots and sends them to PSKReporter from a thread of its own.
pub struct Uploader {
    inner: Arc<Mutex<Inner>>,
}

struct Inner {
    socket: UdpSocket,
    receiver: Receiver,
    spots: VecDeque<Spot>,
    /// Callsign -> when it was last queued (Unix seconds).
    recent: HashMap<String, u64>,
    sequence: u32,
    observation_id: u32,
    /// Sends still to carry the templates.
    descriptors: u32,
    descriptors_at: Instant,
    sent_packets: u64,
}

fn now() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0)
}

impl Uploader {
    /// Start sending to `addr` (normally [`HOST`]:[`PORT`]) every `interval`, reporting as
    /// `program_info` (e.g. `RustyFT8 0.1.0`). Nothing is sent until a callsign is set with
    /// [`set_local_station`](Self::set_local_station).
    pub fn start(addr: impl std::net::ToSocketAddrs, program_info: &str, interval: Duration) -> std::io::Result<Uploader> {
        let socket = UdpSocket::bind("0.0.0.0:0")?;
        socket.connect(addr)?;
        let seed = SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.subsec_nanos()).unwrap_or(0) ^ std::process::id();
        let inner = Arc::new(Mutex::new(Inner {
            socket,
            receiver: Receiver { program_info: program_info.into(), ..Receiver::default() },
            spots: VecDeque::new(),
            recent: HashMap::new(),
            sequence: 0,
            observation_id: seed,
            descriptors: 3,
            descriptors_at: Instant::now(),
            sent_packets: 0,
        }));
        let weak: Weak<Mutex<Inner>> = Arc::downgrade(&inner);
        std::thread::Builder::new().name("pskreporter-upload".into()).spawn(move || loop {
            std::thread::sleep(interval);
            let Some(inner) = weak.upgrade() else { return };
            let _ = inner.lock().unwrap().send();
        })?;
        Ok(Uploader { inner })
    }

    /// Who is reporting.
    pub fn set_local_station(&self, call: &str, grid: &str) {
        let mut i = self.inner.lock().unwrap();
        i.receiver.callsign = call.trim().to_uppercase();
        i.receiver.locator = grid.trim().to_uppercase();
    }

    /// Queue a spot; returns false if it was not queued (reported too recently).
    pub fn add_spot(&self, spot: Spot) -> bool {
        self.inner.lock().unwrap().add(spot, now())
    }

    /// Send whatever is queued now (also done every interval).
    pub fn flush(&self) -> std::io::Result<()> {
        self.inner.lock().unwrap().send()
    }

    /// Packets sent so far.
    pub fn sent_packets(&self) -> u64 {
        self.inner.lock().unwrap().sent_packets
    }

    /// Spots waiting to be sent.
    pub fn pending(&self) -> usize {
        self.inner.lock().unwrap().spots.len()
    }
}

impl Inner {
    fn add(&mut self, spot: Spot, now: u64) -> bool {
        self.recent.retain(|_, t| now.saturating_sub(*t) <= 600);
        let due = match self.recent.get(&spot.callsign) {
            None => true,
            Some(t) => spot.frequency > 49_000_000 || now.saturating_sub(*t) > REPEAT_AFTER,
        };
        if !due {
            return false;
        }
        self.recent.insert(spot.callsign.clone(), now);
        self.spots.push_back(spot);
        while self.spots.len() > MAX_PENDING {
            self.spots.pop_front();
        }
        true
    }

    fn send(&mut self) -> std::io::Result<()> {
        if self.receiver.callsign.is_empty() {
            self.spots.clear();
            return Ok(());
        }
        if self.descriptors_at.elapsed() >= Duration::from_secs(3600) {
            self.descriptors = 3; // the collector may have restarted and lost them
            self.descriptors_at = Instant::now();
        }
        if self.spots.is_empty() && self.descriptors == 0 {
            return Ok(());
        }
        let spots: Vec<Spot> = self.spots.drain(..).collect();
        let with_descriptors = self.descriptors > 0;
        let packets: Vec<Packet> =
            build_packets(&self.receiver, &spots, with_descriptors, self.sequence, self.observation_id, now() as u32, MAX_UDP_PAYLOAD);
        if with_descriptors {
            self.descriptors -= 1;
        }
        for p in packets {
            self.socket.send(&p.payload)?;
            self.sequence = self.sequence.wrapping_add(p.spot_count);
            self.sent_packets += 1;
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn spot(call: &str, f: u64) -> Spot {
        Spot { callsign: call.into(), locator: "FN42".into(), snr: -10, frequency: f, mode: "FT8".into(), time: 0 }
    }

    fn uploader(to: &UdpSocket) -> Uploader {
        Uploader::start(to.local_addr().unwrap(), "RustyFT8 test", Duration::from_secs(3600)).unwrap()
    }

    #[test]
    fn a_call_is_reported_at_most_every_five_minutes_except_above_49_mhz() {
        let rx = UdpSocket::bind("127.0.0.1:0").unwrap();
        let u = uploader(&rx);
        let mut i = u.inner.lock().unwrap();
        assert!(i.add(spot("K1ABC", 14_075_000), 1000));
        assert!(!i.add(spot("K1ABC", 14_075_000), 1100), "too soon");
        assert!(i.add(spot("K1ABC", 14_075_000), 1301), "five minutes on");
        assert!(i.add(spot("K1ABC", 50_313_000), 1302), "6 m and up always");
        assert!(i.add(spot("W9XYZ", 14_075_000), 1302));
        assert_eq!(i.spots.len(), 4);
    }

    #[test]
    fn sends_queued_spots_to_the_collector() {
        let rx = UdpSocket::bind("127.0.0.1:0").unwrap();
        rx.set_read_timeout(Some(Duration::from_secs(2))).unwrap();
        let u = uploader(&rx);
        // No callsign: nothing goes out (and the queue is dropped).
        u.add_spot(spot("K1ABC", 14_075_000));
        u.flush().unwrap();
        assert_eq!(u.sent_packets(), 0);

        u.set_local_station("n0ypr", "dn70");
        u.add_spot(spot("W9XYZ", 14_075_000));
        u.flush().unwrap();
        let mut buf = [0u8; 2048];
        let n = rx.recv(&mut buf).unwrap();
        let p = &buf[..n];
        assert_eq!(u16::from_be_bytes([p[0], p[1]]), 10, "IPFIX");
        assert_eq!(u16::from_be_bytes([p[2], p[3]]) as usize, n);
        let text = String::from_utf8_lossy(p);
        assert!(text.contains("N0YPR") && text.contains("DN70") && text.contains("W9XYZ") && text.contains("RustyFT8 test"));
        assert_eq!(u.pending(), 0);
        // The first sends carry the templates (set id 2); after three, only data.
        assert_eq!(u16::from_be_bytes([p[16], p[17]]), 2);
        for _ in 0..2 {
            u.flush().unwrap();
            rx.recv(&mut buf).unwrap();
        }
        u.add_spot(spot("AA1AA", 14_075_000));
        u.flush().unwrap();
        let n = rx.recv(&mut buf).unwrap();
        assert_ne!(u16::from_be_bytes([buf[16], buf[17]]), 2, "no templates on the fourth send");
        assert!(n > 0);
        // Nothing queued and templates done: nothing sent.
        let before = u.sent_packets();
        u.flush().unwrap();
        assert_eq!(u.sent_packets(), before);
    }
}
