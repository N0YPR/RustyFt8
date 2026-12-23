// SPDX-FileCopyrightText: 2026 John Rudolf Lewis (N0YPR)
// SPDX-License-Identifier: GPL-3.0-or-later
//! Two stations work a complete FT8 QSO through the air: out of the speakers, into the microphone.
//!
//! N0YPR calls CQ; K1ABC answers CQs automatically. Both run the real QSO engine. One decoder
//! listens on the microphone and hands every decode to both (each ignores its own messages);
//! one transmit scheduler plays whichever station is due out of the speakers. They transmit in
//! alternate slots, as on the air, so they never overlap.
//!
//! ```sh
//! cargo run --release -p rustyft8-server --example acoustic_qso -- \
//!     "MacBook Pro Microphone" "MacBook Pro Speakers" 0.3
//! ```

use rustyft8::stream::StreamDecoder;
use rustyft8::Params;
use rustyft8_server::audio::soundcard::{Channel, SoundCardSink, SoundCardSource};
use rustyft8_server::audio::AudioSource;
use rustyft8_server::qso::{QsoConfig, QsoEngine, QsoEvent, Rx, Select};
use rustyft8_server::tx::{system_time, TxConfig, TxEvent, TxRequest, TxRunner, TxScheduler, Vox};
use std::sync::{Arc, Mutex};

const NAMES: [&str; 2] = ["N0YPR", "K1ABC"];

fn hms(t: f64) -> String {
    let s = t.floor() as i64 % 86_400;
    format!("{:02}:{:02}:{:02}", s / 3600, s / 60 % 60, s % 60)
}

fn main() {
    let args: Vec<String> = std::env::args().collect();
    let mic = args.get(1).map(String::as_str);
    let speakers = args.get(2).map(String::as_str);
    let level: f32 = args.get(3).and_then(|s| s.parse().ok()).unwrap_or(0.3);
    let limit = 200.0; // seconds before giving up

    let a = QsoEngine::new(QsoConfig {
        my_call: NAMES[0].into(),
        my_grid: "DN70".into(),
        reply_to_my_cq: Some(Select::First),
        tx_freq: 1200.0,
        hold_tx_freq: true,
        ..QsoConfig::default()
    });
    let b = QsoEngine::new(QsoConfig {
        my_call: NAMES[1].into(),
        my_grid: "FN42".into(),
        answer_cqs: Some(Select::First),
        tx_freq: 1800.0,
        hold_tx_freq: true,
        ..QsoConfig::default()
    });
    let engines = Arc::new(Mutex::new([a, b]));
    // Set by either side: the engine logs a QSO when it receives the final 73, or when it
    // commits to sending it.
    let logged = Arc::new(Mutex::new([false, false]));

    // N0YPR calls CQ starting in the first slot at least two seconds away.
    let now = system_time();
    let first = ((now + 2.0) / 15.0).ceil() * 15.0;
    engines.lock().unwrap()[0].call_cq(((first / 15.0) as i64 & 1) as usize);
    println!("{}  N0YPR will call CQ from {}", hms(now), hms(first));

    let mut src = SoundCardSource::open(mic, Channel::Mono, 100).expect("microphone");
    let sink = SoundCardSink::open(speakers).expect("speakers");
    println!("listening on {}, transmitting on {} at level {level}", src.describe(), sink_desc(&sink));

    // Whoever is due transmits. Their slots alternate, so at most one says yes.
    let tx_engines = engines.clone();
    let tx_logged = logged.clone();
    let source = move |slot: f64| -> Option<TxRequest> {
        let mut e = tx_engines.lock().unwrap();
        for (i, eng) in e.iter_mut().enumerate() {
            let (plan, events) = eng.tx_for_slot(slot);
            for ev in events {
                report(i, &ev, &tx_logged);
            }
            if let Some(p) = plan {
                println!("{}  {} sends Tx{}: {:?} at {} Hz", hms(slot), NAMES[i], p.tx_number, p.message, p.freq);
                return Some(TxRequest { message: p.message, freq: p.freq });
            }
        }
        None
    };
    let cfg = TxConfig { level, ..TxConfig::default() };
    let runner = TxRunner::spawn(TxScheduler::new(cfg, Box::new(source), Box::new(sink), Box::new(Vox)), system_time);

    let mut sd = StreamDecoder::new(Params::default());
    let start = system_time();
    while system_time() - start < limit && *logged.lock().unwrap() != [true, true] {
        let chunk = match src.next_chunk() {
            Ok(Some(c)) => c,
            Ok(None) => break,
            Err(e) => panic!("microphone: {e}"),
        };
        for ev in sd.push(&chunk.samples, chunk.time) {
            if ev.decodes.is_empty() {
                continue;
            }
            for d in &ev.decodes {
                println!("{}  heard  {:>3} dB  DT {:>4.1}  {:>4.0} Hz  {}", hms(ev.slot_start), d.snr, d.dt, d.freq, d.message);
            }
            let rx: Vec<Rx> = ev.decodes.iter().map(|d| Rx::from_decoded(d, ev.slot_start)).collect();
            let mut e = engines.lock().unwrap();
            for (i, eng) in e.iter_mut().enumerate() {
                for qe in eng.on_decodes(&rx) {
                    report(i, &qe, &logged);
                }
            }
        }
        for te in runner.events() {
            if let TxEvent::Failed { error, .. } = te {
                println!("TX failed: {error}");
            }
        }
    }
    // Let the last transmission finish before stopping.
    std::thread::sleep(std::time::Duration::from_secs(14));
    drop(runner);
    println!(
        "{}",
        if *logged.lock().unwrap() == [true, true] { "QSO COMPLETE: both stations logged it" } else { "QSO not completed within the time limit" }
    );
}

fn report(station: usize, ev: &QsoEvent, logged: &Mutex<[bool; 2]>) {
    if matches!(ev, QsoEvent::Logged(_)) {
        logged.lock().unwrap()[station] = true;
    }
    println!("          {} engine: {ev:?}", NAMES[station]);
}

fn sink_desc(s: &SoundCardSink) -> String {
    use rustyft8_server::audio::AudioSink;
    s.describe()
}
