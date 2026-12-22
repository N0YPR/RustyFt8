// SPDX-FileCopyrightText: 2026 John Rudolf Lewis (N0YPR)
// SPDX-License-Identifier: GPL-3.0-or-later
//! GPS time source: `gpsd` (preferred) or raw NMEA from a serial device.
//!
//! The monitor measures `offset = gps_time - system_time`, i.e. the number of seconds to add to
//! the system clock, without ever touching the OS clock.
//!
//! # How accurate is it?
//! * **gpsd with PPS** (`PPS` messages): the receiver's pulse is compared with the system clock
//!   by gpsd itself, so the result is good to a few milliseconds.
//! * **gpsd without PPS (`TPV`) or raw NMEA**: only the *arrival time* of a sentence is known,
//!   which lags the true second by the receiver's output delay (typically 0.1-0.7 s, varies by
//!   model). Set [`GpsConfig::receiver_delay`] to compensate; without calibration expect up to
//!   a few tenths of a second of error, which FT8 (about +-1 s tolerance) can live with.
//!
//! Raw NMEA is read straight from the device file; configure the port first, e.g.
//! `stty -F /dev/ttyACM0 9600 raw` (USB u-blox style dongles usually need nothing).

use super::decodes::median;
use super::system_now;
use std::collections::VecDeque;
use std::io::{BufRead, BufReader, Read, Write};
use std::net::TcpStream;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

/// Where GPS time comes from.
pub enum GpsSource {
    /// A running gpsd, e.g. `"127.0.0.1:2947"`.
    Gpsd(String),
    /// A device file or FIFO emitting NMEA, e.g. `"/dev/ttyACM0"`.
    NmeaDevice(String),
    /// Any byte stream of NMEA text (used by tests and for piping).
    NmeaStream(Box<dyn Read + Send>),
}

#[derive(Clone, Debug)]
pub struct GpsConfig {
    /// Baud rate, only used to subtract the time the sentence took to arrive over the wire.
    pub baud: u32,
    /// Seconds between the true UTC second and the start of the NMEA sentence / gpsd report.
    pub receiver_delay: f64,
    /// Samples kept for the running median.
    pub window: usize,
}

impl Default for GpsConfig {
    fn default() -> Self {
        GpsConfig { baud: 9600, receiver_delay: 0.0, window: 15 }
    }
}

/// Smoothed GPS-derived offset.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct GpsOffset {
    /// Seconds to add to the system clock to get UTC.
    pub offset: f64,
    /// Samples behind the estimate.
    pub n: usize,
    /// Robust spread of the samples (s).
    pub spread: f64,
    /// True when the offset comes from PPS (millisecond-class accuracy).
    pub precise: bool,
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum Kind {
    Pps,
    Report,
}

struct State {
    samples: VecDeque<(Instant, f64, Kind)>,
    window: usize,
    connected: bool,
    last_error: Option<String>,
}

/// Background GPS reader. Dropping it stops the thread.
pub struct GpsMonitor {
    state: Arc<Mutex<State>>,
    stop: Arc<AtomicBool>,
    handle: Option<JoinHandle<()>>,
}

impl GpsMonitor {
    /// Start reading in a background thread; reconnects automatically on errors.
    pub fn spawn(source: GpsSource, cfg: GpsConfig) -> GpsMonitor {
        let state = Arc::new(Mutex::new(State {
            samples: VecDeque::new(),
            window: cfg.window.max(3),
            connected: false,
            last_error: None,
        }));
        let stop = Arc::new(AtomicBool::new(false));
        let (st, sp) = (state.clone(), stop.clone());
        let handle = thread::spawn(move || run(source, cfg, st, sp));
        GpsMonitor { state, stop, handle: Some(handle) }
    }

    /// Current best estimate: PPS samples if seen in the last 30 s, otherwise the median of
    /// recent sentence-based samples (at least three).
    pub fn latest(&self) -> Option<GpsOffset> {
        let s = self.state.lock().unwrap();
        let now = Instant::now();
        let fresh = |t: &Instant| now.duration_since(*t) < Duration::from_secs(30);
        let pick = |k: Kind| -> Vec<f64> {
            s.samples.iter().filter(|(t, _, kk)| *kk == k && fresh(t)).map(|(_, o, _)| *o).collect()
        };
        for (kind, min_n, precise) in [(Kind::Pps, 1, true), (Kind::Report, 3, false)] {
            let mut v = pick(kind);
            if v.len() >= min_n {
                let med = median(&mut v.clone());
                let mut dev: Vec<f64> = v.iter().map(|x| (x - med).abs()).collect();
                return Some(GpsOffset { offset: med, n: v.len(), spread: 1.4826 * median(&mut dev), precise });
            }
            v.clear();
        }
        None
    }

    /// Is the source currently connected / delivering data?
    pub fn connected(&self) -> bool {
        self.state.lock().unwrap().connected
    }

    /// The most recent connection error, if any.
    pub fn last_error(&self) -> Option<String> {
        self.state.lock().unwrap().last_error.clone()
    }

    /// Stop the reader thread and wait for it to exit.
    pub fn stop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
        if let Some(h) = self.handle.take() {
            let _ = h.join();
        }
    }
}

impl Drop for GpsMonitor {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
        // The reader thread may be blocked in a read; it exits on its next wake-up.
    }
}

fn push(state: &Arc<Mutex<State>>, offset: f64, kind: Kind) {
    let mut s = state.lock().unwrap();
    s.samples.push_back((Instant::now(), offset, kind));
    while s.samples.len() > s.window * 2 {
        s.samples.pop_front();
    }
    s.connected = true;
}

fn run(source: GpsSource, cfg: GpsConfig, state: Arc<Mutex<State>>, stop: Arc<AtomicBool>) {
    match source {
        GpsSource::NmeaStream(r) => {
            let _ = read_nmea(r, &cfg, &state, &stop);
            state.lock().unwrap().connected = false;
        }
        GpsSource::NmeaDevice(path) => {
            while !stop.load(Ordering::Relaxed) {
                match std::fs::File::open(&path) {
                    Ok(f) => {
                        let _ = read_nmea(f, &cfg, &state, &stop);
                    }
                    Err(e) => state.lock().unwrap().last_error = Some(format!("{path}: {e}")),
                }
                state.lock().unwrap().connected = false;
                sleep_unless(&stop, Duration::from_secs(2));
            }
        }
        GpsSource::Gpsd(addr) => {
            while !stop.load(Ordering::Relaxed) {
                match TcpStream::connect(&addr) {
                    Ok(s) => {
                        if let Err(e) = read_gpsd(s, &cfg, &state, &stop) {
                            state.lock().unwrap().last_error = Some(format!("gpsd {addr}: {e}"));
                        }
                    }
                    Err(e) => state.lock().unwrap().last_error = Some(format!("gpsd {addr}: {e}")),
                }
                state.lock().unwrap().connected = false;
                sleep_unless(&stop, Duration::from_secs(2));
            }
        }
    }
}

fn sleep_unless(stop: &AtomicBool, d: Duration) {
    let end = Instant::now() + d;
    while Instant::now() < end && !stop.load(Ordering::Relaxed) {
        thread::sleep(Duration::from_millis(50));
    }
}

/// Read NMEA a byte at a time so the arrival time of each sentence is as exact as possible.
fn read_nmea<R: Read>(
    mut r: R,
    cfg: &GpsConfig,
    state: &Arc<Mutex<State>>,
    stop: &AtomicBool,
) -> std::io::Result<()> {
    let mut line = Vec::with_capacity(100);
    let mut byte = [0u8; 1];
    while !stop.load(Ordering::Relaxed) {
        if r.read(&mut byte)? == 0 {
            return Ok(());
        }
        if byte[0] == b'\n' {
            let arrival = system_now();
            if let Ok(text) = std::str::from_utf8(&line) {
                if let Some(utc) = parse_nmea(text.trim()) {
                    push(state, nmea_offset(utc, arrival, line.len() + 1, cfg.baud, cfg.receiver_delay), Kind::Report);
                }
            }
            line.clear();
        } else if line.len() < 200 {
            line.push(byte[0]);
        }
    }
    Ok(())
}

fn read_gpsd(
    mut s: TcpStream,
    cfg: &GpsConfig,
    state: &Arc<Mutex<State>>,
    stop: &AtomicBool,
) -> std::io::Result<()> {
    s.set_read_timeout(Some(Duration::from_millis(500)))?;
    s.write_all(b"?WATCH={\"enable\":true,\"json\":true,\"pps\":true};\n")?;
    let mut rd = BufReader::new(s);
    let mut line = String::new();
    while !stop.load(Ordering::Relaxed) {
        line.clear();
        match rd.read_line(&mut line) {
            Ok(0) => return Ok(()),
            Ok(_) => {
                let arrival = system_now();
                match parse_gpsd(line.trim()) {
                    Some(GpsdMsg::Pps { real, clock }) => push(state, real - clock, Kind::Pps),
                    Some(GpsdMsg::Tpv { time }) => push(state, time + cfg.receiver_delay - arrival, Kind::Report),
                    None => state.lock().unwrap().connected = true,
                }
            }
            Err(e) if e.kind() == std::io::ErrorKind::WouldBlock || e.kind() == std::io::ErrorKind::TimedOut => {}
            Err(e) => return Err(e),
        }
    }
    Ok(())
}

// ---- pure helpers (unit tested) ---------------------------------------------------------

/// Offset (seconds to add to the system clock) from one NMEA sentence: `utc` is the time it
/// carries, `arrival_end` the system time its last byte arrived, `len` its length in bytes.
/// The wire time (`len * 10 / baud`) and the receiver's output delay are accounted for.
pub fn nmea_offset(utc: f64, arrival_end: f64, len: usize, baud: u32, receiver_delay: f64) -> f64 {
    let wire = len as f64 * 10.0 / baud.max(300) as f64;
    let start_of_sentence = arrival_end - wire;
    utc + receiver_delay - start_of_sentence
}

/// Days since 1970-01-01 for a civil date.
fn days_from_civil(y: i64, m: i64, d: i64) -> i64 {
    let y = if m <= 2 { y - 1 } else { y };
    let era = if y >= 0 { y } else { y - 399 } / 400;
    let yoe = y - era * 400;
    let doy = (153 * (m + if m > 2 { -3 } else { 9 }) + 2) / 5 + d - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146097 + doe - 719468
}

fn hms(s: &str) -> Option<f64> {
    if s.len() < 6 {
        return None;
    }
    let h: f64 = s.get(0..2)?.parse().ok()?;
    let m: f64 = s.get(2..4)?.parse().ok()?;
    let sec: f64 = s.get(4..)?.parse().ok()?;
    Some(h * 3600.0 + m * 60.0 + sec)
}

/// Parse a valid `RMC` or `ZDA` NMEA sentence into Unix UTC seconds. Checksums are verified.
/// RMC with status `V` (no fix) is rejected.
pub fn parse_nmea(line: &str) -> Option<f64> {
    let body = line.strip_prefix('$')?;
    let (payload, sum) = body.split_once('*')?;
    let want = u8::from_str_radix(sum.get(..2)?, 16).ok()?;
    if payload.bytes().fold(0u8, |a, b| a ^ b) != want {
        return None;
    }
    let f: Vec<&str> = payload.split(',').collect();
    let kind = f.first()?.get(2..)?;
    match kind {
        "RMC" if f.len() >= 10 && f[2] == "A" => {
            let t = hms(f[1])?;
            let d = f[9];
            let (dd, mm, yy): (i64, i64, i64) = (d.get(0..2)?.parse().ok()?, d.get(2..4)?.parse().ok()?, d.get(4..6)?.parse().ok()?);
            let year = if yy >= 80 { 1900 + yy } else { 2000 + yy };
            Some(days_from_civil(year, mm, dd) as f64 * 86400.0 + t)
        }
        "ZDA" if f.len() >= 5 => {
            let t = hms(f[1])?;
            let (dd, mm, yy): (i64, i64, i64) = (f[2].parse().ok()?, f[3].parse().ok()?, f[4].parse().ok()?);
            Some(days_from_civil(yy, mm, dd) as f64 * 86400.0 + t)
        }
        _ => None,
    }
}

#[derive(Debug, PartialEq)]
pub enum GpsdMsg {
    /// `real`: GPS time of the pulse; `clock`: system clock when it arrived (Unix seconds).
    Pps { real: f64, clock: f64 },
    Tpv { time: f64 },
}

fn json_num(line: &str, key: &str) -> Option<f64> {
    let pat = format!("\"{key}\":");
    let i = line.find(&pat)? + pat.len();
    let rest = line[i..].trim_start();
    let end = rest.find(|c: char| !(c.is_ascii_digit() || c == '.' || c == '-' || c == 'e' || c == 'E' || c == '+'))?;
    rest[..end].parse().ok()
}

fn json_str<'a>(line: &'a str, key: &str) -> Option<&'a str> {
    let pat = format!("\"{key}\":\"");
    let i = line.find(&pat)? + pat.len();
    let end = line[i..].find('"')?;
    Some(&line[i..i + end])
}

/// ISO-8601 UTC (`2025-01-02T03:04:05.250Z`) to Unix seconds.
pub fn parse_iso8601(s: &str) -> Option<f64> {
    let s = s.strip_suffix('Z').unwrap_or(s);
    let (date, time) = s.split_once('T')?;
    let mut d = date.split('-');
    let (y, m, day): (i64, i64, i64) = (d.next()?.parse().ok()?, d.next()?.parse().ok()?, d.next()?.parse().ok()?);
    let mut t = time.split(':');
    let (h, mi): (f64, f64) = (t.next()?.parse().ok()?, t.next()?.parse().ok()?);
    let sec: f64 = t.next()?.parse().ok()?;
    Some(days_from_civil(y, m, day) as f64 * 86400.0 + h * 3600.0 + mi * 60.0 + sec)
}

/// Parse one gpsd JSON line: `PPS` (always) or `TPV` with a fix (mode >= 2).
pub fn parse_gpsd(line: &str) -> Option<GpsdMsg> {
    if line.contains("\"class\":\"PPS\"") {
        let real = json_num(line, "real_sec")? + json_num(line, "real_nsec")? * 1e-9;
        let clock = json_num(line, "clock_sec")? + json_num(line, "clock_nsec")? * 1e-9;
        return Some(GpsdMsg::Pps { real, clock });
    }
    if line.contains("\"class\":\"TPV\"") && json_num(line, "mode").unwrap_or(0.0) >= 2.0 {
        return Some(GpsdMsg::Tpv { time: parse_iso8601(json_str(line, "time")?)? });
    }
    None
}
