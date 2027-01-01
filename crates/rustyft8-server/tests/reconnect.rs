// SPDX-FileCopyrightText: 2026 John Rudolf Lewis (N0YPR)
// SPDX-License-Identifier: GPL-3.0-or-later
//! The server as `rustyft8 server` runs it, changing its radio and transmitter while running:
//! a recording stands in for the radio (looped in real time) and WAV files for the
//! transmitter, so this runs anywhere.
#![cfg(feature = "web")]

use rustyft8::audio::sim::{simulate, SimSignal};
use rustyft8_server::run::{Options, Part, Server};
use rustyft8_server::settings::{Settings, SettingsFile, Source};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

/// A scratch directory of its own, removed afterwards.
struct Dir(PathBuf);
impl Dir {
    fn new(name: &str) -> Dir {
        let d = std::env::temp_dir().join(format!("rustyft8-reconnect-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        Dir(d)
    }
    fn path(&self, name: &str) -> PathBuf {
        self.0.join(name)
    }
}
impl Drop for Dir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// A slot with `message` in it, strong enough to decode every time.
fn recording(path: &Path, message: &str) {
    let s = SimSignal { message: message.into(), freq: 1200.0, dt: 0.0, snr_db: -5.0 };
    rustyft8::audio::wav::write_wav(path, &simulate(&[s], 7, 100.0)).unwrap();
}

/// A server on a free local port, replaying `file`, with the settings changed by `change`.
fn server(dir: &Dir, file: &Path, change: impl FnOnce(&mut Settings)) -> Server {
    let (mut f, _) = SettingsFile::open(dir.path("server.toml"), None).unwrap();
    f.update_with(|s| {
        s.web.listen = "127.0.0.1:0".into();
        s.radio.source = Source::File;
        s.radio.file = file.display().to_string();
        s.pskreporter.query = false;
        // A password, so the websocket can be logged in to (see connect).
        s.web.password = rustyft8_server::auth::hash_password("test password").unwrap();
        s.web.session_secret = rustyft8_server::auth::new_secret();
        change(s);
    })
    .unwrap();
    Server::start(f, Options { retry: Duration::from_millis(300), ..Options::default() }).unwrap()
}

fn wait_for(what: &str, secs: u64, mut f: impl FnMut() -> bool) {
    let t = Instant::now();
    while !f() {
        assert!(t.elapsed() < Duration::from_secs(secs), "timed out waiting for {what}");
        std::thread::sleep(Duration::from_millis(20));
    }
}

fn ok(p: &Part) -> bool {
    matches!(p, Part::Ok(_))
}

type Ws = tungstenite::WebSocket<tungstenite::stream::MaybeTlsStream<std::net::TcpStream>>;

/// The websocket, with a session as a logged-in browser has.
fn connect(s: &Server) -> Ws {
    use tungstenite::client::IntoClientRequest;
    let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_secs();
    let token = rustyft8_server::auth::make_token(&s.settings().web.session_secret, now + 600);
    let mut req = format!("ws://{}/ws", s.web_addr()).into_client_request().unwrap();
    req.headers_mut().insert("Cookie", format!("rustyft8_session={token}").parse().unwrap());
    let (ws, _) = tungstenite::connect(req).unwrap();
    if let tungstenite::stream::MaybeTlsStream::Plain(t) = ws.get_ref() {
        t.set_read_timeout(Some(Duration::from_millis(500))).unwrap();
    }
    ws
}

/// Read until a `decodes` message carries `message`; waterfall rows counted on the way.
fn wait_for_decode(ws: &mut Ws, message: &str, secs: u64) -> usize {
    let t = Instant::now();
    let mut rows = 0;
    loop {
        assert!(t.elapsed() < Duration::from_secs(secs), "no decode of {message:?} in {secs} s ({rows} waterfall rows)");
        match ws.read() {
            Ok(tungstenite::Message::Binary(_)) => rows += 1,
            Ok(tungstenite::Message::Text(m)) if m.contains("\"decodes\"") && m.contains(message) => return rows,
            Ok(_) => {}
            Err(tungstenite::Error::Io(e)) if matches!(e.kind(), std::io::ErrorKind::WouldBlock | std::io::ErrorKind::TimedOut) => {}
            Err(e) => panic!("{e}"),
        }
    }
}

#[test]
fn a_radio_that_is_not_there_is_retried_while_the_server_runs() {
    let dir = Dir::new("missing");
    let file = dir.path("later.wav");
    let s = server(&dir, &file, |_| {});
    // Up and serving, with a station, though the radio is not there.
    wait_for("the radio to fail", 5, || matches!(s.status().radio, Part::Error(_)));
    let Part::Error(why) = s.status().radio else { unreachable!() };
    assert!(why.contains("later.wav") && why.contains("trying again"), "{why}");
    assert!(!s.station().state().rig_control);
    let _ws = connect(&s);
    // It appears: the next try finds it.
    recording(&file, "CQ K1ABC FN42");
    wait_for("the radio", 5, || ok(&s.status().radio));
    assert_eq!(s.status().transmit, Part::Off, "no transmitter set");
    s.stop();
}

#[test]
fn a_new_source_is_switched_to_in_place_and_decoding_carries_on() {
    let dir = Dir::new("switch");
    let (a, b) = (dir.path("a.wav"), dir.path("b.wav"));
    recording(&a, "CQ K1ABC FN42");
    recording(&b, "CQ W9XYZ EN52");
    let s = server(&dir, &a, |_| {});
    let mut ws = connect(&s);
    wait_for("the radio", 5, || ok(&s.status().radio));
    wait_for_decode(&mut ws, "K1ABC", 40);

    let mut new = s.settings();
    new.radio.file = b.display().to_string();
    assert_eq!(s.apply(new).unwrap(), Vec::<String>::new());
    wait_for("the new source", 5, || matches!(&s.status().radio, Part::Ok(d) if d.contains("b.wav")));
    let rows = wait_for_decode(&mut ws, "W9XYZ", 40);
    assert!(rows > 20, "the waterfall kept going: {rows} rows");
    // Saved, for next time.
    let (again, _) = SettingsFile::open(dir.path("server.toml"), None).unwrap();
    assert!(again.settings().radio.file.ends_with("b.wav"));
    s.stop();
}

#[test]
fn a_transmitter_that_fails_is_retried_and_reception_carries_on() {
    let dir = Dir::new("tx");
    let file = dir.path("a.wav");
    recording(&file, "CQ K1ABC FN42");
    let s = server(&dir, &file, |s| {
        s.station.call = "N0YPR".into();
        s.transmit.device = "No Such Sound Card 12345".into();
    });
    wait_for("the transmitter to fail", 5, || matches!(s.status().transmit, Part::Error(_)));
    assert!(ok(&s.status().radio), "still receiving: {:?}", s.status());
    assert!(!s.station().state().can_transmit);
    // Point it at WAV files instead: transmitting works, without a restart.
    let out = dir.path("tx");
    let mut new = s.settings();
    new.transmit.device.clear();
    new.transmit.wav = out.display().to_string();
    s.apply(new).unwrap();
    wait_for("the transmitter", 5, || ok(&s.status().transmit));
    assert!(s.station().state().can_transmit);
    s.stop();
}

#[test]
fn changing_the_transmitter_mid_transmission_unkeys_first() {
    let dir = Dir::new("tone");
    let file = dir.path("a.wav");
    recording(&file, "CQ K1ABC FN42");
    let first = dir.path("tx1");
    let s = server(&dir, &file, |s| {
        s.station.call = "N0YPR".into();
        s.transmit.wav = first.display().to_string();
    });
    wait_for("the transmitter", 5, || ok(&s.status().transmit));
    s.station().tone(true).unwrap();
    wait_for("the tone", 5, || s.station().state().transmitting);
    let second = dir.path("tx2");
    let mut new = s.settings();
    new.transmit.wav = second.display().to_string();
    s.apply(new).unwrap();
    wait_for("the new transmitter", 5, || matches!(&s.status().transmit, Part::Ok(d) if d.contains("tx2")));
    let st = s.station().state();
    assert!(!st.transmitting && !st.tone && !st.tx_enable, "{st:?}");
    assert!(st.can_transmit);
    s.stop();
}

#[test]
fn settings_that_apply_at_once_and_settings_that_are_refused() {
    let dir = Dir::new("apply");
    let file = dir.path("a.wav");
    recording(&file, "CQ K1ABC FN42");
    let s = server(&dir, &file, |_| {});
    wait_for("the radio", 5, || ok(&s.status().radio));

    let mut new = s.settings();
    new.station.call = "k1abc".into();
    new.station.grid = "fn42".into();
    new.transmit.hold_tx = true;
    new.decode.depth = 2;
    assert_eq!(s.apply(new).unwrap(), Vec::<String>::new());
    let st = s.station().state();
    assert_eq!((st.qso.my_call.as_str(), st.qso.my_grid.as_str(), st.hold_tx), ("K1ABC", "FN42", true));
    let text = std::fs::read_to_string(dir.path("server.toml")).unwrap();
    assert!(text.contains("call = \"K1ABC\"") && text.contains("depth = 2"), "{text}");

    // Unacceptable: nothing changes.
    let mut bad = s.settings();
    bad.radio.source = Source::Icom;
    bad.decode.depth = 9;
    let fields: Vec<_> = s.apply(bad).unwrap_err().iter().map(|e| e.field).collect();
    assert_eq!(fields, ["host", "user", "depth"]);
    assert_eq!(s.settings().radio.source, Source::File);

    // The callsign cannot change mid-QSO.
    s.station()
        .answer(&rustyft8_server::qso::Rx { text: "CQ W9XYZ EN52".into(), snr: 0, dt: 0.0, freq: 1000.0, slot_start: 0.0 })
        .unwrap();
    let mut mid = s.settings();
    mid.station.call = "W1AW".into();
    let e = s.apply(mid).unwrap_err();
    assert_eq!((e[0].section, e[0].field), ("station", "call"));
    assert_eq!(s.settings().station.call, "K1ABC", "not saved either");

    // Where the web UI is served changes only with a restart.
    let mut web = s.settings();
    web.web.listen = "127.0.0.1:1".into();
    assert!(s.apply(web).unwrap()[0].contains("restart"));
    s.stop();
}

/// The next text message of `kind`, skipping the rest.
fn next_of(ws: &mut Ws, kind: &str) -> serde_json::Value {
    let t = Instant::now();
    loop {
        assert!(t.elapsed() < Duration::from_secs(10), "no {kind} message");
        match ws.read() {
            Ok(tungstenite::Message::Text(m)) => {
                let v: serde_json::Value = serde_json::from_str(m.as_str()).unwrap();
                if std::env::var("DEBUG_WS").is_ok() {
                    eprintln!("WS {}", &m.as_str()[..m.len().min(150)]);
                }
                if v["type"] == kind {
                    return v;
                }
            }
            Ok(_) => {}
            Err(tungstenite::Error::Io(e)) if matches!(e.kind(), std::io::ErrorKind::WouldBlock | std::io::ErrorKind::TimedOut) => {}
            Err(e) => panic!("{e}"),
        }
    }
}

#[test]
fn the_settings_menu_reads_and_changes_the_settings_over_the_websocket() {
    let dir = Dir::new("menu");
    let file = dir.path("a.wav");
    recording(&file, "CQ K1ABC FN42");
    let s = server(&dir, &file, |s| s.radio.password = "radio secret".into());
    let mut ws = connect(&s);
    // On connect: the settings, without a secret in them, and the radio's status.
    let m = next_of(&mut ws, "settings");
    let text = m.to_string();
    assert!(!text.contains("radio secret") && !text.contains("argon2") && !text.contains("session-secret"), "{text}");
    assert_eq!(m["settings"]["radio"]["password_set"], true);
    assert_eq!(m["settings"]["radio"]["source"], "file");

    // A change: saved, put into effect, and sent to every client.
    ws.send(tungstenite::Message::text(r#"{"type":"save_settings","settings":{"decode":{"depth":2},"station":{"call":"k1abc"}}}"#)).unwrap();
    assert_eq!(next_of(&mut ws, "settings_saved")["notes"], serde_json::json!([]));
    let m = next_of(&mut ws, "settings");
    assert_eq!((m["settings"]["decode"]["depth"].as_i64(), m["settings"]["station"]["call"].as_str()), (Some(2), Some("K1ABC")));
    assert_eq!(s.station().my_call(), "K1ABC");
    assert_eq!(s.settings().radio.password, "radio secret", "kept, though never sent");

    // Not acceptable: every reason, nothing changed.
    ws.send(tungstenite::Message::text(r#"{"type":"save_settings","settings":{"radio":{"source":"icom"},"decode":{"depth":7}}}"#)).unwrap();
    let e = next_of(&mut ws, "settings_error");
    let fields: Vec<_> = e["errors"].as_array().unwrap().iter().map(|x| format!("{}.{}", x["section"].as_str().unwrap(), x["field"].as_str().unwrap())).collect();
    assert_eq!(fields, ["radio.host", "radio.user", "decode.depth"]);
    assert_eq!(s.settings().decode.depth, 2);

    // A new radio: its status reaches the menu as it connects.
    let b = dir.path("b.wav");
    recording(&b, "CQ W9XYZ EN52");
    ws.send(tungstenite::Message::text(format!(r#"{{"type":"save_settings","settings":{{"radio":{{"file":{:?}}}}}}}"#, b.display().to_string()))).unwrap();
    let t = Instant::now();
    loop {
        let m = next_of(&mut ws, "settings");
        if m["status"]["radio"]["state"] == "ok" && m["status"]["radio"]["detail"].as_str().unwrap().contains("b.wav") {
            break;
        }
        assert!(t.elapsed() < Duration::from_secs(10));
    }
    ws.send(tungstenite::Message::text(r#"{"type":"list_devices"}"#)).unwrap();
    let d = next_of(&mut ws, "devices");
    assert!(d["inputs"].is_array() && d["outputs"].is_array());
    s.stop();
}
