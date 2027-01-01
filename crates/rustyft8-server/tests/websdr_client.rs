// SPDX-FileCopyrightText: 2026 John Rudolf Lewis (N0YPR)
// SPDX-License-Identifier: GPL-3.0-or-later
//! The WebSDR client against a stand-in server: the real band list over HTTP, then a recorded
//! stream over the websocket. Checks what the client asks for (the band, the tuning message,
//! the Origin, no name) and that 12 kHz audio comes out, timestamped as it arrives.
#![cfg(feature = "websdr")]

use rustyft8_server::audio::websdr::{WebSdrConfig, WebSdrSource};
use rustyft8_server::audio::AudioSource;
use std::io::{Read, Write};
use std::net::{TcpListener, TcpStream};
use std::sync::mpsc;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

const BANDS: &str = include_str!("data/websdr_bandinfo.js");

fn recorded() -> Vec<Vec<u8>> {
    let data = std::fs::read(concat!(env!("CARGO_MANIFEST_DIR"), "/tests/data/websdr_20m_ft8.bin")).unwrap();
    let (mut out, mut i) = (Vec::new(), 0);
    while i + 12 <= data.len() {
        let n = u32::from_le_bytes(data[i..i + 4].try_into().unwrap()) as usize;
        out.push(data[i + 12..i + 12 + n].to_vec());
        i += 12 + n;
    }
    out
}

fn binary(payload: &[u8]) -> Vec<u8> {
    let mut f = vec![0x82u8];
    match payload.len() {
        n if n < 126 => f.push(n as u8),
        n if n < 65536 => {
            f.push(126);
            f.extend_from_slice(&(n as u16).to_be_bytes());
        }
        n => {
            f.push(127);
            f.extend_from_slice(&(n as u64).to_be_bytes());
        }
    }
    f.extend_from_slice(payload);
    f
}

fn head(conn: &mut TcpStream) -> String {
    let (mut req, mut b) = (Vec::new(), [0u8; 1]);
    while !req.ends_with(b"\r\n\r\n") {
        if conn.read(&mut b).unwrap_or(0) == 0 {
            break;
        }
        req.push(b[0]);
    }
    String::from_utf8_lossy(&req).into_owned()
}

/// The client's text frame (masked), unmasked.
fn read_text(conn: &mut TcpStream) -> String {
    let mut h = [0u8; 2];
    conn.read_exact(&mut h).unwrap();
    assert_eq!(h[0], 0x81, "a text frame");
    let len = (h[1] & 0x7f) as usize;
    assert!(len < 126);
    let mut mask = [0u8; 4];
    conn.read_exact(&mut mask).unwrap();
    let mut p = vec![0u8; len];
    conn.read_exact(&mut p).unwrap();
    p.iter().enumerate().map(|(i, b)| (b ^ mask[i % 4]) as char).collect()
}

/// A fake WebSDR: answers the band list, then streams the recording at 20 frames a second.
/// Sends back what the client asked for: the HTTP path, the upgrade request, the tuning text.
fn fake_websdr() -> (u16, mpsc::Receiver<String>) {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    let (tx, rx) = mpsc::channel();
    std::thread::spawn(move || {
        for conn in listener.incoming() {
            let mut conn = conn.unwrap();
            let req = head(&mut conn);
            let _ = tx.send(req.clone());
            if req.starts_with("GET /tmp/bandinfo.js") {
                let body = BANDS.as_bytes();
                write!(conn, "HTTP/1.1 200 OK\r\nContent-Type: application/javascript\r\nContent-Length: {}\r\n\r\n", body.len()).unwrap();
                conn.write_all(body).unwrap();
                continue;
            }
            conn.write_all(b"HTTP/1.1 101 Switching Protocols\r\nUpgrade: websocket\r\nConnection: Upgrade\r\nSec-WebSocket-Accept: x\r\n\r\n").unwrap();
            let _ = tx.send(read_text(&mut conn));
            for f in recorded().iter().take(200) {
                if conn.write_all(&binary(f)).is_err() {
                    return;
                }
                std::thread::sleep(Duration::from_millis(50));
            }
            return; // then the connection closes
        }
    });
    (port, rx)
}

#[test]
fn finds_the_band_tunes_and_gives_12k_audio_timestamped_on_arrival() {
    let (port, asked) = fake_websdr();
    let mut src = WebSdrSource::connect(WebSdrConfig { host: "127.0.0.1".into(), port, freq_khz: 14074.0 }).unwrap();
    let get = asked.recv_timeout(Duration::from_secs(5)).unwrap();
    assert!(get.starts_with("GET /tmp/bandinfo.js HTTP/1."), "{get}");
    let upgrade = asked.recv_timeout(Duration::from_secs(5)).unwrap();
    assert!(upgrade.starts_with("GET /~~stream?v=11 HTTP/1.1"), "{upgrade}");
    assert!(upgrade.contains(&format!("Origin: http://127.0.0.1:{port}")), "as a browser would: {upgrade}");
    let tune = asked.recv_timeout(Duration::from_secs(5)).unwrap();
    assert_eq!(tune, "GET /~~param?f=14074&band=1&lo=0.1&hi=3.5&mode=0&name=", "20M is band 1; no name sent");

    let now = || SystemTime::now().duration_since(UNIX_EPOCH).unwrap().as_secs_f64();
    let mut got = 0usize;
    let mut last: Option<f64> = None;
    while got < 12_000 * 3 {
        let c = src.next_chunk().unwrap().expect("audio");
        assert_eq!(c.samples.len(), 1200);
        assert!((c.time - now()).abs() < 2.0, "stamped near when it arrived: {:.2} s off", c.time - now());
        if let Some(t) = last {
            assert!((c.time - t - 0.1f64).abs() < 0.03, "chunks follow on: {:.3}", c.time - t);
        }
        last = Some(c.time);
        got += c.samples.len();
    }
    assert!(src.describe().contains("20M 14074.000 kHz USB at 8000 Hz -> 12 kHz"), "{}", src.describe());
}

#[test]
fn a_frequency_it_does_not_cover_says_what_it_does() {
    let (port, _asked) = fake_websdr();
    let Err(e) = WebSdrSource::connect(WebSdrConfig { host: "127.0.0.1".into(), port, freq_khz: 7074.0 }) else { panic!("connected") };
    let e = e.to_string();
    assert!(e.contains("7074") && e.contains("20M 13766-14534"), "{e}");
}

#[test]
fn something_that_is_not_a_websdr_is_an_error() {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    std::thread::spawn(move || {
        let (mut c, _) = listener.accept().unwrap();
        head(&mut c);
        c.write_all(b"HTTP/1.1 404 Not Found\r\nContent-Length: 0\r\n\r\n").unwrap();
    });
    let Err(e) = WebSdrSource::connect(WebSdrConfig { host: "127.0.0.1".into(), port, freq_khz: 14074.0 }) else { panic!("connected") };
    assert!(e.to_string().contains("404"), "{e}");
}
