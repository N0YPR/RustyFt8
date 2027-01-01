// SPDX-FileCopyrightText: 2026 John Rudolf Lewis (N0YPR)
// SPDX-License-Identifier: GPL-3.0-or-later
//! The whole client against a fake radio on three local UDP ports: log in, receive audio, run
//! CI-V commands, transmit, and say goodbye.

use super::wire::{self, kind, Header, Ids};
use super::*;
use crate::audio::{AudioSink, AudioSource};
use crate::rig::RigControl;
use crate::tx::Ptt;
use std::net::UdpSocket;
use std::sync::atomic::{AtomicBool, AtomicU16, Ordering};

const USER: &str = "n0ypr";
const PASSWORD: &str = "hunter2!";
const RADIO_CIV: u8 = 0xa4;

/// What the fake radio saw.
#[derive(Default)]
struct Seen {
    logins: u32,
    renewals: u32,
    removed: bool,
    civ_open: bool,
    civ_closed: bool,
    ptt: bool,
    ptt_ever: bool,
    dial: u64,
    tx_bytes: usize,
    tx_nonzero: bool,
    goodbyes: u32,
    retransmitted: Option<Vec<u8>>,
    /// Length of the frequency in the last set-frequency command.
    set_freq_len: usize,
}

/// What the fake radio pretends to be.
#[derive(Clone, Copy)]
struct Model {
    /// Radios listed in the description (a PC server can list several).
    radios: usize,
    /// Bytes a frequency is written in (6 on an IC-905).
    freq_len: usize,
    /// The meter sub-commands it answers (others it refuses with FA).
    meters: &'static [u8],
}

const IC705: Model = Model { radios: 1, freq_len: 5, meters: &[0x02, 0x11, 0x12, 0x13, 0x14, 0x15, 0x16] };

struct FakeRadio {
    port: u16,
    seen: Arc<Mutex<Seen>>,
    stop: Arc<AtomicBool>,
}

impl FakeRadio {
    fn start() -> FakeRadio {
        FakeRadio::start_as(IC705)
    }

    fn start_as(model: Model) -> FakeRadio {
        // Three consecutive free ports.
        let (port, socks) = loop {
            let probe = UdpSocket::bind("127.0.0.1:0").unwrap();
            let p = probe.local_addr().unwrap().port();
            drop(probe);
            if p > 65000 {
                continue;
            }
            let s: Vec<_> = (0..3).filter_map(|i| UdpSocket::bind(("127.0.0.1", p + i)).ok()).collect();
            if s.len() == 3 {
                break (p, s);
            }
        };
        let seen = Arc::new(Mutex::new(Seen { dial: 14_074_000, ..Seen::default() }));
        let stop = Arc::new(AtomicBool::new(false));
        for (i, sock) in socks.into_iter().enumerate() {
            let (seen, stop) = (seen.clone(), stop.clone());
            std::thread::spawn(move || Port::new(sock, i, seen, stop, model).run());
        }
        FakeRadio { port, seen, stop }
    }

    /// Wait (up to 2 s) until the radio has seen what `f` looks for; UDP is not instant.
    fn wait_for(&self, f: impl Fn(&Seen) -> bool) {
        let start = Instant::now();
        while !f(&self.seen.lock().unwrap()) && start.elapsed() < Duration::from_secs(2) {
            std::thread::sleep(Duration::from_millis(5));
        }
    }

    fn config(&self, password: &str) -> IcomConfig {
        IcomConfig { port: self.port, timeout: Duration::from_secs(2), ..IcomConfig::new("127.0.0.1", USER, password) }
    }
}

impl Drop for FakeRadio {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::SeqCst);
    }
}

/// One of the fake radio's ports: 0 control, 1 CI-V, 2 audio.
struct Port {
    sock: UdpSocket,
    which: usize,
    seen: Arc<Mutex<Seen>>,
    stop: Arc<AtomicBool>,
    ids: Ids,
    peer: Option<std::net::SocketAddr>,
    seq: AtomicU16,
    sent_caps: bool,
    model: Model,
}

impl Port {
    fn new(sock: UdpSocket, which: usize, seen: Arc<Mutex<Seen>>, stop: Arc<AtomicBool>, model: Model) -> Port {
        sock.set_read_timeout(Some(Duration::from_millis(10))).unwrap();
        Port { sock, which, seen, stop, ids: Ids { local: 0x1000 + which as u32, remote: 0 }, peer: None, seq: AtomicU16::new(1), sent_caps: false, model }
    }

    fn send(&self, p: &[u8]) {
        if let Some(peer) = self.peer {
            let _ = self.sock.send_to(p, peer);
        }
    }

    /// A numbered data packet from the radio.
    fn send_data(&self, mut p: Vec<u8>) {
        wire::set_seq(&mut p, self.seq.fetch_add(1, Ordering::SeqCst));
        self.send(&p);
    }

    fn run(mut self) {
        let mut buf = [0u8; 2000];
        let mut last_ping = Instant::now();
        let mut last_audio = Instant::now();
        let mut audio_seq: u16 = 0;
        let mut asked_retransmit = false;
        while !self.stop.load(Ordering::SeqCst) {
            if self.peer.is_some() && self.ids.remote != 0 {
                if last_ping.elapsed() > Duration::from_millis(100) {
                    self.send(&wire::ping(0, self.ids, false, [1, 2, 3, 4]));
                    last_ping = Instant::now();
                }
                // Audio: 20 ms of a ramp, as the radio's two packet sizes.
                if self.which == 2 && last_audio.elapsed() >= Duration::from_millis(20) {
                    last_audio += Duration::from_millis(20);
                    for len in wire::AUDIO_PARTS {
                        let pcm: Vec<u8> = (0..len / 2).flat_map(|i| (i as i16 * 10).to_le_bytes()).collect();
                        let mut p = wire::audio(self.ids, audio_seq, &pcm);
                        p[16] = 0x97; // whatever the radio puts here, it is not CI-V
                        self.send_data(p);
                        audio_seq = audio_seq.wrapping_add(1);
                    }
                }
            }
            let Ok((n, from)) = self.sock.recv_from(&mut buf) else { continue };
            let p = buf[..n].to_vec();
            let Some(h) = Header::parse(&p) else { continue };
            self.peer = Some(from);
            match h.kind {
                kind::ARE_YOU_THERE => {
                    self.ids.remote = h.sender;
                    self.send(&wire::control(kind::I_AM_HERE, 0, self.ids));
                }
                kind::ARE_YOU_READY => self.send(&wire::control(kind::ARE_YOU_READY, 1, self.ids)),
                kind::DISCONNECT => self.seen.lock().unwrap().goodbyes += 1,
                kind::DATA if wire::is_idle(&p) => {}
                kind::DATA => match self.which {
                    0 => self.control(&p),
                    1 => {
                        self.civ(&p, h.seq, &mut asked_retransmit);
                    }
                    _ => {
                        if let Some(pcm) = wire::parse_audio(&p) {
                            let mut s = self.seen.lock().unwrap();
                            s.tx_bytes += pcm.len();
                            s.tx_nonzero |= pcm.iter().any(|&b| b != 0);
                        }
                    }
                },
                _ => {}
            }
        }
    }

    fn control(&mut self, p: &[u8]) {
        match p.len() {
            0x80 => {
                let ok = p[64..80] == wire::encode_credential(USER) && p[80..96] == wire::encode_credential(PASSWORD);
                self.seen.lock().unwrap().logins += 1;
                let mut r = wire::packet(0x60, kind::DATA, 0, self.ids);
                r[26..28].copy_from_slice(&p[26..28]);
                r[28..32].copy_from_slice(&[0x12, 0x82, 0x3b, 0xde]);
                if !ok {
                    r[48..52].copy_from_slice(&[0xff, 0xff, 0xff, 0xfe]);
                }
                self.send_data(r);
            }
            0x40 if p[21] == TokenOp::Renew as u8 => {
                self.seen.lock().unwrap().renewals += 1;
                let mut r = p.to_vec();
                r[8..12].copy_from_slice(&self.ids.local.to_be_bytes());
                r[12..16].copy_from_slice(&self.ids.remote.to_be_bytes());
                r[20] = 0x02;
                self.send_data(r);
                if !self.sent_caps {
                    self.sent_caps = true;
                    let n = self.model.radios;
                    let mut c = wire::packet(66 + 102 * n, kind::DATA, 0, self.ids);
                    c[64..66].copy_from_slice(&(n as u16).to_be_bytes());
                    for i in 0..n {
                        let r = &mut c[66 + 102 * i..66 + 102 * (i + 1)];
                        r[0..16].copy_from_slice(&[7 + i as u8; 16]);
                        r[16..22].copy_from_slice(if i == 0 { b"IC-705" } else { b"IC-OTH" });
                        r[82] = RADIO_CIV + i as u8;
                    }
                    self.send_data(c);
                }
            }
            0x40 if p[21] == TokenOp::Remove as u8 => self.seen.lock().unwrap().removed = true,
            0x90 => {
                assert_eq!(&p[32..48], &[7; 16], "the stream request names the radio by its guid");
                assert_eq!(&p[64..70], b"IC-705");
                let mut r = wire::packet(0x90, kind::DATA, 0, self.ids);
                r[26..32].copy_from_slice(&p[26..32]);
                r[64..70].copy_from_slice(b"IC-705");
                r[96] = 1;
                self.send_data(r);
            }
            _ => {}
        }
    }

    fn civ(&mut self, p: &[u8], seq: u16, asked_retransmit: &mut bool) {
        if p.len() == 22 && p[16] == 0xc0 {
            let mut s = self.seen.lock().unwrap();
            if p[21] == 0x05 {
                s.civ_open = true;
            } else {
                s.civ_closed = true;
            }
            return;
        }
        if let Some(r) = self.seen.lock().unwrap().retransmitted.as_mut() {
            if r.is_empty() {
                *r = p.to_vec();
            }
        }
        // Ask for the first CI-V command again, as the radio does when one goes missing.
        if !*asked_retransmit {
            *asked_retransmit = true;
            self.seen.lock().unwrap().retransmitted = Some(Vec::new());
            self.send(&wire::control(kind::RETRANSMIT, seq, self.ids));
        }
        let Some(bytes) = wire::parse_civ(p) else { return };
        for f in civ::frames(bytes) {
            assert_eq!((f.to, f.from), (RADIO_CIV, civ::CONTROLLER));
            let answer = |body: &[u8]| {
                let mut a = vec![0xfe, 0xfe, civ::CONTROLLER, RADIO_CIV];
                a.extend_from_slice(body);
                a.push(0xfd);
                a
            };
            let reply = match f.body.as_slice() {
                [0x03] => {
                    let mut b = vec![0x03];
                    b.extend_from_slice(&civ::freq_to_bcd_len(self.seen.lock().unwrap().dial, self.model.freq_len));
                    answer(&b)
                }
                [0x05, bcd @ ..] => {
                    let mut s = self.seen.lock().unwrap();
                    s.dial = civ::bcd_to_freq(bcd).unwrap();
                    s.set_freq_len = bcd.len();
                    drop(s);
                    answer(&[0xfb])
                }
                [0x1c, 0x00, on] => {
                    let mut s = self.seen.lock().unwrap();
                    s.ptt = *on != 0;
                    s.ptt_ever |= s.ptt;
                    answer(&[0xfb])
                }
                [0x1c, 0x00] => answer(&[0x1c, 0x00, self.seen.lock().unwrap().ptt as u8]),
                [0x1c, 0x01, 0x02] => answer(&[0xfa]), // no tuner fitted
                // Meters: 120 on every one it has (S9, ALC at the top of its zone, ...).
                [0x15, sub] if self.model.meters.contains(sub) => answer(&[0x15, *sub, 0x01, 0x20]),
                [0x15, _] => answer(&[0xfa]),
                _ => continue,
            };
            // Our own command echoed first, as a CI-V bus does, then the answer.
            let mut echo = bytes.to_vec();
            echo.extend_from_slice(&reply);
            let s = self.seq.load(Ordering::SeqCst);
            self.send_data(wire::civ_data(self.ids, s, &echo));
        }
    }
}

#[test]
fn a_whole_session_with_a_fake_radio() {
    let radio = FakeRadio::start();
    let icom = Icom::connect(&radio.config(PASSWORD)).expect("connect");
    assert_eq!(icom.name(), "IC-705");
    radio.wait_for(|s| s.civ_open);
    {
        let s = radio.seen.lock().unwrap();
        assert_eq!(s.logins, 1);
        assert!(s.renewals >= 1);
    }

    // Receive: 12 kHz chunks of the radio's ramp, timed now.
    let mut rx = icom.audio_source().unwrap();
    assert!(icom.audio_source().is_none(), "one audio stream");
    let chunk = rx.next_chunk().unwrap().unwrap();
    assert_eq!(chunk.samples.len(), 1200);
    let age = rustyft8_now() - chunk.time;
    assert!((0.0..1.0).contains(&age), "chunk time {age:.3} s ago");
    assert!(chunk.samples.iter().any(|&v| v.abs() > 100.0), "scaled like 16-bit samples");

    // CI-V: the dial, set and read; the tuner refused; PTT on and off.
    let mut rig = icom.rig();
    assert_eq!(rig.dial().unwrap(), 14_074_000.0);
    rig.set_dial(7_074_000.0).unwrap();
    assert_eq!(radio.seen.lock().unwrap().dial, 7_074_000);
    assert_eq!(rig.dial().unwrap(), 7_074_000.0);
    assert!(rig.start_atu_tune().is_err(), "FA is a refusal");
    Ptt::set(&mut rig, true).unwrap();
    assert!(rig.transmitting().unwrap());

    // Transmit: 0.2 s of tone goes out as 48 kHz 16-bit, in real time.
    let mut tx = icom.audio_sink();
    assert_eq!(tx.latency(), Duration::from_millis(300));
    let tone: Vec<f32> = (0..2400).map(|i| (i as f32 * 0.3).sin() * 0.5).collect();
    tx.play(tone, 0.0).unwrap();
    assert!(tx.is_playing());
    let start = Instant::now();
    radio.wait_for(|s| s.tx_bytes >= 2400 * 4 * 2);
    let took = start.elapsed();
    let s = radio.seen.lock().unwrap();
    assert!(s.tx_bytes >= 2400 * 4 * 2 && s.tx_nonzero, "{} bytes of transmit audio", s.tx_bytes);
    assert!(took >= Duration::from_millis(150), "paced in real time, not sent in a burst: {took:?}");
    let resent = s.retransmitted.clone().unwrap();
    assert!(wire::parse_civ(&resent).is_some(), "a packet the radio asked for again was sent again");
    drop(s);

    // Goodbye: dropping everything unkeys, closes CI-V, gives up the token and disconnects.
    drop((rx, rig, tx, icom));
    radio.wait_for(|s| s.goodbyes >= 3);
    let s = radio.seen.lock().unwrap();
    assert!(s.ptt_ever && !s.ptt, "left keyed");
    assert!(s.civ_closed && s.removed);
    assert!(s.goodbyes >= 3, "goodbye on every link: {}", s.goodbyes);
}

#[test]
fn a_server_with_several_radios_and_six_byte_frequencies() {
    // As an IC-905 behind a PC server listing two radios would look: the first is used, and
    // frequencies are set in the six bytes the radio itself writes them in.
    let radio = FakeRadio::start_as(Model { radios: 2, freq_len: 6, ..IC705 });
    let icom = Icom::connect(&radio.config(PASSWORD)).expect("connect");
    assert_eq!(icom.name(), "IC-705", "the first radio listed");
    let mut rig = icom.rig();
    rig.set_dial(144_174_000.0).unwrap();
    assert_eq!(radio.seen.lock().unwrap().set_freq_len, 6, "six bytes on every band once the radio has used six");
    rig.set_dial(10_368_100_000.0).unwrap();
    assert_eq!(rig.dial().unwrap(), 10_368_100_000.0);
}

#[test]
fn ten_ghz_needs_six_bytes_even_on_a_five_byte_radio() {
    let radio = FakeRadio::start();
    let icom = Icom::connect(&radio.config(PASSWORD)).expect("connect");
    let mut rig = icom.rig();
    rig.set_dial(7_074_000.0).unwrap();
    assert_eq!(radio.seen.lock().unwrap().set_freq_len, 5);
    rig.set_dial(10_368_100_000.0).unwrap();
    assert_eq!(radio.seen.lock().unwrap().set_freq_len, 6);
}

#[test]
fn only_the_meters_the_radio_answers_for_are_offered() {
    use crate::rig::MeterKind;
    let radio = FakeRadio::start();
    let icom = Icom::connect(&radio.config(PASSWORD)).expect("connect");
    let mut rig = icom.rig();
    let all = [MeterKind::S, MeterKind::Power, MeterKind::Swr, MeterKind::Alc, MeterKind::Comp, MeterKind::Voltage, MeterKind::Current];
    assert_eq!(rig.meter_kinds(), all.to_vec());
    let m = rig.meters().unwrap();
    let get = |k| m.iter().find(|r| r.kind == k).unwrap();
    assert_eq!(get(MeterKind::S).value, Some(0.0), "120 is S9");
    assert_eq!(get(MeterKind::Swr).value, Some(3.0));
    assert_eq!(get(MeterKind::Alc).value, Some(100.0), "the top of the ALC zone");
    assert_eq!(get(MeterKind::Voltage).value, None, "a bar only");
    assert!((get(MeterKind::Power).level - 120.0 / 255.0).abs() < 1e-6);

    // A receiver: S-meter only.
    let radio = FakeRadio::start_as(Model { meters: &[0x02], ..IC705 });
    let icom = Icom::connect(&radio.config(PASSWORD)).expect("connect");
    assert_eq!(icom.rig().meter_kinds(), vec![MeterKind::S]);
}

#[test]
fn a_wrong_password_is_refused() {
    let radio = FakeRadio::start();
    let err = Icom::connect(&radio.config("wrong")).err().unwrap();
    assert!(matches!(&err, IcomError::Refused(m) if m.contains("password")), "{err}");
}

#[test]
fn no_radio_times_out() {
    let free = UdpSocket::bind("127.0.0.1:0").unwrap();
    let port = free.local_addr().unwrap().port();
    drop(free);
    let cfg = IcomConfig { port, timeout: Duration::from_millis(300), ..IcomConfig::new("127.0.0.1", USER, PASSWORD) };
    assert!(matches!(Icom::connect(&cfg), Err(IcomError::Timeout(_))));
}

fn rustyft8_now() -> f64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_secs_f64()
}
