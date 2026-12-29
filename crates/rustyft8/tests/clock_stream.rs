// SPDX-FileCopyrightText: 2026 John Rudolf Lewis (N0YPR)
// SPDX-License-Identifier: GPL-3.0-or-later
//! End-to-end: a stream whose timestamps are wrong must fix itself, using each clock source.

use rustyft8::clock::{ClockMode, GpsConfig, GpsMonitor, GpsSource};
use rustyft8::ft8::decode::Params;
use rustyft8::audio::sim::{simulate, Rng, SimSignal};
use rustyft8::stream::{Stage, StreamDecoder};
use std::io::Write;
use std::net::TcpListener;
use std::time::Duration;

/// One true 15 s slot of a crowded band with distinct messages (`k` selects the traffic).
fn frame(k: u64) -> Vec<f32> {
    let mut r = Rng::new(40 + k);
    let mut sigs: Vec<SimSignal> = Vec::new();
    while sigs.len() < 8 {
        let f = 300.0 + 2800.0 * r.uniform();
        if sigs.iter().all(|s| (s.freq - f).abs() > 25.0) {
            let n = sigs.len() as u64;
            sigs.push(SimSignal {
                message: format!("CQ W{}{}{} FN{}{}", k % 10, "ABCDEFGH".chars().nth(n as usize).unwrap(), "XYZ".chars().nth((n % 3) as usize).unwrap(), n % 10, k % 10),
                freq: (f * 10.0).round() / 10.0,
                dt: -0.2 + 0.4 * r.uniform(),
                snr_db: -16.0 + 8.0 * r.uniform(),
            });
        }
    }
    simulate(&sigs, 900 + k, 100.0)
}

/// Feed `slots` consecutive true slots, stamped by a system clock that is `err` seconds ahead
/// of the truth, in 0.1 s chunks. Returns the number of decodes per slot.
fn run(sd: &mut StreamDecoder, slots: u64, err: f64) -> Vec<usize> {
    let base = 1_700_000_000.0 - (1_700_000_000.0 % 30.0); // true time of slot 0
    let mut per_slot = vec![0usize; slots as usize];
    for k in 0..slots {
        let audio = frame(k);
        for (c, chunk) in audio.chunks(1200).enumerate() {
            let true_t = base + 15.0 * k as f64 + c as f64 * 0.1;
            for ev in sd.push(chunk, true_t + err) {
                let slot = ((ev.slot_start - (base)) / 15.0).round() as i64; // corrected slot index
                if slot >= 0 && (slot as usize) < per_slot.len() {
                    per_slot[slot as usize] += ev.decodes.len();
                }
                assert!(matches!(ev.stage, Stage::Early | Stage::Final));
            }
        }
    }
    per_slot
}

#[test]
fn decode_mode_pulls_in_a_near_miss() {
    let mut sd = StreamDecoder::new(Params::default());
    sd.set_clock_mode(ClockMode::Decodes);
    let shared = sd.shared_offset(); // taken before any correction, as the transmitter does
    let per_slot = run(&mut sd, 4, 0.8); // clock 0.8 s fast
    let off = sd.clock().offset();
    assert!((off + 0.8).abs() < 0.12, "offset {off:.3}, want -0.8");
    assert_eq!(shared.get(), off, "other threads see the decoder's correction");
    let adj = sd.take_adjustments();
    assert!(!adj.is_empty() && adj[0].source == ClockMode::Decodes);
    // The stream starts 0.8 s into "slot 0" by its own clock, so that slot is skipped as a late
    // join. Slot 1 is cut 0.8 s early (DT +0.8) and still decodes; later slots are corrected.
    assert_eq!(per_slot[0], 0, "late join is skipped: {per_slot:?}");
    assert!(per_slot[1] >= 6 && per_slot[3] >= 6, "decodes per slot: {per_slot:?}");
}

#[test]
fn audio_mode_recovers_from_a_clock_decoding_cannot_survive() {
    let mut sd = StreamDecoder::new(Params::default());
    sd.set_clock_mode(ClockMode::Audio);
    let per_slot = run(&mut sd, 6, 5.3); // 5.3 s fast: slots are cut in the wrong place
    let off = sd.clock().offset();
    // Only known modulo 15 s: -5.3 (or +9.7).
    let want = -5.3;
    let wrapped = (off - want + 7.5).rem_euclid(15.0) - 7.5;
    assert!(wrapped.abs() < 0.25, "offset {off:.2}, want {want} mod 15");
    assert!(per_slot[0] <= 2, "the mis-cut first slot should not decode: {per_slot:?}");
    assert!(per_slot[5] >= 5, "after the lock decoding works again: {per_slot:?}");
    assert!(sd.take_adjustments().iter().any(|a| a.source == ClockMode::Audio));
}

#[test]
fn gps_mode_follows_gpsd_pps() {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let addr = listener.local_addr().unwrap().to_string();
    std::thread::spawn(move || {
        let (mut s, _) = listener.accept().unwrap();
        for _ in 0..200 {
            let now = rustyft8::clock::system_now();
            let real = now - 1.25; // the receiver says our system clock is 1.25 s fast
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
    let mut sd = StreamDecoder::new(Params::default());
    let clock = sd.shared_offset().clock();
    sd.attach_gps(GpsMonitor::spawn(GpsSource::Gpsd(addr), GpsConfig::default()));
    let silence = vec![0f32; 1200];
    for _ in 0..60 {
        std::thread::sleep(Duration::from_millis(50));
        sd.push(&silence, rustyft8::clock::system_now());
        if sd.clock().offset().abs() > 0.1 {
            break;
        }
    }
    assert!((sd.clock().offset() + 1.25).abs() < 0.01, "offset {}", sd.clock().offset());
    assert!(sd.take_adjustments().iter().any(|a| a.source == ClockMode::Gps));
    // A clock handed out earlier (to the transmitter, say) now reads GPS time.
    let behind = rustyft8::clock::system_now() - clock();
    assert!((behind - 1.25).abs() < 0.02, "shared clock is {behind:.3} s behind the system clock, want 1.25");
}

#[test]
fn default_stream_uses_the_system_clock_untouched() {
    use rustyft8::clock::ClockMode;
    let mut sd = StreamDecoder::new(Params::default());
    assert_eq!(sd.clock().mode(), ClockMode::System);
    // Even a stream whose clock is 5 s off must not be "corrected" unless the user opts in.
    run(&mut sd, 3, 5.0);
    assert_eq!(sd.clock().offset(), 0.0);
    assert_eq!(sd.shared_offset().get(), 0.0);
    assert!(sd.take_adjustments().is_empty());
}
