// SPDX-FileCopyrightText: 2026 John Rudolf Lewis (N0YPR)
// SPDX-License-Identifier: GPL-3.0-or-later
//! CI-V, Icom's command set, over the network's CI-V link: the dial, PTT and the tuner.
//!
//! A frame is `FE FE <to> <from> <command...> FD`. We are the controller at `E0`; the radio
//! answers a query with the command and its data, and a setting with `FB` (done) or `FA`
//! (refused). Frames addressed to `00` are the radio announcing a change by itself (someone
//! turned the knob), which keeps the dial current between polls.

use super::link::Link;
use super::wire;
use crate::rig::{MeterKind, MeterReading, RigControl, RigError};
use crate::tx::{Ptt, PttError};
use std::sync::mpsc::{self, Receiver, RecvTimeoutError, Sender};
use std::sync::{Arc, Mutex};
use std::time::Duration;

/// Our CI-V address: the usual one for a computer.
pub const CONTROLLER: u8 = 0xe0;
const PREAMBLE: u8 = 0xfe;
const END: u8 = 0xfd;
const OK: u8 = 0xfb;
const NG: u8 = 0xfa;

/// How long the radio has to answer a command.
const ANSWER_WITHIN: Duration = Duration::from_millis(500);

/// A frame to `to` from us.
pub fn frame(to: u8, command: &[u8]) -> Vec<u8> {
    let mut f = vec![PREAMBLE, PREAMBLE, to, CONTROLLER];
    f.extend_from_slice(command);
    f.push(END);
    f
}

/// One frame: who it is for, who sent it, and the command bytes in between.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Frame {
    pub to: u8,
    pub from: u8,
    pub body: Vec<u8>,
}

/// The frames in `bytes` (a packet can hold more than one; junk between them is skipped).
pub fn frames(bytes: &[u8]) -> Vec<Frame> {
    let mut out = Vec::new();
    let mut i = 0;
    while i + 1 < bytes.len() {
        if bytes[i] != PREAMBLE || bytes[i + 1] != PREAMBLE {
            i += 1;
            continue;
        }
        let mut start = i + 2;
        while start < bytes.len() && bytes[start] == PREAMBLE {
            start += 1; // extra preamble bytes are allowed
        }
        let Some(len) = bytes[start..].iter().position(|&b| b == END) else { break };
        let f = &bytes[start..start + len];
        if f.len() >= 2 {
            out.push(Frame { to: f[0], from: f[1], body: f[2..].to_vec() });
        }
        i = start + len + 1;
    }
    out
}

/// A frequency as CI-V carries it, in `len` bytes: binary-coded decimal, least significant
/// byte first, two digits a byte. Five bytes reach 9.99 GHz in 1 Hz steps; radios that go
/// higher (the IC-905) use six.
pub fn freq_to_bcd_len(hz: u64, len: usize) -> Vec<u8> {
    let mut out = vec![0u8; len];
    let mut v = hz;
    for b in &mut out {
        let lo = (v % 10) as u8;
        v /= 10;
        let hi = (v % 10) as u8;
        v /= 10;
        *b = hi << 4 | lo;
    }
    out
}

/// The frequency in BCD bytes (any length; the IC-905 sends six).
pub fn bcd_to_freq(b: &[u8]) -> Option<u64> {
    let mut hz = 0u64;
    for &byte in b.iter().rev() {
        let (hi, lo) = (byte >> 4, byte & 0x0f);
        if hi > 9 || lo > 9 {
            return None;
        }
        hz = hz * 100 + (hi * 10 + lo) as u64;
    }
    Some(hz)
}

/// Bytes to set `hz` in, for a radio seen writing frequencies in `seen` bytes: what it uses,
/// and six whenever five cannot hold the frequency.
fn set_len(hz: u64, seen: usize) -> usize {
    if hz >= 10_000_000_000 { seen.max(6) } else { seen.clamp(5, 6) }
}

/// Commands used here.
mod cmd {
    /// The radio announcing its frequency (to address 00).
    pub const FREQ_CHANGED: u8 = 0x00;
    pub const READ_FREQ: u8 = 0x03;
    pub const SET_FREQ: u8 = 0x05;
    /// Followed by 0x00 (PTT, read or set) or 0x01 (tuner).
    pub const TX: u8 = 0x1c;
    pub const PTT: u8 = 0x00;
    pub const TUNER: u8 = 0x01;
    /// Tuner sub-command value: run a tuning cycle.
    pub const TUNE_NOW: u8 = 0x02;
    /// Followed by the meter's sub-command; answered with a reading 0000..0255 in BCD.
    pub const METER: u8 = 0x15;
}

/// Each meter's CI-V sub-command, and the points of its scale that Icom publishes for its
/// current radios (reading, value), between which it is linear. No points: shown as a bar.
type Scale = &'static [(f32, f32)];
const METERS: [(MeterKind, u8, Scale); 7] = [
    (MeterKind::S, 0x02, &[(0.0, -54.0), (120.0, 0.0), (241.0, 60.0)]), // S0, S9, S9+60 dB
    (MeterKind::Power, 0x11, &[(0.0, 0.0), (143.0, 50.0), (213.0, 100.0)]), // % of set power
    (MeterKind::Swr, 0x12, &[(0.0, 1.0), (48.0, 1.5), (80.0, 2.0), (120.0, 3.0)]),
    (MeterKind::Alc, 0x13, &[(0.0, 0.0), (120.0, 100.0)]), // % of the ALC zone
    (MeterKind::Comp, 0x14, &[(0.0, 0.0), (130.0, 15.0), (241.0, 30.0)]), // dB
    (MeterKind::Voltage, 0x15, &[]), // scales differ by model: a bar only
    (MeterKind::Current, 0x16, &[]),
];

/// A meter reading: four BCD digits, most significant first (`01 20` is 120).
pub fn meter_raw(b: &[u8]) -> Option<u16> {
    let [hi, lo] = b else { return None };
    let d = |x: u8| ((x >> 4) <= 9 && (x & 0x0f) <= 9).then_some((x >> 4) as u16 * 10 + (x & 0x0f) as u16);
    Some(d(*hi)? * 100 + d(*lo)?)
}

/// A raw reading (0..=255) on a meter's published scale; past the last point the last segment
/// carries on.
pub fn calibrate(points: &[(f32, f32)], raw: f32) -> Option<f32> {
    if points.len() < 2 {
        return None;
    }
    let seg = points.windows(2).find(|w| raw <= w[1].0).unwrap_or(&points[points.len() - 2..]);
    let ((x0, y0), (x1, y1)) = (seg[0], seg[1]);
    Some(y0 + (raw - x0) * (y1 - y0) / (x1 - x0))
}

/// Talks CI-V to the radio over its link: [`RigControl`] and [`Ptt`] for the station.
/// Clones share the link; one command is in flight at a time.
#[derive(Clone)]
pub struct IcomRig {
    shared: Arc<Shared>,
    /// Keeps the connection up while the rig is in use (none for the session's own copy).
    _keep: Option<Arc<super::Session>>,
}

/// The answer a command expects (its first bytes; empty for FB), and where to deliver it.
type Waiting = (Vec<u8>, Sender<Result<Vec<u8>, RigError>>);

struct Shared {
    link: Link,
    radio: u8,
    name: String,
    /// Serialises commands, and holds the CI-V link's own packet count.
    busy: Mutex<u16>,
    /// The reply the command in flight is waiting for.
    waiting: Mutex<Option<Waiting>>,
    /// The dial as last announced or read, Hz.
    dial: Mutex<Option<f64>>,
    /// The meters the radio answered for when asked ([`IcomRig::probe_meters`]).
    meters: Mutex<Vec<MeterKind>>,
    /// How many bytes the radio writes a frequency in (5, or 6 on the IC-905).
    freq_len: Mutex<usize>,
    keyed: Mutex<bool>,
}

impl IcomRig {
    /// Start reading the CI-V link's packets (`rx`) and answering commands through `link`.
    pub(super) fn start(link: Link, rx: Receiver<Vec<u8>>, radio: u8, name: String) -> IcomRig {
        let shared = Arc::new(Shared {
            link,
            radio,
            name,
            busy: Mutex::new(1),
            waiting: Mutex::new(None),
            dial: Mutex::new(None),
            freq_len: Mutex::new(5),
            meters: Mutex::new(Vec::new()),
            keyed: Mutex::new(false),
        });
        let s = shared.clone();
        std::thread::Builder::new()
            .name("icom-civ-read".into())
            .spawn(move || {
                for p in rx {
                    let Some(bytes) = wire::parse_civ(&p) else { continue };
                    for f in frames(bytes) {
                        s.received(f);
                    }
                }
                // The link died: fail whatever is waiting.
                if let Some((_, tx)) = s.waiting.lock().unwrap().take() {
                    let _ = tx.send(Err(RigError::Radio("the radio's CI-V link closed".into())));
                }
            })
            .expect("spawn CI-V reader");
        IcomRig { shared, _keep: None }
    }

    /// A copy for the station, which keeps the connection to the radio up while it lives.
    pub(super) fn kept_by(&self, session: Arc<super::Session>) -> IcomRig {
        IcomRig { shared: self.shared.clone(), _keep: Some(session) }
    }

    /// Whether we have the transmitter keyed.
    pub(super) fn keyed(&self) -> bool {
        *self.shared.keyed.lock().unwrap()
    }

    /// Open the CI-V link on the radio's side (it ignores commands until then).
    pub(super) fn open(&self) -> Result<(), RigError> {
        let mut seq = self.shared.busy.lock().unwrap();
        let s = *seq;
        *seq = seq.wrapping_add(1);
        self.shared.link.send_data(|ids| wire::civ_open(ids, s, true)).map_err(|e| RigError::Radio(e.to_string()))
    }

    pub(super) fn close(&self) {
        let mut seq = self.shared.busy.lock().unwrap();
        let s = *seq;
        *seq = seq.wrapping_add(1);
        let _ = self.shared.link.send_data(|ids| wire::civ_open(ids, s, false));
    }

    /// Send `command` and wait for the answer: the data after `answer` for a query, or nothing
    /// for a setting the radio confirms with FB.
    pub fn command(&self, command: &[u8], answer: &[u8]) -> Result<Vec<u8>, RigError> {
        let mut seq = self.shared.busy.lock().unwrap();
        let mut last = RigError::Radio("no answer".into());
        for _ in 0..2 {
            let (tx, rx) = mpsc::channel();
            *self.shared.waiting.lock().unwrap() = Some((answer.to_vec(), tx));
            let f = frame(self.shared.radio, command);
            let s = *seq;
            *seq = seq.wrapping_add(1);
            self.shared.link.send_data(|ids| wire::civ_data(ids, s, &f)).map_err(|e| RigError::Radio(e.to_string()))?;
            match rx.recv_timeout(ANSWER_WITHIN) {
                Ok(r) => return r,
                Err(RecvTimeoutError::Timeout) => {
                    last = RigError::Radio(format!("{} did not answer CI-V command {:02X?}", self.shared.name, command));
                }
                Err(RecvTimeoutError::Disconnected) => return Err(RigError::Radio("the radio's CI-V link closed".into())),
            }
        }
        *self.shared.waiting.lock().unwrap() = None;
        Err(last)
    }

    /// A setting, confirmed by FB.
    fn setting(&self, command: &[u8]) -> Result<(), RigError> {
        self.command(command, &[]).map(|_| ())
    }

    /// Find out which meters the radio reads: each one it answers for (rather than refusing,
    /// or not knowing the command) is offered from then on.
    pub(super) fn probe_meters(&self) {
        let found: Vec<MeterKind> = METERS
            .iter()
            .filter(|(_, sub, _)| self.command(&[cmd::METER, *sub], &[cmd::METER, *sub]).is_ok_and(|d| meter_raw(&d).is_some()))
            .map(|(k, _, _)| *k)
            .collect();
        *self.shared.meters.lock().unwrap() = found;
    }

    pub fn set_ptt(&self, on: bool) -> Result<(), RigError> {
        let r = self.setting(&[cmd::TX, cmd::PTT, on as u8]);
        if r.is_ok() || !on {
            *self.shared.keyed.lock().unwrap() = on && r.is_ok();
        }
        r
    }
}

impl Shared {
    fn received(&self, f: Frame) {
        if f.from != self.radio || f.body.is_empty() {
            return; // our own frames echoed back, or another device on the bus
        }
        if f.to == 0x00 && f.body[0] == cmd::FREQ_CHANGED {
            if let Some(hz) = bcd_to_freq(&f.body[1..]) {
                *self.dial.lock().unwrap() = Some(hz as f64);
                *self.freq_len.lock().unwrap() = f.body.len() - 1;
            }
            return;
        }
        if f.to != CONTROLLER {
            return;
        }
        let mut waiting = self.waiting.lock().unwrap();
        let Some((answer, _)) = waiting.as_ref() else { return };
        let result = match f.body[0] {
            OK if answer.is_empty() => Ok(Vec::new()),
            NG => Err(RigError::Radio(format!("{} refused the command", self.name))),
            _ if !answer.is_empty() && f.body.starts_with(answer) => Ok(f.body[answer.len()..].to_vec()),
            _ => return, // the answer to something else
        };
        if let Some((_, tx)) = waiting.take() {
            let _ = tx.send(result);
        }
    }
}

impl RigControl for IcomRig {
    fn dial(&mut self) -> Result<f64, RigError> {
        let data = self.command(&[cmd::READ_FREQ], &[cmd::READ_FREQ])?;
        let hz = bcd_to_freq(&data).ok_or_else(|| RigError::Radio(format!("frequency {data:02X?}")))? as f64;
        *self.shared.dial.lock().unwrap() = Some(hz);
        *self.shared.freq_len.lock().unwrap() = data.len();
        Ok(hz)
    }

    fn set_dial(&mut self, hz: f64) -> Result<(), RigError> {
        let hz_int = hz.round().max(0.0) as u64;
        let mut c = vec![cmd::SET_FREQ];
        c.extend_from_slice(&freq_to_bcd_len(hz_int, set_len(hz_int, *self.shared.freq_len.lock().unwrap())));
        self.setting(&c)?;
        *self.shared.dial.lock().unwrap() = Some(hz);
        Ok(())
    }

    fn start_atu_tune(&mut self) -> Result<(), RigError> {
        self.setting(&[cmd::TX, cmd::TUNER, cmd::TUNE_NOW])
    }

    fn transmitting(&mut self) -> Result<bool, RigError> {
        let data = self.command(&[cmd::TX, cmd::PTT], &[cmd::TX, cmd::PTT])?;
        Ok(data.first().is_some_and(|&b| b != 0))
    }

    fn meter_kinds(&self) -> Vec<MeterKind> {
        self.shared.meters.lock().unwrap().clone()
    }

    fn meters(&mut self) -> Result<Vec<MeterReading>, RigError> {
        let kinds = self.meter_kinds();
        let mut out = Vec::with_capacity(kinds.len());
        for (kind, sub, points) in METERS.iter().filter(|(k, _, _)| kinds.contains(k)) {
            let data = self.command(&[cmd::METER, *sub], &[cmd::METER, *sub])?;
            let raw = meter_raw(&data).ok_or_else(|| RigError::Radio(format!("meter reading {data:02X?}")))? as f32;
            out.push(MeterReading { kind: *kind, level: (raw / 255.0).clamp(0.0, 1.0), value: calibrate(points, raw) });
        }
        Ok(out)
    }
}

impl Ptt for IcomRig {
    fn set(&mut self, transmit: bool) -> Result<(), PttError> {
        self.set_ptt(transmit).map_err(|e| PttError(e.to_string()))
    }

    fn describe(&self) -> String {
        format!("{} CI-V over the network", self.shared.name)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn frequencies_in_bcd() {
        assert_eq!(freq_to_bcd_len(14_074_000, 5), vec![0x00, 0x40, 0x07, 0x14, 0x00]);
        assert_eq!(freq_to_bcd_len(7_074_123, 5), vec![0x23, 0x41, 0x07, 0x07, 0x00]);
        assert_eq!(bcd_to_freq(&[0x00, 0x40, 0x07, 0x14, 0x00]), Some(14_074_000));
        assert_eq!(bcd_to_freq(&[0x00, 0x00, 0x00, 0x00, 0x05, 0x01]), Some(10_500_000_000), "six bytes, as the IC-905 sends");
        assert_eq!(bcd_to_freq(&[0x0a]), None);
        assert_eq!(freq_to_bcd_len(10_368_100_000, 6), vec![0x00, 0x00, 0x10, 0x68, 0x03, 0x01]);
        assert_eq!(bcd_to_freq(&freq_to_bcd_len(24_048_100_000, 6)), Some(24_048_100_000));
        for hz in [0u64, 1, 135_700, 50_313_000, 432_065_000, 9_999_999_999] {
            assert_eq!(bcd_to_freq(&freq_to_bcd_len(hz, 5)), Some(hz));
        }
    }

    #[test]
    fn frequencies_are_set_in_the_radios_own_length() {
        assert_eq!(set_len(14_074_000, 5), 5);
        assert_eq!(set_len(14_074_000, 6), 6, "an IC-905 writes six bytes on every band");
        assert_eq!(set_len(10_368_100_000, 5), 6, "five bytes cannot hold 10 GHz");
        assert_eq!(set_len(144_174_000, 0), 5, "nothing seen yet");
    }

    #[test]
    fn meter_readings_and_scales() {
        assert_eq!(meter_raw(&[0x01, 0x20]), Some(120));
        assert_eq!(meter_raw(&[0x02, 0x55]), Some(255));
        assert_eq!(meter_raw(&[0x0a, 0x00]), None);
        assert_eq!(meter_raw(&[0x01]), None);
        let swr = METERS[2].2;
        assert_eq!(calibrate(swr, 0.0), Some(1.0));
        assert_eq!(calibrate(swr, 64.0), Some(1.75));
        assert_eq!(calibrate(swr, 120.0), Some(3.0));
        let s = METERS[0].2;
        assert_eq!(calibrate(s, 120.0), Some(0.0), "S9");
        assert_eq!(calibrate(s, 60.0), Some(-27.0), "halfway to S9 is 27 dB below it");
        assert_eq!(calibrate(METERS[5].2, 100.0), None, "a bar only");
    }

    #[test]
    fn frames_are_found_and_split() {
        assert_eq!(frame(0xa4, &[0x03]), vec![0xfe, 0xfe, 0xa4, 0xe0, 0x03, 0xfd]);
        let bytes = [0x00, 0xfe, 0xfe, 0xe0, 0xa4, 0xfb, 0xfd, 0xfe, 0xfe, 0xfe, 0x00, 0xa4, 0x00, 0x00, 0x40, 0x07, 0x14, 0x00, 0xfd, 0xfe];
        assert_eq!(
            frames(&bytes),
            vec![
                Frame { to: 0xe0, from: 0xa4, body: vec![0xfb] },
                Frame { to: 0x00, from: 0xa4, body: vec![0x00, 0x00, 0x40, 0x07, 0x14, 0x00] },
            ]
        );
        assert!(frames(&[0xfe, 0xfe, 0xa4]).is_empty(), "an unfinished frame is not a frame");
    }
}
