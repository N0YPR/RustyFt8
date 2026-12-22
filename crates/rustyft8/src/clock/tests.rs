// SPDX-FileCopyrightText: 2026 John Rudolf Lewis (N0YPR)
// SPDX-License-Identifier: GPL-3.0-or-later
use super::gps::*;
use super::*;
use crate::ft8::decode::Decoded;
use crate::audio::sim::{simulate, SimSignal};
use std::io::Read;
use std::net::TcpListener;
use std::time::Duration;

fn dec(dt: f32) -> Decoded {
    Decoded { message: "X".into(), snr: -10, dt, freq: 1000.0, sync: 5.0, ap_type: 0, quality: 1.0 }
}

// ---- decodes -----------------------------------------------------------------------------

#[test]
fn decode_estimate_uses_median_and_rejects_outliers() {
    // Our clock is 0.8 s ahead: stations appear 0.8 s early (DT -0.8) with scatter, plus two
    // stations with badly wrong clocks.
    let dts = [-0.8, -0.7, -0.9, -0.75, -0.85, -0.8, 1.9, -3.0];
    let d: Vec<Decoded> = dts.iter().map(|&x| dec(x)).collect();
    let e = estimate_from_decodes(&d, 0.0).unwrap();
    assert!((e.delta - 0.8).abs() < 0.05, "{e:?}");
    assert_eq!(e.n, 6, "outliers dropped");
    assert!(estimate_from_decodes(&d[..2], 0.0).is_none(), "needs three decodes");
    // expected_dt shifts the target.
    let e2 = estimate_from_decodes(&d, -0.8).unwrap();
    assert!(e2.delta.abs() < 0.05);
}

#[test]
fn tracker_damps_and_respects_deadband() {
    let mut t = ClockTracker::new(ClockMode::Decodes);
    let d: Vec<Decoded> = [-1.0f32; 6].iter().map(|&x| dec(x)).collect();
    let a = t.observe_decodes(&d).unwrap();
    assert!((a.new_offset - 0.7).abs() < 1e-9, "70% of the 1.0 s error: {a:?}");
    // A 0.02 s residual is inside the deadband.
    let small: Vec<Decoded> = [0.02f32; 6].iter().map(|&x| dec(x)).collect();
    assert!(t.observe_decodes(&small).is_none());
    // Wrong mode does nothing.
    let mut t2 = ClockTracker::new(ClockMode::System);
    assert!(t2.observe_decodes(&d).is_none());
    assert!((t.utc_to_system(t.system_to_utc(100.0)) - 100.0).abs() < 1e-9);
}

// ---- GPS parsing -------------------------------------------------------------------------

#[test]
fn nmea_parsing() {
    let t = parse_nmea("$GPRMC,123519.00,A,4807.038,N,01131.000,E,022.4,084.4,230394,003.1,W*44").unwrap();
    assert_eq!(t, 764_426_119.0);
    assert_eq!(parse_nmea("$GPZDA,201530.00,04,07,2002,00,00*60").unwrap(), 1_025_813_730.0);
    assert!(parse_nmea("$GNRMC,010203.50,V,,,,,,,020125,,*00").is_none(), "no fix");
    assert!(parse_nmea("$GPRMC,123519.00,A,4807.038,N,01131.000,E,022.4,084.4,230394,003.1,W*45").is_none(), "bad checksum");
    assert!(parse_nmea("$GPGGA,123519,4807.038,N*00").is_none());
    assert!(parse_nmea("garbage").is_none());
}

#[test]
fn gpsd_parsing() {
    let pps = r#"{"class":"PPS","device":"/dev/ttyACM0","real_sec":1700000001,"real_nsec":0,"clock_sec":1700000000,"clock_nsec":250000000,"precision":-20,"qErr":0}"#;
    match parse_gpsd(pps).unwrap() {
        GpsdMsg::Pps { real, clock } => assert!((real - clock - 0.75).abs() < 1e-9),
        m => panic!("{m:?}"),
    }
    let tpv = r#"{"class":"TPV","device":"/dev/ttyACM0","mode":3,"time":"2023-11-14T22:13:20.500Z","lat":1.0}"#;
    assert_eq!(parse_gpsd(tpv), Some(GpsdMsg::Tpv { time: 1_700_000_000.5 }));
    assert_eq!(parse_gpsd(r#"{"class":"TPV","mode":1,"time":"2023-11-14T22:13:20.500Z"}"#), None, "no fix");
    assert_eq!(parse_gpsd(r#"{"class":"SKY"}"#), None);
}

#[test]
fn nmea_latency_arithmetic() {
    // Sentence for second 100.0 whose last byte arrived at system 99.5 + 0.25 delay + wire time.
    let len = 70;
    let wire = len as f64 * 10.0 / 4800.0;
    let o = nmea_offset(100.0, 100.0 + 0.25 + wire - 0.6, len, 4800, 0.25);
    // true UTC = system + 0.6, so the offset is 0.6 once the 0.25 s receiver delay is known
    assert!((o - 0.6).abs() < 1e-9, "{o}");
}

// ---- GPS monitor over a fake gpsd ---------------------------------------------------------

#[test]
fn gpsd_pps_gives_precise_offset() {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let addr = listener.local_addr().unwrap().to_string();
    std::thread::spawn(move || {
        use std::io::Write;
        let (mut s, _) = listener.accept().unwrap();
        for _ in 0..40 {
            let now = system_now();
            // The "GPS" clock is 0.73 s ahead of the system clock.
            let real = now + 0.73;
            let line = format!(
                "{{\"class\":\"PPS\",\"real_sec\":{},\"real_nsec\":{},\"clock_sec\":{},\"clock_nsec\":{}}}\n",
                real.floor() as i64,
                ((real - real.floor()) * 1e9) as i64,
                now.floor() as i64,
                ((now - now.floor()) * 1e9) as i64
            );
            if s.write_all(line.as_bytes()).is_err() {
                return;
            }
            std::thread::sleep(Duration::from_millis(50));
        }
    });
    let mon = GpsMonitor::spawn(GpsSource::Gpsd(addr), GpsConfig::default());
    let mut got = None;
    for _ in 0..60 {
        std::thread::sleep(Duration::from_millis(50));
        got = mon.latest();
        if got.map(|g| g.n >= 3).unwrap_or(false) {
            break;
        }
    }
    let g = got.expect("no gps offset");
    assert!(g.precise);
    assert!((g.offset - 0.73).abs() < 0.01, "{g:?}");
    let mut t = ClockTracker::new(ClockMode::Gps);
    let adj = t.observe_gps(&g).unwrap();
    assert!((t.offset() - 0.73).abs() < 0.01 && adj.confidence == 1.0);
}

/// A fake NMEA receiver whose clock is `lead` seconds ahead of the system clock: it emits an
/// RMC sentence at the start of each of its own seconds.
struct FakeNmea {
    lead: f64,
    left: u32,
    pending: std::collections::VecDeque<u8>,
}

fn civil(days: i64) -> (i64, i64, i64) {
    let z = days + 719468;
    let era = z.div_euclid(146097);
    let doe = z.rem_euclid(146097);
    let yoe = (doe - doe / 1460 + doe / 36524 - doe / 146096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    (yoe + era * 400 + if m <= 2 { 1 } else { 0 }, m, d)
}

impl Read for FakeNmea {
    fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
        if self.pending.is_empty() {
            if self.left == 0 {
                return Ok(0);
            }
            self.left -= 1;
            let next = (system_now() + self.lead).floor() + 1.0;
            let wait = next - self.lead - system_now();
            std::thread::sleep(Duration::from_secs_f64(wait.max(0.0)));
            let secs = next as i64;
            let (y, m, d) = civil(secs.div_euclid(86400));
            let tod = secs.rem_euclid(86400);
            let body = format!(
                "GPRMC,{:02}{:02}{:02}.00,A,4807.038,N,01131.000,E,000.0,000.0,{:02}{:02}{:02},,",
                tod / 3600,
                tod / 60 % 60,
                tod % 60,
                d,
                m,
                y % 100
            );
            let sum = body.bytes().fold(0u8, |a, b| a ^ b);
            self.pending.extend(format!("${body}*{sum:02X}\r\n").bytes());
        }
        buf[0] = self.pending.pop_front().unwrap();
        Ok(1)
    }
}

#[test]
fn nmea_stream_gives_offset_within_wire_time() {
    let src = FakeNmea { lead: 0.6, left: 5, pending: Default::default() };
    let mon = GpsMonitor::spawn(
        GpsSource::NmeaStream(Box::new(src)),
        GpsConfig { baud: 115_200, receiver_delay: 0.0, window: 15 },
    );
    let mut got = None;
    for _ in 0..120 {
        std::thread::sleep(Duration::from_millis(100));
        got = mon.latest();
        if got.is_some() {
            break;
        }
    }
    let g = got.expect("no estimate after 3+ sentences");
    assert!(!g.precise);
    // Instant-arrival sentences: the offset equals the receiver's lead (minus ~6 ms wire time).
    assert!((g.offset - 0.6).abs() < 0.05, "{g:?}");
}

// ---- audio -------------------------------------------------------------------------------

/// Continuous multi-slot audio with a known set of stations, as heard by a receiver whose
/// clock reads `err` seconds ahead of true time. Returns (audio, corrected-clock time of the
/// first sample).
fn make_audio(err: f64, seconds: usize, seed: u64, dts: [f64; 4]) -> (Vec<f32>, f64) {
    let msgs = ["CQ K1ABC FN42", "W9XYZ N0YPR -11", "N0YPR W9XYZ R-09", "CQ DX G4ABC IO91", "K1ABC DL1AAA RR73"];
    let nframes = seconds.div_ceil(15) + 1;
    let mut audio: Vec<f32> = Vec::new();
    for f in 0..nframes {
        let sigs: Vec<SimSignal> = (0..4)
            .map(|k| SimSignal {
                message: msgs[(f + k) % msgs.len()].into(),
                freq: 500.0 + 650.0 * k as f64 + 23.0 * f as f64,
                dt: dts[k],
                snr_db: -13.0 + 2.0 * k as f64,
            })
            .collect();
        audio.extend(simulate(&sigs, seed + f as u64, 100.0));
    }
    // The recording starts 3.37 s into frame 0 (an arbitrary moment, as when the app starts).
    let skip = (3.37 * 12000.0) as usize;
    let audio = audio[skip..skip + seconds * 12000].to_vec();
    // True time of audio[0] is 3.37 s past a boundary; our clock reads err ahead of that.
    (audio, 3.37 + err + 15.0 * 100_000.0)
}

#[test]
fn audio_estimator_is_unbiased_for_perfectly_timed_stations() {
    for err in [0.0, 0.6, -0.9, 2.5, -4.2, 6.8, -7.4] {
        let (audio, t_start) = make_audio(err, 45, 7, [0.0; 4]);
        let e = estimate_from_audio(&audio, t_start, 0.0).expect("no estimate");
        let want = super::wrap_slot(-err);
        assert!(
            super::wrap_slot(e.delta - want).abs() < 0.06,
            "clock error {err}: estimated correction {:.3}, want {:.3} ({e:?})",
            e.delta,
            want
        );
        assert!(e.confidence > 0.6 && e.signals >= 5, "{e:?}");
    }
}

#[test]
fn audio_estimator_tolerates_stations_with_their_own_clock_errors() {
    // Stations 0.25 s late / 0.15 s early etc.: the estimate lands within their scatter.
    for err in [1.4, -3.3, 5.9] {
        let (audio, t_start) = make_audio(err, 45, 11, [0.1, -0.15, 0.25, 0.0]);
        let e = estimate_from_audio(&audio, t_start, 0.0).expect("no estimate");
        let want = super::wrap_slot(-err);
        assert!(super::wrap_slot(e.delta - want).abs() < 0.2, "clock error {err}: {e:?} want {want:.2}");
        assert!(e.confidence > 0.5, "{e:?}");
    }
}

#[test]
fn audio_estimator_rejects_noise() {
    // Pure noise, no stations: must not claim a lock.
    let mut rng = crate::audio::sim::Rng::new(3);
    let audio: Vec<f32> = (0..45 * 12000).map(|_| (rng.gauss() * 300.0) as f32).collect();
    match estimate_from_audio(&audio, 0.0, 0.0) {
        None => {}
        Some(e) => assert!(e.confidence < 0.5, "false lock on noise: {e:?}"),
    }
    // Too little audio.
    assert!(estimate_from_audio(&audio[..10 * 12000], 0.0, 0.0).is_none());
}


#[test]
fn system_clock_is_the_default_and_can_be_returned_to() {
    assert_eq!(ClockMode::default(), ClockMode::System);
    let mut t = ClockTracker::default();
    assert_eq!((t.mode(), t.offset()), (ClockMode::System, 0.0));
    // The system mode never estimates anything, whatever it is shown.
    let d: Vec<Decoded> = [-1.0f32; 6].iter().map(|&x| dec(x)).collect();
    assert!(t.observe_decodes(&d).is_none() && t.offset() == 0.0);
    // Picking a source lets it correct the clock; going back to System removes the correction.
    t.set_mode(ClockMode::Decodes);
    assert!(t.observe_decodes(&d).is_some() && t.offset() != 0.0);
    t.set_mode(ClockMode::System);
    assert_eq!(t.offset(), 0.0);
    // A hand-set offset is allowed in System mode and left alone.
    t.set_offset(0.4);
    assert!(t.observe_decodes(&d).is_none());
    assert_eq!(t.offset(), 0.4);
}
