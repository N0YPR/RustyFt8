// SPDX-FileCopyrightText: 2026 John Rudolf Lewis (N0YPR)
// SPDX-License-Identifier: GPL-3.0-or-later
//! The web server end to end: audio in, waterfall frames out over a real websocket.
#![cfg(feature = "web")]

use rustyft8_server::waterfall::{Waterfall, WaterfallConfig, FRAME_HEADER_LEN};
use rustyft8_server::web::WebServer;
use std::io::{Read, Write};
use std::time::{Duration, Instant};
use tungstenite::Message;

#[test]
fn serves_the_page() {
    let server = WebServer::start("127.0.0.1:0").unwrap();
    let mut s = std::net::TcpStream::connect(server.local_addr()).unwrap();
    s.write_all(b"GET / HTTP/1.1\r\nHost: localhost\r\nConnection: close\r\n\r\n").unwrap();
    let mut resp = String::new();
    s.read_to_string(&mut resp).unwrap();
    assert!(resp.starts_with("HTTP/1.1 200"), "{resp:.80}");
    assert!(resp.to_ascii_lowercase().contains("content-type: text/html"), "{resp:.300}");
    if rustyft8_server::web::ui_embedded() {
        assert!(resp.contains("<div id=\"app\">"), "the Vite-built page");
    } else {
        assert!(resp.contains("built without the web UI"), "the placeholder page");
    }
}

#[test]
fn serves_hashed_assets_and_404s() {
    let server = WebServer::start("127.0.0.1:0").unwrap();
    let get = |path: &str| {
        let mut s = std::net::TcpStream::connect(server.local_addr()).unwrap();
        write!(s, "GET {path} HTTP/1.1\r\nHost: localhost\r\nConnection: close\r\n\r\n").unwrap();
        let mut resp = String::new();
        s.read_to_string(&mut resp).unwrap();
        resp
    };
    assert!(get("/no/such/file.js").starts_with("HTTP/1.1 404"));
    if rustyft8_server::web::ui_embedded() {
        let page = get("/");
        let js = page.split("src=\"/").nth(1).and_then(|r| r.split('"').next()).expect("index.html loads a script");
        let resp = get(&format!("/{js}"));
        assert!(resp.starts_with("HTTP/1.1 200"), "{resp:.80}");
        assert!(resp.contains("text/javascript"), "{resp:.300}");
        assert!(resp.contains("immutable"), "hashed assets are cached for good");
    }
}

#[test]
fn streams_waterfall_rows() {
    let server = WebServer::start("127.0.0.1:0").unwrap();
    let url = format!("ws://{}/ws", server.local_addr());
    let (mut ws, _) = tungstenite::connect(url).unwrap();
    if let tungstenite::stream::MaybeTlsStream::Plain(s) = ws.get_mut() {
        s.set_read_timeout(Some(Duration::from_secs(5))).unwrap();
    }

    match ws.read().unwrap() {
        Message::Text(t) => assert_eq!(t.as_str(), r#"{"type":"hello","protocol":1}"#),
        m => panic!("expected hello, got {m:?}"),
    }
    match ws.read().unwrap() {
        Message::Text(t) => {
            let s: serde_json::Value = serde_json::from_str(t.as_str()).unwrap();
            assert_eq!(s["type"], "state");
            assert_eq!((s["rx"].as_u64(), s["tx"].as_u64()), (Some(1500), Some(1500)));
            assert_eq!((s["can_transmit"].as_bool(), s["tx_enable"].as_bool()), (Some(false), Some(false)));
            assert!(s["qso"].is_null(), "no station attached");
        }
        m => panic!("expected state, got {m:?}"),
    }

    // The subscription is registered when the upgrade is handled; wait for it.
    let t0 = Instant::now();
    while server.clients() == 0 {
        assert!(t0.elapsed() < Duration::from_secs(5), "client never registered");
        std::thread::sleep(Duration::from_millis(10));
    }

    // 1 s of a 1000 Hz tone.
    let audio: Vec<f32> =
        (0..12_000).map(|i| 1000.0 * (2.0 * std::f32::consts::PI * 1000.0 * i as f32 / 12_000.0).sin()).collect();
    let mut wf = Waterfall::new(WaterfallConfig::default());
    let rows = wf.push(&audio, 1_700_000_000.0);
    for r in &rows {
        server.send_row(r);
    }

    for want in &rows {
        let Message::Binary(frame) = ws.read().unwrap() else { panic!("expected a binary frame") };
        assert_eq!(frame.len(), FRAME_HEADER_LEN + want.bins.len());
        assert_eq!(&frame[..], &want.encode()[..]);
        let bins = &frame[FRAME_HEADER_LEN..];
        let peak = bins.iter().enumerate().max_by_key(|(_, v)| **v).unwrap().0;
        assert!((want.start_hz + peak as f32 * want.bin_hz - 1000.0).abs() <= want.bin_hz);
    }
}

fn connect(server: &WebServer) -> tungstenite::WebSocket<tungstenite::stream::MaybeTlsStream<std::net::TcpStream>> {
    let (mut ws, _) = tungstenite::connect(format!("ws://{}/ws", server.local_addr())).unwrap();
    if let tungstenite::stream::MaybeTlsStream::Plain(s) = ws.get_mut() {
        s.set_read_timeout(Some(Duration::from_secs(5))).unwrap();
    }
    ws
}

fn read_json(ws: &mut tungstenite::WebSocket<tungstenite::stream::MaybeTlsStream<std::net::TcpStream>>) -> serde_json::Value {
    match ws.read().unwrap() {
        Message::Text(t) => serde_json::from_str(t.as_str()).unwrap(),
        m => panic!("expected text, got {m:?}"),
    }
}

#[test]
fn decodes_are_sent_live_and_replayed_to_late_clients() {
    use rustyft8_server::web::{DecodeStage, WebDecode};
    let server = WebServer::start("127.0.0.1:0").unwrap();
    let mut early = connect(&server);
    assert_eq!(read_json(&mut early)["type"], "hello");
    assert_eq!(read_json(&mut early)["type"], "state");
    let t0 = Instant::now();
    while server.clients() == 0 {
        assert!(t0.elapsed() < Duration::from_secs(5), "client never registered");
        std::thread::sleep(Duration::from_millis(10));
    }

    let d = WebDecode { snr: -12, dt: 0.25, freq: 1234.0, message: "CQ K1ABC FN42".into(), ap: 0, info: None };
    server.send_decodes("FT8", 1_766_448_030.0, DecodeStage::Early, &[d]);
    server.send_decodes("FT8", 1_766_448_030.0, DecodeStage::Final, &[]); // empty: not sent

    let check = |v: &serde_json::Value| {
        assert_eq!(v["type"], "decodes");
        assert_eq!(v["mode"], "FT8");
        assert_eq!(v["slot"], 1_766_448_030.0);
        assert_eq!(v["stage"], "early");
        assert_eq!(v["decodes"][0]["msg"], "CQ K1ABC FN42");
        assert_eq!(v["decodes"][0]["snr"], -12);
        assert_eq!(v["decodes"][0]["freq"], 1234.0);
        assert_eq!(v["decodes"][0]["ap"], 0);
    };
    check(&read_json(&mut early));

    // A client connecting afterwards gets the same message straight after hello.
    let mut late = connect(&server);
    assert_eq!(read_json(&mut late)["type"], "hello");
    assert_eq!(read_json(&mut late)["type"], "state");
    check(&read_json(&mut late));
}

#[test]
fn logged_qsos_are_sent_live_and_replayed_to_late_clients() {
    use rustyft8_server::qso::QsoRecord;
    let server = WebServer::start("127.0.0.1:0").unwrap();
    let mut early = connect(&server);
    assert_eq!(read_json(&mut early)["type"], "hello");
    assert_eq!(read_json(&mut early)["type"], "state");
    wait_for_clients(&server, 1);
    let rec = |call: &str| QsoRecord {
        call: call.into(), grid: Some("FN42".into()), rpt_sent: Some("-07".into()), rpt_rcvd: Some("-12".into()),
        freq: 1234.0, my_grid: "DN70".into(), start: 1_766_448_030.0, end: 1_766_448_090.0,
    };
    server.send_logged(&rec("K1ABC"));
    server.send_logged(&rec("W1AW"));
    let live = read_json(&mut early);
    assert_eq!(live["type"], "logged");
    assert_eq!(live["call"], "K1ABC");
    assert_eq!(live["rpt_rcvd"], "-12");
    assert!(live.get("replay").is_none(), "a live QSO is not a replay: {live}");
    assert_eq!(read_json(&mut early)["call"], "W1AW");

    // A client connecting afterwards gets both, oldest first, marked as replays.
    let mut late = connect(&server);
    assert_eq!(read_json(&mut late)["type"], "hello");
    assert_eq!(read_json(&mut late)["type"], "state");
    for call in ["K1ABC", "W1AW"] {
        let m = read_json(&mut late);
        assert_eq!((m["type"].as_str(), m["call"].as_str(), m["replay"].as_bool()), (Some("logged"), Some(call), Some(true)));
        assert_eq!(m["grid"], "FN42");
    }
}

fn wait_for_clients(server: &WebServer, n: usize) {
    let t0 = Instant::now();
    while server.clients() < n {
        assert!(t0.elapsed() < Duration::from_secs(5), "clients never registered");
        std::thread::sleep(Duration::from_millis(10));
    }
}

#[test]
fn a_client_sets_the_frequencies_and_everyone_hears() {
    let server = WebServer::start("127.0.0.1:0").unwrap();
    let mut a = connect(&server);
    let mut b = connect(&server);
    for ws in [&mut a, &mut b] {
        assert_eq!(read_json(ws)["type"], "hello");
        let f = read_json(ws);
        assert_eq!(f["type"], "state");
        assert_eq!((f["rx"].as_u64(), f["tx"].as_u64()), (Some(1500), Some(1500)));
    }
    wait_for_clients(&server, 2);

    // Junk and unknown messages are ignored; the connection stays up.
    a.send(Message::text("not json")).unwrap();
    a.send(Message::text(r#"{"type":"launch_missiles"}"#)).unwrap();
    a.send(Message::text(r#"{"type":"set_freq","rx":1234.4}"#)).unwrap();
    for ws in [&mut a, &mut b] {
        let f = read_json(ws);
        assert_eq!(f["type"], "state");
        assert_eq!((f["rx"].as_u64(), f["tx"].as_u64()), (Some(1234), Some(1500)));
    }
    b.send(Message::text(r#"{"type":"set_freq","tx":99999}"#)).unwrap();
    for ws in [&mut a, &mut b] {
        let f = read_json(ws);
        assert_eq!((f["rx"].as_u64(), f["tx"].as_u64()), (Some(1234), Some(5000)), "clamped");
    }
    assert_eq!(server.freqs(), rustyft8_server::web::Freqs { rx: 1234, tx: 5000 });

    // The server side can set them too, and a new client starts from the current values.
    server.set_freqs(None, Some(800));
    assert_eq!(read_json(&mut a)["tx"], 800);
    let mut c = connect(&server);
    assert_eq!(read_json(&mut c)["type"], "hello");
    let f = read_json(&mut c);
    assert_eq!(f["type"], "state");
    assert_eq!((f["rx"].as_u64(), f["tx"].as_u64()), (Some(1234), Some(800)));
}
