// SPDX-FileCopyrightText: 2026 John Rudolf Lewis (N0YPR)
// SPDX-License-Identifier: GPL-3.0-or-later
//! The KiwiSDR client against a stand-in server that speaks the same wire format.
//!
//! This covers the whole path - WebSocket handshake, `MSG` rate negotiation, `SND` frame
//! decoding, resampling and chunking - without needing a live receiver. The frame layout it
//! asserts was taken from the reference client, `kiwiclient` (GPL-2.0-or-later).

#![cfg(feature = "kiwisdr")]

use rustyft8_server::audio::{AudioSource, KiwiConfig, KiwiSource};
use std::io::{Read, Write};
use std::net::TcpListener;

/// Wrap a payload in an unmasked binary WebSocket frame (servers do not mask).
fn frame(payload: &[u8]) -> Vec<u8> {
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

/// One `SND` frame: 3-byte tag, flags, seq (LE), s-meter (BE), then big-endian i16 samples.
fn snd_frame(seq: u32, samples: &[i16], compressed: bool) -> Vec<u8> {
    let mut body = b"SND".to_vec();
    body.push(if compressed { 0x10 } else { 0x00 });
    body.extend_from_slice(&seq.to_le_bytes());
    body.extend_from_slice(&1270u16.to_be_bytes());
    for s in samples {
        body.extend_from_slice(&s.to_be_bytes());
    }
    frame(&body)
}

/// A stand-in KiwiSDR: completes the handshake, announces its rates, then streams `nframes`
/// frames of a 1 kHz tone. Returns the port and the commands the client sent.
fn fake_kiwi(
    nframes: usize,
    rate: f64,
) -> (u16, std::sync::mpsc::Receiver<String>, std::thread::JoinHandle<()>) {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    let (tx, rx) = std::sync::mpsc::channel();
    let handle = std::thread::spawn(move || {
        let (mut conn, _) = listener.accept().unwrap();
        // Handshake.
        let mut req = Vec::new();
        let mut b = [0u8; 1];
        while !req.ends_with(b"\r\n\r\n") {
            if conn.read(&mut b).unwrap() == 0 {
                return;
            }
            req.push(b[0]);
        }
        let req = String::from_utf8_lossy(&req);
        assert!(req.starts_with("GET /"), "client must GET a path: {req}");
        assert!(req.contains("/SND"), "the audio stream path ends in /SND");
        assert!(req.contains("Upgrade: websocket"), "must request an upgrade");
        conn.write_all(
            b"HTTP/1.1 101 Switching Protocols\r\nUpgrade: websocket\r\n\
              Connection: Upgrade\r\nSec-WebSocket-Accept: x\r\n\r\n",
        )
        .unwrap();

        // Announce rates; the client replies with its setup commands.
        conn.write_all(&frame(b"MSG audio_rate=12000")).unwrap();
        conn.write_all(&frame(format!("MSG sample_rate={rate}").as_bytes())).unwrap();

        // Stream a 1 kHz tone, and collect whatever the client sends back.
        let mut reader = conn.try_clone().unwrap();
        std::thread::spawn(move || {
            let mut buf = [0u8; 4096];
            while let Ok(n) = reader.read(&mut buf) {
                if n == 0 {
                    break;
                }
                // Unmask client frames to recover the text commands.
                let mut i = 0;
                while i + 6 <= n {
                    let len = (buf[i + 1] & 0x7f) as usize;
                    let mask = &buf[i + 2..i + 6];
                    let start = i + 6;
                    if start + len > n {
                        break;
                    }
                    let text: String = (0..len)
                        .map(|k| (buf[start + k] ^ mask[k % 4]) as char)
                        .collect();
                    let _ = tx.send(text);
                    i = start + len;
                }
            }
        });

        for seq in 0..nframes {
            let samples: Vec<i16> = (0..512)
                .map(|i| {
                    let t = (seq * 512 + i) as f64;
                    (8000.0 * (2.0 * std::f64::consts::PI * 1000.0 * t / 12000.0).sin()) as i16
                })
                .collect();
            if conn.write_all(&snd_frame(seq as u32, &samples, false)).is_err() {
                return;
            }
            std::thread::sleep(std::time::Duration::from_millis(2));
        }
        std::thread::sleep(std::time::Duration::from_millis(300));
    });
    (port, rx, handle)
}

#[test]
fn decodes_a_stream_and_sends_the_right_commands() {
    let (port, commands, _h) = fake_kiwi(40, 12001.5);
    let mut src = KiwiSource::connect(KiwiConfig {
        host: "127.0.0.1".into(),
        port,
        freq_khz: 7074.0,
        user: "rustyft8-test".into(),
        ..Default::default()
    })
    .expect("connect");

    let mut samples = Vec::new();
    let mut chunks = 0;
    while samples.len() < 12_000 {
        match src.next_chunk() {
            Ok(Some(c)) => {
                if !c.samples.is_empty() {
                    chunks += 1;
                    samples.extend(c.samples);
                }
            }
            Ok(None) | Err(_) => break,
        }
    }

    assert!(chunks > 5, "expected several chunks, got {chunks}");
    assert!(samples.len() > 10_000, "expected ~1.7 s of audio, got {}", samples.len());
    // The tone was generated at amplitude 8000; resampling should preserve it closely.
    let peak = samples.iter().fold(0f32, |m, s| m.max(s.abs()));
    assert!((peak - 8000.0).abs() < 400.0, "peak {peak}, expected about 8000");
    // The receiver's rate is reported and differs from 12 kHz, so resampling really ran.
    assert_eq!(src.sample_rate().map(|r| r.round()), Some(12002.0));

    // Check the commands the client sent during setup.
    let sent: Vec<String> = commands.try_iter().collect();
    let joined = sent.join("\n");
    assert!(joined.contains("SET auth t=kiwi"), "must authenticate: {sent:?}");
    assert!(joined.contains("SET AR OK in=12000"), "must acknowledge the audio rate: {sent:?}");
    assert!(joined.contains("SET compression=0"), "we require uncompressed audio: {sent:?}");
    assert!(
        joined.contains("SET mod=usb low_cut=0 high_cut=3000 freq=7074.000"),
        "must tune as configured: {sent:?}"
    );
}

/// Timestamps must come from a sample count, so they stay exactly contiguous.
#[test]
fn chunk_timestamps_are_contiguous() {
    let (port, _c, _h) = fake_kiwi(30, 12000.0);
    let mut src = KiwiSource::connect(KiwiConfig {
        host: "127.0.0.1".into(),
        port,
        ..Default::default()
    })
    .expect("connect");

    let mut times = Vec::new();
    let mut total = 0usize;
    while times.len() < 5 {
        match src.next_chunk() {
            Ok(Some(c)) if !c.samples.is_empty() => {
                times.push((c.time, total));
                total += c.samples.len();
            }
            Ok(Some(_)) => {}
            Ok(None) | Err(_) => break,
        }
    }
    assert!(times.len() >= 3, "expected several chunks");
    let t0 = times[0].0;
    for (t, offset) in &times {
        let want = t0 + *offset as f64 / 12_000.0;
        assert!((t - want).abs() < 1e-9, "timestamp {t} should be {want}");
    }
}
