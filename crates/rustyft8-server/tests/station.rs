// SPDX-FileCopyrightText: 2026 John Rudolf Lewis (N0YPR)
// SPDX-License-Identifier: GPL-3.0-or-later
//! The station: Enable TX, raw transmissions, the QSO engine, halt - driven directly with
//! simulated time, and over the websocket.

use rustyft8_server::audio::{AudioError, AudioSink};
use rustyft8_server::qso::{QsoConfig, Rx};
use rustyft8_server::station::{RawTx, SlotChoice, Station, StationEvent};
use rustyft8_server::tx::{Ptt, PttError, TxConfig, TxScheduler};
use std::sync::{Arc, Mutex};

const EVEN: f64 = 1_766_448_030.0; // a :30 slot (even)

#[derive(Clone, Default)]
struct Rec {
    now: Arc<Mutex<f64>>,
    events: Arc<Mutex<Vec<StationEvent>>>,
    played: Arc<Mutex<Vec<(f64, usize)>>>,
    ptt: Arc<Mutex<Vec<bool>>>,
}

struct Sink(Rec);
impl AudioSink for Sink {
    fn play(&mut self, s: Vec<f32>, t: f64) -> Result<(), AudioError> {
        self.0.played.lock().unwrap().push((t, s.len()));
        Ok(())
    }
    fn stop(&mut self) {}
    fn is_playing(&self) -> bool {
        false
    }
    fn describe(&self) -> String {
        "test".into()
    }
}

struct Key(Rec);
impl Ptt for Key {
    fn set(&mut self, on: bool) -> Result<(), PttError> {
        self.0.ptt.lock().unwrap().push(on);
        Ok(())
    }
    fn describe(&self) -> String {
        "test".into()
    }
}

fn station(rec: &Rec) -> Station {
    let (ev, now) = (rec.events.clone(), rec.now.clone());
    let cfg = QsoConfig { my_call: "N0YPR".into(), my_grid: "DN70".into(), tx_freq: 1500.0, ..QsoConfig::default() };
    Station::new(cfg, move |e| ev.lock().unwrap().push(e), move || *now.lock().unwrap()).unwrap()
}

fn scheduler(rec: &Rec, st: &Station) -> TxScheduler {
    TxScheduler::new(TxConfig::default(), st.source(), Box::new(Sink(rec.clone())), Box::new(Key(rec.clone())))
}

/// Tick every 10 ms over [from, to) seconds after EVEN.
fn run(s: &mut TxScheduler, rec: &Rec, from: f64, to: f64) {
    let mut t = from;
    while t < to {
        *rec.now.lock().unwrap() = EVEN + t;
        s.tick(EVEN + t);
        t += 0.01;
    }
}

/// The messages the scheduler was asked to send, by slot (seconds after EVEN).
fn sent_slots(rec: &Rec) -> Vec<f64> {
    rec.played.lock().unwrap().iter().map(|(t, _)| ((t - EVEN) / 15.0).floor() * 15.0).collect()
}

/// How Enable TX went, from the state reports (repeats collapsed).
fn enables(rec: &Rec) -> Vec<bool> {
    let mut v: Vec<bool> =
        rec.events.lock().unwrap().iter().filter_map(|e| match e { StationEvent::State(s) => Some(s.tx_enable), _ => None }).collect();
    v.dedup();
    v
}

fn raw(msg: &str, slots: SlotChoice, repeat: bool) -> RawTx {
    RawTx { message: msg.into(), freq: None, slots, repeat }
}

#[test]
fn an_invalid_identity_is_refused_and_no_callsign_means_no_transmitting() {
    for bad in ["HELLO", "12345"] {
        let cfg = QsoConfig { my_call: bad.into(), ..QsoConfig::default() };
        assert!(Station::new(cfg, |_| {}, || 0.0).is_err(), "{bad:?}");
    }
    let cfg = QsoConfig { my_grid: "DN7".into(), ..QsoConfig::default() };
    assert!(Station::new(cfg, |_| {}, || 0.0).is_err(), "a 3-character grid");

    // No callsign yet: allowed, but every way of transmitting is refused.
    let st = Station::new(QsoConfig { my_call: String::new(), ..QsoConfig::default() }, |_| {}, || EVEN).unwrap();
    assert_eq!(st.my_call(), "");
    for e in [
        st.enable_tx(true).unwrap_err(),
        st.transmit(raw("CQ N0YPR DN70", SlotChoice::Next, false)).unwrap_err(),
        st.call_cq(SlotChoice::Next).unwrap_err(),
        st.answer(&Rx { text: "CQ K1ABC FN42".into(), snr: 0, dt: 0.0, freq: 1000.0, slot_start: EVEN }).unwrap_err(),
        st.atu_tune().unwrap_err(),
    ] {
        assert!(e.contains("callsign"), "{e}");
    }
    assert!(!st.state().can_transmit);
}

#[test]
fn the_identity_can_be_set_and_is_saved_but_not_mid_qso() {
    let rec = Rec::default();
    let st = station(&rec);
    let kept = std::sync::Arc::new(std::sync::Mutex::new(Vec::<(String, String)>::new()));
    let k = kept.clone();
    st.on_identity(move |c, g| {
        k.lock().unwrap().push((c.into(), g.into()));
        Ok(())
    });

    st.set_identity("k1abc", "fn42ab").unwrap();
    let q = st.qso_state();
    assert_eq!((q.my_call.as_str(), q.my_grid.as_str()), ("K1ABC", "FN42AB"), "upper-cased, in the state");
    assert_eq!(q.messages[5], "CQ K1ABC FN42", "the messages use the new identity");
    assert_eq!(kept.lock().unwrap().as_slice(), [("K1ABC".to_string(), "FN42AB".to_string())], "kept, normalised");
    let (mut decoder, mut params) = (rustyft8::Decoder::new(), rustyft8::Params::default());
    st.apply_to_decoder(&mut decoder, &mut params); // a-priori decoding uses the new call

    assert!(st.set_identity("K1ABC", "FN4").unwrap_err().contains("grid"));
    assert!(st.set_identity("HELLO", "").unwrap_err().contains("callsign"));

    // Mid-QSO it is refused.
    st.answer(&Rx { text: "CQ W9XYZ EN52".into(), snr: 0, dt: 0.0, freq: 1000.0, slot_start: EVEN }).unwrap();
    let e = st.set_identity("N0YPR", "DN70").unwrap_err();
    assert!(e.contains("Enable TX") || e.contains("QSO"), "{e}");
    st.halt();
    assert!(st.set_identity("N0YPR", "DN70").unwrap_err().contains("W9XYZ"), "still has a partner");
    st.abort();
    st.set_identity("N0YPR", "DN70").unwrap();
    assert_eq!(kept.lock().unwrap().len(), 2, "refused changes are not kept");
    // A failure to keep it is reported, though the new identity is in use.
    st.on_identity(|_, _| Err("disk full".into()));
    assert!(st.set_identity("W1AW", "").unwrap_err().contains("disk full"));
    assert_eq!(st.my_call(), "W1AW");
}

#[test]
fn nothing_goes_out_until_enabled_and_a_one_shot_goes_once() {
    let rec = Rec::default();
    let st = station(&rec);
    let mut s = scheduler(&rec, &st);
    st.transmit(raw("CQ N0YPR DN70", SlotChoice::Next, false)).unwrap();
    assert!(!st.tx_enabled());
    run(&mut s, &rec, -1.0, 14.0);
    assert!(rec.played.lock().unwrap().is_empty(), "not enabled: nothing sent");

    st.enable_tx(true).unwrap();
    run(&mut s, &rec, 14.0, 60.0);
    assert_eq!(sent_slots(&rec), vec![15.0], "once, in the next slot");
    assert!(!st.tx_enabled(), "a one-shot turns Enable TX off when sent");
    assert_eq!(enables(&rec), vec![false, true, false]);
    assert_eq!(*rec.ptt.lock().unwrap(), vec![true, false]);
}

#[test]
fn a_repeating_message_uses_one_parity() {
    let rec = Rec::default();
    let st = station(&rec);
    let mut s = scheduler(&rec, &st);
    st.transmit(raw("CQ N0YPR DN70", SlotChoice::Odd, true)).unwrap();
    st.enable_tx(true).unwrap();
    run(&mut s, &rec, -1.0, 75.0);
    assert_eq!(sent_slots(&rec), vec![15.0, 45.0], "odd slots only, until stopped");
    assert!(st.tx_enabled());
    st.enable_tx(false).unwrap();
    run(&mut s, &rec, 75.0, 120.0);
    assert_eq!(sent_slots(&rec).len(), 2, "Enable TX off stops it");
}

#[test]
fn raw_and_engine_never_drive_the_radio_together() {
    let rec = Rec::default();
    let st = station(&rec);
    st.call_cq(SlotChoice::Even).unwrap();
    assert!(st.tx_enabled() && st.qso_state().calling_cq);

    st.transmit(raw("TNX 73 GL", SlotChoice::Even, false)).unwrap();
    assert_eq!(st.qso_state().raw.as_deref(), Some("TNX 73 GL"));
    let mut s = scheduler(&rec, &st);
    run(&mut s, &rec, -1.0, 14.0);
    let played = rec.played.lock().unwrap().len();
    assert_eq!(played, 1, "the raw message, not the CQ");
    // Answering a decode hands the radio back to the engine and drops the raw message.
    let cq = Rx { text: "CQ K1ABC FN42".into(), snr: -5, dt: 0.1, freq: 1234.0, slot_start: EVEN + 15.0 };
    st.answer(&cq).unwrap();
    assert_eq!(st.qso_state().raw, None);
    assert_eq!(st.qso_state().partner, "K1ABC");
}

#[test]
fn answering_a_cq_queues_tx1_in_the_other_slots() {
    let rec = Rec::default();
    let st = station(&rec);
    let mut s = scheduler(&rec, &st);
    // K1ABC called CQ in the even slot at EVEN; we answer in the odd one that follows.
    let cq = Rx { text: "CQ K1ABC FN42".into(), snr: -5, dt: 0.1, freq: 1234.0, slot_start: EVEN };
    *rec.now.lock().unwrap() = EVEN + 14.5;
    st.answer(&cq).unwrap();
    let q = st.qso_state();
    assert_eq!((q.partner.as_str(), q.tx_number, q.parity), ("K1ABC", 1, "odd"));
    assert_eq!(q.messages[0], "K1ABC N0YPR DN70");
    assert!(st.tx_enabled(), "answering turns Enable TX on");
    run(&mut s, &rec, 14.5, 29.0);
    assert_eq!(sent_slots(&rec), vec![15.0]);
    // The engine moved RX and TX onto the partner, as WSJT-X does (TX unless held), and the
    // state and the decoder follow.
    let last = rec.events.lock().unwrap().iter().filter_map(|e| match e { StationEvent::State(s) => Some((s.rx, s.tx)), _ => None }).next_back();
    assert_eq!(last, Some((1234, 1234)));
    let (mut decoder, mut params) = (rustyft8::Decoder::new(), rustyft8::Params::default());
    st.apply_to_decoder(&mut decoder, &mut params);
    assert_eq!((params.rx_freq, params.tx_freq), (1234.0, 1234.0));
}

#[test]
fn hold_tx_keeps_tx_where_it_is_when_answering() {
    let rec = Rec::default();
    let st = station(&rec);
    assert!(!st.state().hold_tx);
    st.set_hold_tx(true);
    assert!(st.state().hold_tx, "reported in the state");
    let cq = Rx { text: "CQ K1ABC FN42".into(), snr: -5, dt: 0.1, freq: 1234.0, slot_start: EVEN };
    st.answer(&cq).unwrap();
    let s = st.state();
    assert_eq!((s.rx, s.tx), (1234, 1500), "RX moves onto the station, TX stays");
    st.set_hold_tx(false);
    st.abort();
    st.answer(&cq).unwrap();
    assert_eq!(st.state().tx, 1234, "without hold, TX follows");
}

/// A radio under rig control: the test turns the "knob" by writing to it. `refuse` makes it
/// reject commands; `atu` is whether it has a tuner, whose cycle keys it for 300 ms.
struct MockRig {
    knob: Arc<Mutex<f64>>,
    refuse: bool,
    atu: bool,
    keyed: Arc<Mutex<bool>>,
}
impl MockRig {
    fn new(knob: Arc<Mutex<f64>>, refuse: bool, atu: bool) -> Self {
        MockRig { knob, refuse, atu, keyed: Arc::default() }
    }
}
impl rustyft8_server::rig::RigControl for MockRig {
    fn dial(&mut self) -> Result<f64, rustyft8_server::rig::RigError> {
        Ok(*self.knob.lock().unwrap())
    }
    fn set_dial(&mut self, hz: f64) -> Result<(), rustyft8_server::rig::RigError> {
        if self.refuse {
            return Err(rustyft8_server::rig::RigError::Rig { code: -9, command: format!("F {hz}") });
        }
        *self.knob.lock().unwrap() = hz;
        Ok(())
    }
    fn start_atu_tune(&mut self) -> Result<(), rustyft8_server::rig::RigError> {
        if !self.atu {
            return Err(rustyft8_server::rig::RigError::Rig { code: -11, command: "G TUNE".into() });
        }
        let keyed = self.keyed.clone();
        std::thread::spawn(move || {
            std::thread::sleep(std::time::Duration::from_millis(100));
            *keyed.lock().unwrap() = true;
            std::thread::sleep(std::time::Duration::from_millis(300));
            *keyed.lock().unwrap() = false;
        });
        Ok(())
    }
    fn transmitting(&mut self) -> Result<bool, rustyft8_server::rig::RigError> {
        Ok(*self.keyed.lock().unwrap())
    }
}

#[test]
fn the_dial_is_reported_followed_and_tuned() {
    use std::time::{Duration, Instant};
    let rec = Rec::default();
    let st = station(&rec);
    assert_eq!((st.state().dial, st.state().rig_control), (None, false));
    assert!(st.set_dial(7_074_000.0).unwrap_err().contains("no rig control"));

    let knob = Arc::new(Mutex::new(14_074_000.0));
    st.attach_rig(Box::new(MockRig::new(knob.clone(), false, false)), Duration::from_millis(20));
    assert_eq!((st.state().dial, st.state().rig_control), (Some(14_074_000), true), "read at once");

    st.set_dial(7_074_000.0).unwrap();
    assert_eq!(*knob.lock().unwrap(), 7_074_000.0, "the radio was tuned");
    assert_eq!(st.state().dial, Some(7_074_000), "and the state reads it back");

    // Someone turns the knob: the poll picks it up and reports it.
    *knob.lock().unwrap() = 10_136_000.0;
    let t0 = Instant::now();
    while st.state().dial != Some(10_136_000) {
        assert!(t0.elapsed() < Duration::from_secs(2), "knob change not picked up");
        std::thread::sleep(Duration::from_millis(10));
    }
    let reported = rec.events.lock().unwrap().iter().any(|e| matches!(e, StationEvent::State(s) if s.dial == Some(10_136_000)));
    assert!(reported, "reported to the UI");
    assert!(st.set_dial(-5.0).is_err());
}

#[test]
fn a_dial_the_radio_refuses_is_an_error_and_a_fixed_dial_is_read_only() {
    let rec = Rec::default();
    let st = station(&rec);
    st.attach_rig(Box::new(MockRig::new(Arc::new(Mutex::new(14_074_000.0)), true, false)), std::time::Duration::from_secs(60));
    let err = st.set_dial(7_074_000.0).unwrap_err();
    assert!(err.contains("command rejected by the radio"), "{err}");
    assert_eq!(st.state().dial, Some(14_074_000), "unchanged");

    let st2 = station(&rec);
    st2.set_fixed_dial(7_074_000.0);
    assert_eq!((st2.state().dial, st2.state().rig_control), (Some(7_074_000), false));
}

#[test]
fn the_radios_tuner_runs_its_cycle_and_holds_off_transmissions() {
    use std::time::{Duration, Instant};
    let rec = Rec::default();
    let st = station(&rec);
    assert!(st.atu_tune().unwrap_err().contains("--rigctld"), "needs rig control");

    st.attach_rig(Box::new(MockRig::new(Arc::new(Mutex::new(14_074_000.0)), false, true)), Duration::from_secs(60));
    // Something queued to send: it must wait for the tuner.
    st.transmit(raw("CQ N0YPR DN70", SlotChoice::Next, true)).unwrap();
    st.enable_tx(true).unwrap();
    st.atu_tune().unwrap();
    assert!(st.state().atu_tuning);
    assert!(st.atu_tune().unwrap_err().contains("already running"));
    assert!(st.tone(true).is_err(), "no tone during the tuner cycle");
    let mut source = st.source();
    assert_eq!(source.tx_for_slot(EVEN), None, "no transmission during the tuner cycle");

    // The radio keys for its cycle and stops; the station notices and lets go.
    let t0 = Instant::now();
    while st.state().atu_tuning {
        assert!(t0.elapsed() < Duration::from_secs(3), "tuner cycle never ended");
        std::thread::sleep(Duration::from_millis(20));
    }
    assert!(t0.elapsed() >= Duration::from_millis(350), "held until the radio stopped transmitting");
    assert!(source.tx_for_slot(EVEN + 15.0).is_some(), "transmissions resume");
}

#[test]
fn a_radio_without_a_tuner_says_so() {
    let rec = Rec::default();
    let st = station(&rec);
    st.attach_rig(Box::new(MockRig::new(Arc::new(Mutex::new(7_074_000.0)), false, false)), std::time::Duration::from_secs(60));
    let err = st.atu_tune().unwrap_err();
    assert!(err.contains("not available on this radio"), "{err}");
    assert!(!st.state().atu_tuning, "cleared again");
}

#[test]
fn a_message_that_would_not_go_out_as_written_is_refused() {
    let rec = Rec::default();
    let st = station(&rec);
    let err = st.transmit(raw("THIS IS FAR TOO LONG FOR FT8", SlotChoice::Next, false)).unwrap_err();
    assert!(err.contains("cannot be sent as written"), "{err}");
    assert_eq!(st.qso_state().raw, None);
}

#[test]
fn halt_cuts_the_transmission_and_unkeys_at_once() {
    use rustyft8_server::tx::{system_time, TxRunner};
    use std::time::{Duration, Instant};
    let rec = Rec::default();
    // A clock with a slot boundary a quarter second away.
    let shift = (EVEN - 0.25) - system_time();
    let ev = rec.events.clone();
    let cfg = QsoConfig { my_call: "N0YPR".into(), my_grid: "DN70".into(), ..QsoConfig::default() };
    let st = Station::new(cfg, move |e| ev.lock().unwrap().push(e), move || system_time() + shift).unwrap();
    let sched = TxScheduler::new(TxConfig::default(), st.source(), Box::new(Sink(rec.clone())), Box::new(Key(rec.clone())));
    st.attach_runner(TxRunner::spawn(sched, move || system_time() + shift));
    st.transmit(raw("CQ N0YPR DN70", SlotChoice::Next, true)).unwrap();
    st.enable_tx(true).unwrap();

    // Wait for the state to say transmitting is `want`.
    let wait = |want: bool| {
        let t0 = Instant::now();
        while st.state().transmitting != want {
            assert!(t0.elapsed() < Duration::from_secs(3), "transmitting never became {want}");
            std::thread::sleep(Duration::from_millis(10));
        }
    };
    wait(true);
    assert_eq!(st.state().tx_msg.as_deref(), Some("CQ N0YPR DN70"), "the state says what is going out");
    st.halt();
    wait(false);
    assert!(!st.tx_enabled());
    assert_eq!(st.state().tx_msg, None);
    assert_eq!(rec.ptt.lock().unwrap().last(), Some(&false), "unkeyed");
    assert_eq!(st.qso_state().raw, None, "the repeating message is dropped");
    // The state reported `transmitting` going on with keying and off with the halt.
    let mut tx: Vec<bool> =
        rec.events.lock().unwrap().iter().filter_map(|e| match e { StationEvent::State(s) => Some(s.transmitting), _ => None }).collect();
    tx.dedup();
    assert_eq!(tx, vec![false, true, false]);

    // A tone: on, reported in the state (and as transmitting), then off - and only there.
    let tx_events = |rec: &Rec| rec.events.lock().unwrap().iter().filter(|e| !matches!(e, StationEvent::State(_))).count();
    let before = tx_events(&rec);
    let tone = |want: bool| {
        let t0 = Instant::now();
        while st.state().tone != want {
            assert!(t0.elapsed() < Duration::from_secs(3), "tone never became {want}");
            std::thread::sleep(Duration::from_millis(10));
        }
    };
    st.tone(true).unwrap();
    tone(true);
    assert!(st.transmitting());
    assert_eq!(st.state().tx_msg, None, "a tone is not a message");
    assert_eq!(rec.ptt.lock().unwrap().last(), Some(&true));
    st.tone(false).unwrap();
    tone(false);
    assert_eq!(tx_events(&rec), before, "a tone is reported only in the state");
    assert!(!st.transmitting());
    assert_eq!(rec.ptt.lock().unwrap().last(), Some(&false));
}

#[cfg(feature = "web")]
#[test]
fn the_websocket_drives_the_station() {
    use rustyft8_server::web::WebServer;
    use std::time::Duration;
    use tungstenite::Message;
    let web = WebServer::start("127.0.0.1:0").unwrap();
    let w = web.clone();
    let cfg = QsoConfig { my_call: "N0YPR".into(), my_grid: "DN70".into(), ..QsoConfig::default() };
    let st = Station::new(cfg, move |e| w.station_event(&e), || EVEN + 5.0).unwrap();
    web.attach_station(st.clone());

    let (mut ws, _) = tungstenite::connect(format!("ws://{}/ws", web.local_addr())).unwrap();
    if let tungstenite::stream::MaybeTlsStream::Plain(s) = ws.get_mut() {
        s.set_read_timeout(Some(Duration::from_secs(3))).unwrap();
    }
    let mut read = || match ws.read().unwrap() {
        Message::Text(t) => serde_json::from_str::<serde_json::Value>(t.as_str()).unwrap(),
        m => panic!("{m:?}"),
    };
    // Connect: hello, then the whole state. A callsign but no transmitter: cannot transmit yet.
    assert_eq!(read()["type"], "hello");
    let s = read();
    assert_eq!((s["type"].as_str(), s["can_transmit"].as_bool()), (Some("state"), Some(false)));
    assert_eq!(s["qso"]["my_call"], "N0YPR");
    // Every field of the station's state reaches the client (none left out by hand), the
    // drive ones included.
    let mut want: Vec<String> = serde_json::to_value(st.state()).unwrap().as_object().unwrap().keys().cloned().collect();
    want.push("type".into());
    want.sort();
    let mut got: Vec<String> = s.as_object().unwrap().keys().cloned().collect();
    got.sort();
    assert_eq!(got, want);
    assert_eq!((s["tx_level"].as_f64(), s["can_auto_drive"].as_bool()), (Some(0.5), Some(false)));
    assert_eq!((s["meters"].as_array().map(Vec::len), s["auto_drive"]["running"].as_bool()), (Some(0), Some(false)));
    drop(read);

    let send = |ws: &mut tungstenite::WebSocket<_>, j: &str| ws.send(Message::text(j)).unwrap();
    let next = |ws: &mut tungstenite::WebSocket<tungstenite::stream::MaybeTlsStream<std::net::TcpStream>>| match ws.read().unwrap() {
        Message::Text(t) => serde_json::from_str::<serde_json::Value>(t.as_str()).unwrap(),
        m => panic!("{m:?}"),
    };

    // get_state answers this client alone, with everything in one message.
    send(&mut ws, r#"{"type":"get_state"}"#);
    let s = next(&mut ws);
    assert_eq!((s["type"].as_str(), s["tx"].as_u64(), s["tx_enable"].as_bool()), (Some("state"), Some(1500), Some(false)));
    assert_eq!((s["transmitting"].as_bool(), s["can_transmit"].as_bool()), (Some(false), Some(false)), "no transmitter attached");
    assert_eq!(s["qso"]["my_call"], "N0YPR");

    send(&mut ws, r#"{"type":"transmit","msg":"THIS IS FAR TOO LONG FOR FT8"}"#);
    let r = next(&mut ws);
    assert_eq!((r["type"].as_str(), r["request"].as_str()), (Some("error"), Some("transmit")));

    send(&mut ws, r#"{"type":"transmit","msg":"CQ N0YPR DN70","slot":"odd","repeat":true}"#);
    let r = next(&mut ws);
    assert_eq!((r["type"].as_str(), r["qso"]["raw"].as_str()), (Some("state"), Some("CQ N0YPR DN70")));

    send(&mut ws, r#"{"type":"enable_tx","on":true}"#);
    let r = next(&mut ws);
    assert_eq!((r["type"].as_str(), r["tx_enable"].as_bool()), (Some("state"), Some(true)));
    assert!(st.tx_enabled());

    send(&mut ws, r#"{"type":"halt"}"#);
    let r = next(&mut ws);
    assert_eq!(r["type"], "state", "one state message for the whole change");
    assert_eq!((r["tx_enable"].as_bool(), r["qso"]["raw"].is_null()), (Some(false), true), "Enable TX off, raw message dropped");
    assert!(!st.tx_enabled() && st.qso_state().raw.is_none());

    send(&mut ws, r#"{"type":"answer","slot":1766448030,"snr":-5,"dt":0.1,"freq":1234,"msg":"CQ K1ABC FN42"}"#);
    let r = next(&mut ws);
    assert_eq!((r["type"].as_str(), r["tx_enable"].as_bool(), r["tx"].as_u64()), (Some("state"), Some(true), Some(1234)));
    let q = &r["qso"];
    assert_eq!((q["partner"].as_str(), q["tx_number"].as_u64()), (Some("K1ABC"), Some(1)));
    assert_eq!(q["messages"][0], "K1ABC N0YPR DN70");

    send(&mut ws, r#"{"type":"set_tx_msg","n":9}"#);
    assert_eq!(next(&mut ws)["type"], "error");

    send(&mut ws, r#"{"type":"set_hold_tx","on":true}"#);
    let r = next(&mut ws);
    assert_eq!((r["type"].as_str(), r["hold_tx"].as_bool()), (Some("state"), Some(true)));

    // The drive level set from the UI comes back in the state.
    send(&mut ws, r#"{"type":"set_tx_level","level":0.25}"#);
    let r = next(&mut ws);
    assert_eq!((r["type"].as_str(), r["tx_level"].as_f64()), (Some("state"), Some(0.25)));

    // No transmitter or rig control attached to this station: tone and atu_tune are refused.
    send(&mut ws, r#"{"type":"tone","on":true}"#);
    let r = next(&mut ws);
    assert_eq!((r["type"].as_str(), r["request"].as_str()), (Some("error"), Some("tone")));
    send(&mut ws, r#"{"type":"atu_tune"}"#);
    let r = next(&mut ws);
    assert_eq!((r["type"].as_str(), r["request"].as_str()), (Some("error"), Some("atu_tune")));
    let r = { send(&mut ws, r#"{"type":"get_state"}"#); next(&mut ws) };
    // No rig control on this station: dial unknown, and set_dial is refused.
    assert!(r["dial"].is_null() && r["rig_control"] == false);
    assert!(r["tone"] == false && r["atu_tuning"] == false);
    send(&mut ws, r#"{"type":"set_dial","hz":14074000}"#);
    let r = next(&mut ws);
    assert_eq!((r["type"].as_str(), r["request"].as_str()), (Some("error"), Some("set_dial")));
    assert!(r["message"].as_str().unwrap().contains("no rig control"));
}

#[test]
fn a_failed_transmission_is_reported_with_its_reason() {
    use rustyft8_server::tx::{system_time, TxRunner};
    use std::time::{Duration, Instant};
    struct Refuses;
    impl Ptt for Refuses {
        fn set(&mut self, on: bool) -> Result<(), PttError> {
            if on { Err(PttError("radio not answering".into())) } else { Ok(()) }
        }
        fn describe(&self) -> String {
            "refuses".into()
        }
    }
    let rec = Rec::default();
    let shift = (EVEN - 0.25) - system_time();
    let ev = rec.events.clone();
    let cfg = QsoConfig { my_call: "N0YPR".into(), my_grid: "DN70".into(), ..QsoConfig::default() };
    let st = Station::new(cfg, move |e| ev.lock().unwrap().push(e), move || system_time() + shift).unwrap();
    let sched = TxScheduler::new(TxConfig::default(), st.source(), Box::new(Sink(rec.clone())), Box::new(Refuses));
    st.attach_runner(TxRunner::spawn(sched, move || system_time() + shift));
    st.transmit(raw("CQ N0YPR DN70", SlotChoice::Next, false)).unwrap();
    st.enable_tx(true).unwrap();

    let t0 = Instant::now();
    let reason = loop {
        let found = rec.events.lock().unwrap().iter().find_map(|e| match e {
            StationEvent::TxFailed(r) => Some(r.clone()),
            _ => None,
        });
        if let Some(r) = found {
            break r;
        }
        assert!(t0.elapsed() < Duration::from_secs(3), "no failure reported");
        std::thread::sleep(Duration::from_millis(10));
    };
    assert!(reason.contains("radio not answering"), "{reason}");
    assert!(!st.state().transmitting && st.state().tx_msg.is_none(), "nothing on the air");
    assert!(rec.played.lock().unwrap().is_empty());
}
