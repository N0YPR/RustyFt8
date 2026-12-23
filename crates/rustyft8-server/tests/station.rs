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
fn a_callsign_is_required() {
    for bad in ["", "   ", "HELLO"] {
        let cfg = QsoConfig { my_call: bad.into(), ..QsoConfig::default() };
        assert!(Station::new(cfg, |_| {}, || 0.0).is_err(), "{bad:?}");
    }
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

    st.enable_tx(true);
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
    st.enable_tx(true);
    run(&mut s, &rec, -1.0, 75.0);
    assert_eq!(sent_slots(&rec), vec![15.0, 45.0], "odd slots only, until stopped");
    assert!(st.tx_enabled());
    st.enable_tx(false);
    run(&mut s, &rec, 75.0, 120.0);
    assert_eq!(sent_slots(&rec).len(), 2, "Enable TX off stops it");
}

#[test]
fn raw_and_engine_never_drive_the_radio_together() {
    let rec = Rec::default();
    let st = station(&rec);
    st.call_cq(SlotChoice::Even);
    assert!(st.tx_enabled() && st.qso_state().calling_cq);

    st.transmit(raw("TNX 73 GL", SlotChoice::Even, false)).unwrap();
    assert_eq!(st.qso_state().raw.as_deref(), Some("TNX 73 GL"));
    let mut s = scheduler(&rec, &st);
    run(&mut s, &rec, -1.0, 14.0);
    let played = rec.played.lock().unwrap().len();
    assert_eq!(played, 1, "the raw message, not the CQ");
    // Answering a decode hands the radio back to the engine and drops the raw message.
    let cq = Rx { text: "CQ K1ABC FN42".into(), snr: -5, dt: 0.1, freq: 1234.0, slot_start: EVEN + 15.0 };
    st.answer(&cq);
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
    st.answer(&cq);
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
    st.answer(&cq);
    let s = st.state();
    assert_eq!((s.rx, s.tx), (1234, 1500), "RX moves onto the station, TX stays");
    st.set_hold_tx(false);
    st.abort();
    st.answer(&cq);
    assert_eq!(st.state().tx, 1234, "without hold, TX follows");
}

/// A radio dial: the test turns the "knob" by writing to it.
struct MockDial(Arc<Mutex<f64>>, bool);
impl rustyft8_server::rig::Dial for MockDial {
    fn dial(&mut self) -> Result<f64, rustyft8_server::rig::RigError> {
        Ok(*self.0.lock().unwrap())
    }
    fn set_dial(&mut self, hz: f64) -> Result<(), rustyft8_server::rig::RigError> {
        if self.1 {
            return Err(rustyft8_server::rig::RigError::Rig { code: -9, command: format!("F {hz}") });
        }
        *self.0.lock().unwrap() = hz;
        Ok(())
    }
}

#[test]
fn the_dial_is_reported_followed_and_tuned() {
    use std::time::{Duration, Instant};
    let rec = Rec::default();
    let st = station(&rec);
    assert_eq!((st.state().dial, st.state().dial_control), (None, false));
    assert!(st.set_dial(7_074_000.0).unwrap_err().contains("no rig control"));

    let knob = Arc::new(Mutex::new(14_074_000.0));
    st.attach_dial(Box::new(MockDial(knob.clone(), false)), Duration::from_millis(20));
    assert_eq!((st.state().dial, st.state().dial_control), (Some(14_074_000), true), "read at once");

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
    st.attach_dial(Box::new(MockDial(Arc::new(Mutex::new(14_074_000.0)), true)), std::time::Duration::from_secs(60));
    let err = st.set_dial(7_074_000.0).unwrap_err();
    assert!(err.contains("command rejected by the radio"), "{err}");
    assert_eq!(st.state().dial, Some(14_074_000), "unchanged");

    let st2 = station(&rec);
    st2.set_fixed_dial(7_074_000.0);
    assert_eq!((st2.state().dial, st2.state().dial_control), (Some(7_074_000), false));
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
    st.enable_tx(true);

    let wait = |what: &str| {
        let t0 = Instant::now();
        loop {
            let seen = rec.events.lock().unwrap().iter().any(|e| matches!(e, StationEvent::Tx(t) if t.event == what));
            if seen {
                return;
            }
            assert!(t0.elapsed() < Duration::from_secs(3), "no {what} event");
            std::thread::sleep(Duration::from_millis(10));
        }
    };
    wait("started");
    assert!(st.transmitting());
    st.halt();
    wait("halted");
    assert!(!st.transmitting() && !st.tx_enabled());
    assert_eq!(rec.ptt.lock().unwrap().last(), Some(&false), "unkeyed");
    assert_eq!(st.qso_state().raw, None, "the repeating message is dropped");
    // The state reported `transmitting` going on with keying and off with the halt.
    let mut tx: Vec<bool> =
        rec.events.lock().unwrap().iter().filter_map(|e| match e { StationEvent::State(s) => Some(s.transmitting), _ => None }).collect();
    tx.dedup();
    assert_eq!(tx, vec![false, true, false]);

    // Tune: on, reported in the state as tuning (and transmitting), then off.
    let tuning = |want: bool| {
        let t0 = Instant::now();
        while st.state().tuning != want {
            assert!(t0.elapsed() < Duration::from_secs(3), "tuning never became {want}");
            std::thread::sleep(Duration::from_millis(10));
        }
    };
    st.tune(true).unwrap();
    tuning(true);
    assert!(st.transmitting());
    assert_eq!(rec.ptt.lock().unwrap().last(), Some(&true));
    st.tune(false).unwrap();
    tuning(false);
    assert!(!st.transmitting());
    assert_eq!(rec.ptt.lock().unwrap().last(), Some(&false));
}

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
    // Connect: hello, then the whole state (can_transmit: a station is attached).
    assert_eq!(read()["type"], "hello");
    let s = read();
    assert_eq!((s["type"].as_str(), s["can_transmit"].as_bool()), (Some("state"), Some(true)));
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
    assert_eq!((s["transmitting"].as_bool(), s["can_transmit"].as_bool()), (Some(false), Some(true)));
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

    // No transmitter attached to this station: tune is refused.
    send(&mut ws, r#"{"type":"tune","on":true}"#);
    let r = next(&mut ws);
    assert_eq!((r["type"].as_str(), r["request"].as_str()), (Some("error"), Some("tune")));
    let r = { send(&mut ws, r#"{"type":"get_state"}"#); next(&mut ws) };
    // No rig control on this station: dial unknown, and set_dial is refused.
    assert!(r["dial"].is_null() && r["dial_control"] == false);
    send(&mut ws, r#"{"type":"set_dial","hz":14074000}"#);
    let r = next(&mut ws);
    assert_eq!((r["type"].as_str(), r["request"].as_str()), (Some("error"), Some("set_dial")));
    assert!(r["message"].as_str().unwrap().contains("--rigctld"));
}
