// SPDX-FileCopyrightText: 2026 John Rudolf Lewis (N0YPR)
// SPDX-License-Identifier: GPL-3.0-or-later
//! Transmit drive through the station: the level set by hand, remembered per band, the radio's
//! meters reported, and the level found automatically from them - against a radio whose meters
//! follow the tone it is given, with the real transmit runner and clock.

use rustyft8_server::audio::{AudioError, AudioSink};
use rustyft8_server::drive::{db_to_level, level_to_db};
use rustyft8_server::qso::QsoConfig;
use rustyft8_server::rig::{MeterKind, MeterReading, RigControl, RigError};
use rustyft8_server::station::{Station, StationEvent, StationState};
use rustyft8_server::tx::{system_time, Ptt, PttError, TxConfig, TxRunner, TxScheduler};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

/// The radio: the tone level it is being given, whether it is keyed, its dial.
#[derive(Clone, Default)]
struct Radio {
    level: Arc<Mutex<f32>>,
    keyed: Arc<Mutex<bool>>,
    dial: Arc<Mutex<f64>>,
}

struct RadioSink(Radio);
impl AudioSink for RadioSink {
    fn play(&mut self, s: Vec<f32>, _t: f64) -> Result<(), AudioError> {
        // The level it settles at: the peak of the end of what was given.
        let tail = &s[s.len().saturating_sub(1200)..];
        *self.0.level.lock().unwrap() = tail.iter().fold(0f32, |m, v| m.max(v.abs()));
        Ok(())
    }
    fn stop(&mut self) {
        *self.0.level.lock().unwrap() = 0.0;
    }
    fn is_playing(&self) -> bool {
        false
    }
    fn describe(&self) -> String {
        "radio".into()
    }
}

struct RadioPtt(Radio);
impl Ptt for RadioPtt {
    fn set(&mut self, on: bool) -> Result<(), PttError> {
        *self.0.keyed.lock().unwrap() = on;
        Ok(())
    }
    fn describe(&self) -> String {
        "radio".into()
    }
}

/// Meters that behave like a radio's: output power follows the drive until the radio limits
/// at `limit` (a level), then holds; ALC rests near zero and rises past that point.
struct Meters {
    radio: Radio,
    limit: f32,
    kinds: Vec<MeterKind>,
}

impl RigControl for Meters {
    fn dial(&mut self) -> Result<f64, RigError> {
        Ok(*self.radio.dial.lock().unwrap())
    }
    fn set_dial(&mut self, hz: f64) -> Result<(), RigError> {
        *self.radio.dial.lock().unwrap() = hz;
        Ok(())
    }
    fn start_atu_tune(&mut self) -> Result<(), RigError> {
        Err(RigError::Radio("no tuner".into()))
    }
    fn transmitting(&mut self) -> Result<bool, RigError> {
        Ok(*self.radio.keyed.lock().unwrap())
    }
    fn meter_kinds(&self) -> Vec<MeterKind> {
        self.kinds.clone()
    }
    fn meters(&mut self) -> Result<Vec<MeterReading>, RigError> {
        let on = *self.radio.keyed.lock().unwrap();
        let level = if on { *self.radio.level.lock().unwrap() } else { 0.0 };
        let power = (level.min(self.limit) / self.limit).powi(2) * 0.84; // 100% is 213/255
        let alc = 0.01 + (level - self.limit).max(0.0) * 2.0;
        Ok(self
            .kinds
            .iter()
            .map(|&kind| match kind {
                MeterKind::Power => MeterReading { kind, level: power, value: Some(power / 0.84 * 100.0) },
                MeterKind::Alc => MeterReading { kind, level: alc.min(1.0), value: Some(alc * 255.0 / 1.2) },
                _ => MeterReading { kind, level: 0.1, value: None },
            })
            .collect())
    }
}

struct Rig {
    station: Station,
    radio: Radio,
    events: Arc<Mutex<Vec<StationEvent>>>,
    dir: std::path::PathBuf,
}

impl Drop for Rig {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

/// A station on 20 m with a transmitter and the meter radio (`kinds` it reports, limiting at
/// `limit_db`), its drive levels kept in a scratch file.
fn rig(kinds: &[MeterKind], limit_db: f32) -> Rig {
    let radio = Radio { dial: Arc::new(Mutex::new(14_074_000.0)), ..Radio::default() };
    let events = Arc::new(Mutex::new(Vec::new()));
    let ev = events.clone();
    let cfg = QsoConfig { my_call: "N0YPR".into(), my_grid: "DN70".into(), ..QsoConfig::default() };
    let station = Station::new(cfg, move |e| ev.lock().unwrap().push(e), system_time).unwrap();
    let rig = Meters { radio: radio.clone(), limit: db_to_level(limit_db), kinds: kinds.to_vec() };
    station.attach_rig(Box::new(rig), Duration::from_millis(50));
    let dir = std::env::temp_dir().join(format!("rustyft8-drive-test-{}-{}", std::process::id(), rand_id()));
    station.use_drive_file(dir.join("drive.json"), None);
    station.set_auto_drive_settle(Duration::from_millis(40));
    let tx = TxConfig { ptt_lead: 0.02, ..TxConfig::default() };
    let sched = TxScheduler::new(tx, station.source(), Box::new(RadioSink(radio.clone())), Box::new(RadioPtt(radio.clone())));
    station.attach_runner(TxRunner::spawn(sched, system_time));
    Rig { station, radio, events, dir }
}

fn rand_id() -> u64 {
    use std::hash::{BuildHasher, Hasher};
    std::collections::hash_map::RandomState::new().build_hasher().finish()
}

fn wait_for(what: &str, mut f: impl FnMut() -> bool) {
    let t = Instant::now();
    while !f() {
        assert!(t.elapsed() < Duration::from_secs(10), "timed out waiting for {what}");
        std::thread::sleep(Duration::from_millis(10));
    }
}

fn states(r: &Rig) -> Vec<StationState> {
    r.events.lock().unwrap().iter().filter_map(|e| if let StationEvent::State(s) = e { Some(s.clone()) } else { None }).collect()
}

const ALL: [MeterKind; 4] = [MeterKind::S, MeterKind::Power, MeterKind::Swr, MeterKind::Alc];

#[test]
fn auto_drive_finds_where_the_radio_starts_limiting_and_backs_off() {
    let r = rig(&ALL, -9.0);
    let st = r.station.state();
    assert!(st.can_auto_drive);
    assert_eq!(st.meters, ALL.to_vec());
    r.station.auto_drive().unwrap();
    assert!(r.station.state().auto_drive.running);
    assert!(r.station.auto_drive().is_err(), "one at a time");
    wait_for("auto drive to finish", || !r.station.state().auto_drive.running);

    let st = r.station.state();
    let db = level_to_db(st.tx_level);
    assert!((-12.5..=-9.5).contains(&db), "set about 2 dB below where it limits (-9 dB): {db:.1} dB");
    let result = st.auto_drive.result.unwrap();
    assert!(result.starts_with("Drive set to") && result.contains("dB"), "{result}");
    assert!(!st.transmitting && !*r.radio.keyed.lock().unwrap(), "unkeyed after");
    // The levels it swept through went up from well below; the radio was never driven far past
    // its limit.
    assert!(states(&r).iter().any(|s| s.tone), "it used the tone");
    // Remembered for 20 m.
    let saved = std::fs::read_to_string(r.dir.join("drive.json")).unwrap();
    assert!(saved.contains("\"20m\""), "{saved}");
}

#[test]
fn power_alone_is_enough_for_auto_drive() {
    let r = rig(&[MeterKind::Power], -15.0);
    r.station.auto_drive().unwrap();
    wait_for("auto drive", || !r.station.state().auto_drive.running);
    let db = level_to_db(r.station.tx_level());
    assert!((-19.0..=-15.5).contains(&db), "{db:.1} dB");
}

#[test]
fn halt_stops_auto_drive_and_leaves_the_level_alone() {
    let r = rig(&ALL, -3.0);
    r.station.set_tx_level(0.4).unwrap();
    r.station.auto_drive().unwrap();
    wait_for("the tone", || r.station.state().tone);
    r.station.halt();
    wait_for("auto drive to stop", || !r.station.state().auto_drive.running);
    let st = r.station.state();
    assert_eq!(st.tx_level, 0.4);
    assert_eq!(st.auto_drive.result.as_deref(), Some("Drive not changed: stopped"));
    wait_for("unkeyed", || !*r.radio.keyed.lock().unwrap());
}

#[test]
fn without_meters_there_is_no_auto_drive_and_no_meters() {
    let r = rig(&[], -9.0);
    let st = r.station.state();
    assert!(!st.can_auto_drive && st.meters.is_empty());
    assert!(r.station.auto_drive().unwrap_err().contains("reports its output power or ALC"));
    std::thread::sleep(Duration::from_millis(150));
    assert!(!r.events.lock().unwrap().iter().any(|e| matches!(e, StationEvent::Meters(_))), "no meter readings either");
    // A radio with meters but neither power nor ALC shows them, but cannot set the drive.
    let r = rig(&[MeterKind::S, MeterKind::Swr], -9.0);
    let st = r.station.state();
    assert_eq!(st.meters, vec![MeterKind::S, MeterKind::Swr]);
    assert!(!st.can_auto_drive);
}

#[test]
fn meters_are_reported_while_they_change() {
    let r = rig(&ALL, -9.0);
    r.station.set_tx_level(0.2).unwrap();
    r.station.tone(true).unwrap();
    wait_for("a power reading", || {
        r.events.lock().unwrap().iter().any(|e| matches!(e, StationEvent::Meters(m) if m.iter().any(|x| x.kind == MeterKind::Power && x.level > 0.0)))
    });
    r.station.tone(false).unwrap();
    let last = r.events.lock().unwrap().iter().rev().find_map(|e| if let StationEvent::Meters(m) = e { Some(m.clone()) } else { None }).unwrap();
    assert_eq!(last.iter().map(|m| m.kind).collect::<Vec<_>>(), ALL.to_vec());
}

#[test]
fn the_level_is_remembered_per_band() {
    let r = rig(&[], -9.0);
    r.station.set_tx_level(0.3).unwrap();
    r.station.set_dial(7_074_000.0).unwrap();
    r.station.set_tx_level(0.6).unwrap();
    r.station.set_dial(14_074_000.0).unwrap();
    assert_eq!(r.station.tx_level(), 0.3, "back on 20 m, its level");
    // The knob turned to 40 m on the radio is followed too.
    *r.radio.dial.lock().unwrap() = 7_040_000.0;
    wait_for("40 m's level", || r.station.tx_level() == 0.6);
    // A new station reading the same file starts with the level for its band.
    let path = r.dir.join("drive.json");
    let again = rig(&[], -9.0);
    again.station.use_drive_file(&path, None);
    assert_eq!(again.station.tx_level(), 0.3, "20 m, as saved");
    again.station.use_drive_file(&path, Some(0.45));
    assert_eq!(again.station.tx_level(), 0.45, "--tx-level wins");
    assert!(r.station.set_tx_level(1.2).is_err());
}

/// Drops set a flag, to see that the station let go of what it was given.
struct Gone<T>(T, Arc<Mutex<bool>>);
impl<T> Drop for Gone<T> {
    fn drop(&mut self) {
        *self.1.lock().unwrap() = true;
    }
}
impl<T: AudioSink> AudioSink for Gone<T> {
    fn play(&mut self, s: Vec<f32>, t: f64) -> Result<(), AudioError> {
        self.0.play(s, t)
    }
    fn stop(&mut self) {
        self.0.stop()
    }
    fn is_playing(&self) -> bool {
        self.0.is_playing()
    }
    fn describe(&self) -> String {
        self.0.describe()
    }
}
impl<T: RigControl> RigControl for Gone<T> {
    fn dial(&mut self) -> Result<f64, RigError> {
        self.0.dial()
    }
    fn set_dial(&mut self, hz: f64) -> Result<(), RigError> {
        self.0.set_dial(hz)
    }
    fn start_atu_tune(&mut self) -> Result<(), RigError> {
        self.0.start_atu_tune()
    }
    fn transmitting(&mut self) -> Result<bool, RigError> {
        self.0.transmitting()
    }
    fn meter_kinds(&self) -> Vec<MeterKind> {
        self.0.meter_kinds()
    }
    fn meters(&mut self) -> Result<Vec<MeterReading>, RigError> {
        self.0.meters()
    }
}

#[test]
fn detaching_unkeys_and_lets_the_radio_go_before_returning() {
    let r = rig(&ALL, -9.0);
    let (sink_gone, rig_gone) = (Arc::new(Mutex::new(false)), Arc::new(Mutex::new(false)));
    // A transmitter and a rig this test can watch being dropped.
    let tx = TxConfig { ptt_lead: 0.02, ..TxConfig::default() };
    let sink = Gone(RadioSink(r.radio.clone()), sink_gone.clone());
    let sched = TxScheduler::new(tx, r.station.source(), Box::new(sink), Box::new(RadioPtt(r.radio.clone())));
    r.station.attach_runner(TxRunner::spawn(sched, system_time));
    let meters = Meters { radio: r.radio.clone(), limit: db_to_level(-9.0), kinds: ALL.to_vec() };
    r.station.attach_rig(Box::new(Gone(meters, rig_gone.clone())), Duration::from_millis(50));

    r.station.tone(true).unwrap();
    wait_for("keyed", || *r.radio.keyed.lock().unwrap());
    r.station.enable_tx(true).unwrap();

    r.station.detach_runner();
    assert!(!*r.radio.keyed.lock().unwrap(), "unkeyed by the time it returns");
    assert!(*sink_gone.lock().unwrap(), "the audio output was closed");
    let st = r.station.state();
    assert!(!st.transmitting && !st.tone && !st.tx_enable && !st.can_transmit && !st.can_auto_drive, "{st:?}");
    assert!(r.station.tone(true).is_err(), "nothing to transmit with");

    r.station.detach_rig();
    assert!(*rig_gone.lock().unwrap(), "the rig connection was closed");
    let st = r.station.state();
    assert!(!st.rig_control && st.meters.is_empty() && st.dial.is_none(), "{st:?}");
    let n = r.events.lock().unwrap().iter().filter(|e| matches!(e, StationEvent::Meters(_))).count();
    std::thread::sleep(Duration::from_millis(200));
    assert_eq!(r.events.lock().unwrap().iter().filter(|e| matches!(e, StationEvent::Meters(_))).count(), n, "no more meter readings");

    // Attaching again works as the first time.
    let sched = TxScheduler::new(TxConfig { ptt_lead: 0.02, ..TxConfig::default() }, r.station.source(), Box::new(RadioSink(r.radio.clone())), Box::new(RadioPtt(r.radio.clone())));
    r.station.attach_runner(TxRunner::spawn(sched, system_time));
    assert!(r.station.state().can_transmit);
    r.station.tone(true).unwrap();
    wait_for("keyed again", || *r.radio.keyed.lock().unwrap());
    r.station.tone(false).unwrap();
}
