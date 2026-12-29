// SPDX-FileCopyrightText: 2026 John Rudolf Lewis (N0YPR)
// SPDX-License-Identifier: GPL-3.0-or-later
//! The transmit path end to end, with simulated time and no radio: the scheduler keys a mock
//! PTT and plays into a buffer, and what it played is put back into a slot of noisy audio and
//! decoded by the real decoder.

use rustyft8::{Decoder, Params};
use rustyft8_server::audio::{AudioError, AudioSink, WavSink};
use rustyft8_server::tx::{Ptt, PttError, TxConfig, TxEvent, TxRequest, TxScheduler};
use std::sync::{Arc, Mutex};

const SLOT: f64 = 1_766_448_030.0; // a :30 slot boundary

/// Each transmission the capture sink was given: (start time, samples).
type Played = Arc<Mutex<Vec<(f64, Vec<f32>)>>>;

/// What the mocks saw, in order: ("ptt on"/"ptt off"/"play"/"stop", time).
#[derive(Clone, Default)]
struct Log {
    now: Arc<Mutex<f64>>,
    events: Arc<Mutex<Vec<(&'static str, f64)>>>,
    played: Played,
}

impl Log {
    fn push(&self, what: &'static str) {
        let t = *self.now.lock().unwrap();
        self.events.lock().unwrap().push((what, t));
    }
    fn times(&self, what: &str) -> Vec<f64> {
        self.events.lock().unwrap().iter().filter(|(w, _)| *w == what).map(|(_, t)| *t).collect()
    }
}

struct MockPtt(Log, bool);
impl Ptt for MockPtt {
    fn set(&mut self, on: bool) -> Result<(), PttError> {
        if self.1 && on {
            return Err(PttError("radio not answering".into()));
        }
        self.0.push(if on { "ptt on" } else { "ptt off" });
        Ok(())
    }
    fn describe(&self) -> String {
        "mock".into()
    }
}

/// Plays "in real time" against the simulated clock.
struct CaptureSink(Log, Option<f64>);
impl AudioSink for CaptureSink {
    fn play(&mut self, samples: Vec<f32>, time: f64) -> Result<(), AudioError> {
        self.0.push("play");
        self.1 = Some(time + samples.len() as f64 / 12_000.0);
        self.0.played.lock().unwrap().push((time, samples));
        Ok(())
    }
    fn stop(&mut self) {
        self.0.push("stop");
        self.1 = None;
    }
    fn is_playing(&self) -> bool {
        self.1.is_some_and(|end| *self.0.now.lock().unwrap() < end)
    }
    fn describe(&self) -> String {
        "capture".into()
    }
}

fn scheduler(log: &Log, source: impl FnMut(f64) -> Option<TxRequest> + Send + 'static) -> TxScheduler {
    TxScheduler::new(
        TxConfig::default(),
        Box::new(source),
        Box::new(CaptureSink(log.clone(), None)),
        Box::new(MockPtt(log.clone(), false)),
    )
}

/// Tick every 10 ms from `from` to `to` (seconds relative to SLOT), collecting events.
fn run(s: &mut TxScheduler, log: &Log, from: f64, to: f64) -> Vec<TxEvent> {
    let mut ev = Vec::new();
    let mut t = from;
    while t <= to {
        *log.now.lock().unwrap() = SLOT + t;
        ev.extend(s.tick(SLOT + t));
        t += 0.01;
    }
    ev
}

fn cq(_slot: f64) -> Option<TxRequest> {
    Some(TxRequest { message: "CQ N0YPR DN70".into(), freq: 1500.0 })
}

/// Put what was played into the slot it belongs to, add noise, and decode.
fn decode_played(log: &Log) -> Vec<rustyft8::Decoded> {
    let mut frame = vec![0f32; 15 * 12_000];
    let mut seed: u32 = 12345;
    for s in frame.iter_mut() {
        seed ^= seed << 13;
        seed ^= seed >> 17;
        seed ^= seed << 5;
        *s = (seed as f32 / u32::MAX as f32 - 0.5) * 600.0;
    }
    for (time, samples) in log.played.lock().unwrap().iter() {
        let start = ((time - SLOT) * 12_000.0).round() as usize;
        for (i, v) in samples.iter().enumerate() {
            if let Some(f) = frame.get_mut(start + i) {
                *f += v * 32767.0 * 0.05; // well above the noise, as a nearby station would be
            }
        }
    }
    Decoder::new().decode(&frame, &Params::default())
}

#[test]
fn transmits_on_time_and_decodes() {
    let log = Log::default();
    let mut s = scheduler(&log, cq);
    let ev = run(&mut s, &log, -1.0, 14.0);

    // PTT leads the audio by 0.2 s, the audio starts 0.5 s into the slot, PTT drops after it.
    let on = log.times("ptt on");
    let play = log.times("play");
    let off = log.times("ptt off");
    assert_eq!((on.len(), play.len(), off.len()), (1, 1, 1), "{:?}", log.events.lock().unwrap());
    assert!((on[0] - (SLOT + 0.3)).abs() < 0.011, "keyed at {}", on[0] - SLOT);
    assert!((play[0] - (SLOT + 0.5)).abs() < 0.011, "audio at {}", play[0] - SLOT);
    let end = SLOT + 0.5 + 12.64;
    assert!(off[0] >= end + 0.1 && off[0] < end + 0.12, "unkeyed at {}", off[0] - SLOT);
    assert!(matches!(&ev[..], [TxEvent::Keyed { .. }, TxEvent::Started { late, .. }, TxEvent::Finished { .. }] if *late == 0.0), "{ev:?}");

    // The level is applied: peak = TxConfig::default().level.
    let peak = log.played.lock().unwrap()[0].1.iter().fold(0f32, |m, v| m.max(v.abs()));
    assert!((peak - 0.5).abs() < 0.01, "peak {peak}");

    let d = decode_played(&log);
    let ours = d.iter().find(|d| d.message == "CQ N0YPR DN70").expect("our own transmission decodes");
    assert!((ours.freq - 1500.0).abs() <= 1.0, "freq {}", ours.freq);
    assert!(ours.dt.abs() <= 0.1, "DT {}", ours.dt);
}

#[test]
fn a_late_reply_goes_out_late_but_aligned() {
    // The reply is only ready 0.9 s into the slot (as after a slow final decode).
    let log = Log::default();
    let now = log.now.clone();
    let mut s = scheduler(&log, move |slot| (*now.lock().unwrap() >= slot + 0.9).then(|| cq(slot)).flatten());
    let ev = run(&mut s, &log, -1.0, 14.0);

    let play = log.times("play")[0] - SLOT;
    assert!((play - 1.1).abs() < 0.011, "audio starts PTT-lead after the reply, at {play}");
    let late = ev.iter().find_map(|e| match e { TxEvent::Started { late, .. } => Some(*late), _ => None }).unwrap();
    assert!((late - 0.6).abs() < 0.011, "late {late}");
    // The front was cut, so the rest still sits where it belongs: DT stays 0.
    let len = log.played.lock().unwrap()[0].1.len();
    assert_eq!(len, 79 * 1920 - (late * 12_000.0).round() as usize);
    let d = decode_played(&log);
    let ours = d.iter().find(|d| d.message == "CQ N0YPR DN70").expect("a 0.6 s late start still decodes");
    assert!(ours.dt.abs() <= 0.1, "DT {}", ours.dt);
}

#[test]
fn too_late_waits_for_a_later_slot() {
    // Ready only 2 s in: past the 1.5 s window, so not this slot but the next one it is asked about.
    let log = Log::default();
    let now = log.now.clone();
    let asked = Arc::new(Mutex::new(Vec::new()));
    let a = asked.clone();
    let mut s = scheduler(&log, move |slot| {
        let t = *now.lock().unwrap();
        a.lock().unwrap().push((slot, t));
        (t >= SLOT + 2.0).then(|| cq(slot)).flatten()
    });
    run(&mut s, &log, -1.0, 14.0);
    assert!(log.times("ptt on").is_empty(), "nothing keyed in this slot");
    let last_ask = asked.lock().unwrap().iter().filter(|(slot, _)| *slot == SLOT).map(|(_, t)| *t).fold(0.0, f64::max);
    assert!(last_ask - SLOT <= 1.81, "stopped asking when the window closed (asked at {})", last_ask - SLOT);

    run(&mut s, &log, 14.0, 16.0);
    let play = log.times("play");
    assert_eq!(play.len(), 1);
    assert!((play[0] - (SLOT + 15.5)).abs() < 0.011, "next slot, on time");
}

#[test]
fn nothing_happens_when_the_source_has_nothing() {
    let log = Log::default();
    let mut s = scheduler(&log, |_| None);
    assert!(run(&mut s, &log, -1.0, 31.0).is_empty());
    assert!(log.events.lock().unwrap().is_empty());
}

#[test]
fn halt_cuts_audio_and_unkeys_and_does_not_resend_that_slot() {
    let log = Log::default();
    let mut s = scheduler(&log, cq);
    run(&mut s, &log, -1.0, 5.0);
    assert!(s.is_transmitting());
    *log.now.lock().unwrap() = SLOT + 5.0;
    let ev = s.halt();
    assert_eq!(ev, vec![TxEvent::Halted { slot_start: SLOT }]);
    assert!(!s.is_transmitting());
    let t = |w| log.times(w).last().copied().unwrap() - SLOT;
    assert!((t("stop") - 5.0).abs() < 1e-9 && (t("ptt off") - 5.0).abs() < 1e-9, "immediately");
    // Not re-keyed in the same slot; the next slot is asked again.
    run(&mut s, &log, 5.0, 14.9);
    assert_eq!(log.times("ptt on").len(), 1);
    run(&mut s, &log, 14.9, 16.0);
    assert_eq!(log.times("ptt on").len(), 2);
}

#[test]
fn dropping_the_scheduler_unkeys() {
    let log = Log::default();
    let mut s = scheduler(&log, cq);
    run(&mut s, &log, -1.0, 3.0);
    drop(s);
    let ev = log.events.lock().unwrap().clone();
    assert_eq!(ev.last().map(|e| e.0), Some("ptt off"), "{ev:?}");
}

#[test]
fn a_bad_message_fails_without_keying() {
    let log = Log::default();
    let mut s = scheduler(&log, |_| Some(TxRequest { message: "THIS IS FAR TOO LONG FOR FT8".into(), freq: 1500.0 }));
    let ev = run(&mut s, &log, -1.0, 2.0);
    assert!(log.times("ptt on").is_empty());
    assert!(matches!(&ev[..], [TxEvent::Failed { error, .. }] if error.contains("cannot be sent as written")), "{ev:?}");
}

#[test]
fn a_ptt_failure_is_reported_and_nothing_plays() {
    let log = Log::default();
    let mut s = TxScheduler::new(
        TxConfig::default(),
        Box::new(cq),
        Box::new(CaptureSink(log.clone(), None)),
        Box::new(MockPtt(log.clone(), true)),
    );
    let ev = run(&mut s, &log, -1.0, 2.0);
    assert!(log.times("play").is_empty());
    assert!(matches!(&ev[..], [TxEvent::Failed { error, .. }] if error.contains("radio not answering")), "{ev:?}");
}

#[test]
fn wav_sink_writes_a_file_the_decoder_reads() {
    let dir = std::env::temp_dir().join(format!("rustyft8-tx-{}", std::process::id()));
    let log = Log::default();
    let mut s = TxScheduler::new(
        TxConfig::default(),
        Box::new(|_| Some(TxRequest { message: "K1ABC N0YPR -12".into(), freq: 1234.0 })),
        Box::new(WavSink::new(&dir, 15.0).unwrap()),
        Box::new(MockPtt(log.clone(), false)),
    );
    run(&mut s, &log, -1.0, 14.0);
    let path = dir.join("251223_000030.wav");
    let samples = rustyft8::read_wav(&path).expect("named after the slot, as WSJT-X names recordings");
    let d = Decoder::new().decode(&samples, &Params::default());
    assert!(d.iter().any(|d| d.message == "K1ABC N0YPR -12" && (d.freq - 1234.0).abs() <= 1.0), "{d:?}");
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn the_runner_keys_and_halts_against_a_real_clock() {
    use rustyft8_server::tx::{system_time, TxRunner, Vox};
    use std::time::Duration;
    // A clock shifted so a slot boundary is 0.25 s away: keying is due almost at once.
    let start = system_time();
    let shift = (SLOT - 0.25) - start;
    let log = Log::default();
    let sink = CaptureSink(log.clone(), None);
    let s = TxScheduler::new(TxConfig::default(), Box::new(cq), Box::new(sink), Box::new(Vox));
    let r = TxRunner::spawn(s, move || system_time() + shift);
    assert!(matches!(r.next_event(Duration::from_secs(2)), Some(TxEvent::Keyed { .. })));
    assert!(matches!(r.next_event(Duration::from_secs(2)), Some(TxEvent::Started { .. })));
    r.halt();
    assert!(matches!(r.next_event(Duration::from_secs(2)), Some(TxEvent::Halted { .. })));
    assert_eq!(log.times("stop").len(), 1, "audio stopped");
}

// ---- tone ------------------------------------------------------------------------------

fn at(log: &Log, t: f64) -> f64 {
    *log.now.lock().unwrap() = SLOT + t;
    SLOT + t
}

#[test]
fn a_tone_keys_now_and_is_steady_until_stopped() {
    let log = Log::default();
    let mut s = scheduler(&log, |_| None);
    // Mid-slot: a tone does not wait for a slot boundary.
    let ev = s.tone(true, 1000.0, at(&log, 5.3));
    assert_eq!(ev, vec![TxEvent::ToneStarted { freq: 1000.0 }]);
    assert!(s.is_tone() && s.is_transmitting());
    assert_eq!(log.times("ptt on"), vec![SLOT + 5.3]);
    assert_eq!(log.times("play"), vec![SLOT + 5.3]);

    let (_, tone) = log.played.lock().unwrap()[0].clone();
    let lead = (0.2 * 12_000.0) as usize;
    assert!(tone[..lead].iter().all(|v| *v == 0.0), "silent while the radio switches over");
    let second = &tone[lead + 1200..lead + 13_200]; // one second, after the ramp
    let crossings = second.windows(2).filter(|w| w[0] < 0.0 && w[1] >= 0.0).count();
    assert!((crossings as i32 - 1000).abs() <= 1, "{crossings} cycles in a second: 1000 Hz");
    let peak = second.iter().fold(0f32, |m, v| m.max(v.abs()));
    assert!((peak - 0.5).abs() < 0.01, "at the TX level: {peak}");

    run(&mut s, &log, 5.3, 20.0);
    assert!(s.is_tone(), "keeps going, across slot boundaries");
    let ev = s.tone(false, 1000.0, at(&log, 20.0));
    assert_eq!(ev, vec![TxEvent::ToneStopped { reason: "stopped" }]);
    assert!(!s.is_transmitting());
    assert_eq!(log.times("ptt off"), vec![SLOT + 20.0]);
}

#[test]
fn the_level_changes_at_once_during_a_tone_and_for_later_transmissions() {
    let log = Log::default();
    let mut s = scheduler(&log, cq);
    s.tone(true, 1000.0, at(&log, 3.0));
    // Turned down while it plays, as when watching the ALC: the tone carries on, in phase, at
    // the new level; PTT is not touched.
    s.set_level(0.1, at(&log, 4.0)).unwrap();
    assert_eq!(log.times("ptt on").len(), 1, "stays keyed");
    let played = log.played.lock().unwrap().clone();
    assert_eq!(played.len(), 2, "the rest of the tone replaces what was queued");
    let (t, again) = &played[1];
    assert_eq!(*t, SLOT + 4.0);
    let after = &again[1200..13_200];
    let peak = after.iter().fold(0f32, |m, v| m.max(v.abs()));
    assert!((peak - 0.1).abs() < 0.005, "at the new level: {peak}");
    // In phase: the first new sample continues the original tone (0.8 s into its audio).
    let w = 2.0 * std::f64::consts::PI * 1000.0 / 12_000.0;
    let expect = (w * (0.8 * 12_000.0)).sin() as f32 * 0.5;
    assert!((again[0] - expect).abs() < 0.01, "continues the waveform: {} vs {expect}", again[0]);
    let remaining = (0.2 + s.config().tone_max - 1.0) * 12_000.0;
    assert!((again.len() as f64 - remaining).abs() < 2.0, "to the same end: {}", again.len());

    s.tone(false, 1000.0, at(&log, 5.0));
    assert!(s.set_level(1.5, at(&log, 5.0)).is_err() && s.set_level(f32::NAN, at(&log, 5.0)).is_err());
    assert_eq!(s.config().level, 0.1, "a refused level changes nothing");
    run(&mut s, &log, 5.0, 31.0);
    let (_, ft8) = log.played.lock().unwrap().last().unwrap().clone();
    let peak = ft8.iter().fold(0f32, |m, v| m.max(v.abs()));
    assert!((peak - 0.1).abs() < 0.01, "the next transmission at the new level: {peak}");
}

#[test]
fn a_tone_stops_by_itself_after_the_limit() {
    let log = Log::default();
    let mut s = TxScheduler::new(
        TxConfig { tone_max: 2.0, ..TxConfig::default() },
        Box::new(|_: f64| None),
        Box::new(CaptureSink(log.clone(), None)),
        Box::new(MockPtt(log.clone(), false)),
    );
    s.tone(true, 1500.0, at(&log, 1.0));
    let ev = run(&mut s, &log, 1.0, 4.0);
    assert_eq!(ev, vec![TxEvent::ToneStopped { reason: "timeout" }]);
    let off = log.times("ptt off")[0] - SLOT;
    assert!((off - 3.2).abs() < 0.011, "after lead + limit: {off}");
}

#[test]
fn a_tone_cuts_a_transmission_and_none_starts_during_it() {
    let log = Log::default();
    let mut s = scheduler(&log, cq);
    run(&mut s, &log, -1.0, 3.0);
    let ev = s.tone(true, 1500.0, at(&log, 3.0));
    assert_eq!(ev, vec![TxEvent::Halted { slot_start: SLOT }, TxEvent::ToneStarted { freq: 1500.0 }]);
    run(&mut s, &log, 3.0, 25.0);
    assert_eq!(log.times("play").len(), 2, "the CQ, then the tone: nothing in the slot at +15");
    s.tone(false, 1500.0, at(&log, 25.0));
    run(&mut s, &log, 25.0, 31.0);
    assert_eq!(log.times("play").len(), 3, "transmissions resume at the next slot");
}

#[test]
fn halt_or_drop_ends_a_tone_and_unkeys() {
    let log = Log::default();
    let mut s = scheduler(&log, |_| None);
    s.tone(true, 1500.0, at(&log, 1.0));
    assert_eq!(s.halt(), vec![TxEvent::ToneStopped { reason: "halted" }]);
    assert_eq!(log.times("ptt off").len(), 1);

    s.tone(true, 1500.0, at(&log, 2.0));
    drop(s);
    let ev = log.events.lock().unwrap().clone();
    assert_eq!(ev.last().map(|e| e.0), Some("ptt off"));
}
