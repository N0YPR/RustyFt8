// SPDX-FileCopyrightText: 2026 John Rudolf Lewis (N0YPR)
// SPDX-License-Identifier: GPL-3.0-or-later
//! The rigctld client against a stand-in rigctld speaking Hamlib's extended response format.

use rustyft8_server::rig::{PttMode, RigError, Rigctld};
use std::io::{BufRead, BufReader, Write};
use std::net::TcpListener;
use std::sync::{Arc, Mutex};
use std::time::Duration;

#[derive(Default)]
struct Mock {
    /// Every command received, without the `+`.
    seen: Vec<String>,
    ptt: i32,
    freq: i64,
    mode: (String, i64),
    /// Answer `T` commands with this error code instead of 0.
    reject_ptt: Option<i32>,
    /// Close the connection after this many more commands (once).
    drop_after: Option<usize>,
}

fn mock() -> (String, Arc<Mutex<Mock>>) {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let addr = listener.local_addr().unwrap().to_string();
    let state = Arc::new(Mutex::new(Mock { freq: 14_074_000, mode: ("USB".into(), 3000), ..Mock::default() }));
    let st = state.clone();
    std::thread::spawn(move || {
        for conn in listener.incoming() {
            let Ok(conn) = conn else { return };
            let st = st.clone();
            std::thread::spawn(move || {
                let mut w = conn.try_clone().unwrap();
                for line in BufReader::new(conn).lines() {
                    let Ok(line) = line else { return };
                    let cmd = line.trim().trim_start_matches('+').to_string();
                    let mut m = st.lock().unwrap();
                    m.seen.push(cmd.clone());
                    let parts: Vec<&str> = cmd.split_whitespace().collect();
                    let reply = match parts.as_slice() {
                        ["T", v] => match m.reject_ptt {
                            Some(code) => format!("set_ptt: {v}\nRPRT {code}\n"),
                            None => {
                                m.ptt = v.parse().unwrap();
                                format!("set_ptt: {v}\nRPRT 0\n")
                            }
                        },
                        ["t"] => format!("get_ptt:\nPTT: {}\nRPRT 0\n", m.ptt),
                        ["f"] => format!("get_freq:\nFrequency: {}\nRPRT 0\n", m.freq),
                        ["F", v] => {
                            m.freq = v.parse().unwrap();
                            format!("set_freq: {v}\nRPRT 0\n")
                        }
                        ["m"] => format!("get_mode:\nMode: {}\nPassband: {}\nRPRT 0\n", m.mode.0, m.mode.1),
                        ["G", "TUNE"] => "vfo_op: TUNE\nRPRT 0\n".into(),
                        ["G", _] => "RPRT -11\n".into(),
                        ["M", mode, pb] => {
                            m.mode = (mode.to_string(), pb.parse().unwrap());
                            format!("set_mode: {mode} {pb}\nRPRT 0\n")
                        }
                        _ => "RPRT -1\n".into(),
                    };
                    let close = match &mut m.drop_after {
                        Some(0) => {
                            m.drop_after = None;
                            true
                        }
                        Some(n) => {
                            *n -= 1;
                            false
                        }
                        None => false,
                    };
                    drop(m);
                    if close {
                        return; // drop the connection without answering
                    }
                    if w.write_all(reply.as_bytes()).is_err() {
                        return;
                    }
                }
            });
        }
    });
    (addr, state)
}

const T: Duration = Duration::from_secs(2);

#[test]
fn ptt_frequency_and_mode() {
    let (addr, st) = mock();
    let mut rig = Rigctld::connect(&addr, T).unwrap();
    assert!(!rig.ptt().unwrap());
    rig.set_ptt(true).unwrap();
    assert!(rig.ptt().unwrap());
    rig.set_ptt(false).unwrap();
    assert!(!rig.ptt().unwrap());

    assert_eq!(rig.freq().unwrap(), 14_074_000.0);
    rig.set_freq(7_074_000.4).unwrap();
    assert_eq!(rig.freq().unwrap(), 7_074_000.0);
    rig.set_mode("PKTUSB", 0).unwrap();
    assert_eq!(rig.mode().unwrap(), ("PKTUSB".to_string(), 0));

    let seen = st.lock().unwrap().seen.clone();
    assert_eq!(seen[..4], ["t", "t", "T 1", "t"], "connect checks PTT first: {seen:?}");
    assert!(seen.contains(&"F 7074000".to_string()) && seen.contains(&"M PKTUSB 0".to_string()), "{seen:?}");
}

#[test]
fn vfo_ops_start_the_radios_tuner() {
    use rustyft8_server::rig::RigControl;
    let (addr, st) = mock();
    let mut rig = Rigctld::connect(&addr, T).unwrap();
    rig.start_atu_tune().unwrap();
    assert_eq!(st.lock().unwrap().seen.last().map(String::as_str), Some("G TUNE"));
    let err = rig.vfo_op("BAND_UP").unwrap_err();
    assert!(err.to_string().contains("not available on this radio"), "{err}");
}

#[test]
fn data_ptt_uses_t3() {
    let (addr, st) = mock();
    let mut rig = Rigctld::connect(&addr, T).unwrap().with_ptt_mode(PttMode::Data);
    rig.set_ptt(true).unwrap();
    rig.set_ptt(false).unwrap();
    let seen = st.lock().unwrap().seen.clone();
    assert!(seen.ends_with(&["T 3".to_string(), "T 0".to_string()]), "{seen:?}");
}

#[test]
fn a_radio_error_is_reported_with_hamlibs_meaning() {
    let (addr, st) = mock();
    let mut rig = Rigctld::connect(&addr, T).unwrap();
    st.lock().unwrap().reject_ptt = Some(-9);
    let err = rig.set_ptt(true).unwrap_err();
    assert_eq!(err, RigError::Rig { code: -9, command: "T 1".into() });
    assert!(err.to_string().contains("command rejected by the radio"), "{err}");
}

#[test]
fn a_dropped_connection_is_reopened() {
    let (addr, st) = mock();
    let mut rig = Rigctld::connect(&addr, T).unwrap();
    st.lock().unwrap().drop_after = Some(0); // the next command gets no answer, just a close
    assert_eq!(rig.freq().unwrap(), 14_074_000.0, "retried over a new connection");
    let seen = st.lock().unwrap().seen.clone();
    assert_eq!(seen.iter().filter(|c| *c == "f").count(), 2, "sent twice: {seen:?}");
}

#[test]
fn dropping_a_keyed_client_unkeys() {
    let (addr, st) = mock();
    let mut rig = Rigctld::connect(&addr, T).unwrap();
    rig.set_ptt(true).unwrap();
    drop(rig);
    let m = st.lock().unwrap();
    assert_eq!(m.seen.last().map(String::as_str), Some("T 0"));
    assert_eq!(m.ptt, 0);
}

#[test]
fn nothing_listening_is_a_clear_error() {
    let port = TcpListener::bind("127.0.0.1:0").unwrap().local_addr().unwrap().port(); // freed again
    let err = Rigctld::connect(("127.0.0.1", port), Duration::from_millis(300)).err().expect("no rigctld");
    assert!(matches!(err, RigError::Io(_)), "{err:?}");
    assert!(err.to_string().starts_with("rigctld: 127.0.0.1:"), "{err}");
}

#[test]
fn the_transmit_scheduler_keys_through_rigctld() {
    use rustyft8_server::audio::{AudioError, AudioSink};
    use rustyft8_server::tx::{TxConfig, TxEvent, TxRequest, TxScheduler};
    struct Null;
    impl AudioSink for Null {
        fn play(&mut self, _: Vec<f32>, _: f64) -> Result<(), AudioError> {
            Ok(())
        }
        fn stop(&mut self) {}
        fn is_playing(&self) -> bool {
            false
        }
        fn describe(&self) -> String {
            "null".into()
        }
    }
    let (addr, st) = mock();
    let rig = Rigctld::connect(&addr, T).unwrap();
    let mut s = TxScheduler::new(
        TxConfig::default(),
        Box::new(|_| Some(TxRequest { message: "CQ N0YPR DN70".into(), freq: 1500.0 })),
        Box::new(Null),
        Box::new(rig),
    );
    let slot = 1_766_448_030.0;
    let mut ev = Vec::new();
    let mut t = -1.0;
    while t < 14.0 {
        ev.extend(s.tick(slot + t));
        t += 0.01;
    }
    assert!(matches!(ev.last(), Some(TxEvent::Finished { .. })), "{ev:?}");
    let seen = st.lock().unwrap().seen.clone();
    let ptt: Vec<_> = seen.iter().filter(|c| c.starts_with('T')).collect();
    assert_eq!(ptt, ["T 1", "T 0"], "{seen:?}");
}
