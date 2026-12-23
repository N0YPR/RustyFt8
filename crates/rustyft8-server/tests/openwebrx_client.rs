// SPDX-FileCopyrightText: 2026 John Rudolf Lewis (N0YPR)
// SPDX-License-Identifier: GPL-3.0-or-later
//! The OpenWebRX client against a stand-in server speaking the same protocol.
//!
//! The live path is verified separately against a real receiver (see the crate README); this
//! covers handshake, config handling, tuning arithmetic, ADPCM audio and chunking without
//! depending on a third party being up.

#![cfg(feature = "openwebrx")]

use rustyft8_server::audio::{AudioSource, OpenWebRxConfig, OpenWebRxSource};
use std::io::{Read, Write};
use std::net::TcpListener;

fn frame(payload: &[u8], opcode: u8) -> Vec<u8> {
    let mut f = vec![0x80 | opcode];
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

/// A stand-in OpenWebRX server: handshake, config, then uncompressed audio frames.
/// Returns the port and a receiver for the text commands the client sent.
fn fake_owrx(center_hz: i64) -> (u16, std::sync::mpsc::Receiver<String>) {
    fake_owrx_with(center_hz, None, None)
}

/// As [`fake_owrx`], optionally reporting the profile's bandwidth (`samp_rate`), and
/// optionally switching to a profile with another centre after 20 audio frames, as happens
/// when another user of the receiver changes band.
fn fake_owrx_with(
    center_hz: i64,
    samp_rate: Option<i64>,
    switch_to: Option<i64>,
) -> (u16, std::sync::mpsc::Receiver<String>) {
    let config = move |center: i64| match samp_rate {
        Some(r) => format!(
            r#"{{"type":"config","value":{{"center_freq":{center},"samp_rate":{r},"audio_compression":"none","start_mod":"usb"}}}}"#
        ),
        None => format!(
            r#"{{"type":"config","value":{{"center_freq":{center},"audio_compression":"none","start_mod":"usb"}}}}"#
        ),
    };
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    let (tx, rx) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        let (mut conn, _) = listener.accept().unwrap();
        let mut req = Vec::new();
        let mut b = [0u8; 1];
        while !req.ends_with(b"\r\n\r\n") {
            if conn.read(&mut b).unwrap() == 0 {
                return;
            }
            req.push(b[0]);
        }
        assert!(
            String::from_utf8_lossy(&req).contains("GET /ws/"),
            "the OpenWebRX audio socket lives at /ws/"
        );
        conn.write_all(
            b"HTTP/1.1 101 Switching Protocols\r\nUpgrade: websocket\r\n\
              Connection: Upgrade\r\nSec-WebSocket-Accept: x\r\n\r\n",
        )
        .unwrap();

        // Collect the client's commands.
        let mut reader = conn.try_clone().unwrap();
        std::thread::spawn(move || {
            let mut buf = [0u8; 4096];
            while let Ok(n) = reader.read(&mut buf) {
                if n == 0 {
                    break;
                }
                let mut i = 0;
                while i + 6 <= n {
                    let len = (buf[i + 1] & 0x7f) as usize;
                    let mask = &buf[i + 2..i + 6];
                    let start = i + 6;
                    if start + len > n {
                        break;
                    }
                    let text: String =
                        (0..len).map(|k| (buf[start + k] ^ mask[k % 4]) as char).collect();
                    let _ = tx.send(text);
                    i = start + len;
                }
            }
        });

        // Handshake reply, then config announcing uncompressed audio and the profile centre.
        conn.write_all(&frame(b"CLIENT DE SERVER server=openwebrx version=1.2.106", 0x1)).unwrap();
        std::thread::sleep(std::time::Duration::from_millis(50));
        conn.write_all(&frame(config(center_hz).as_bytes(), 0x1)).unwrap();

        // Audio: opcode 0x02 then little-endian i16 samples of a 1 kHz tone.
        for seq in 0..60 {
            if seq == 20 {
                if let Some(c) = switch_to {
                    if conn.write_all(&frame(config(c).as_bytes(), 0x1)).is_err() {
                        return;
                    }
                }
            }
            let mut body = vec![0x02u8];
            for i in 0..512 {
                let t = (seq * 512 + i) as f64;
                let s = (8000.0 * (2.0 * std::f64::consts::PI * 1000.0 * t / 12000.0).sin()) as i16;
                body.extend_from_slice(&s.to_le_bytes());
            }
            if conn.write_all(&frame(&body, 0x2)).is_err() {
                return;
            }
            std::thread::sleep(std::time::Duration::from_millis(2));
        }
        std::thread::sleep(std::time::Duration::from_millis(300));
    });
    (port, rx)
}

#[test]
fn decodes_audio_and_tunes_by_offset() {
    // A 40 m profile centred at 7100 kHz; asking for 7074 kHz means an offset of -26000 Hz.
    let (port, commands) = fake_owrx(7_100_000);
    let mut src = OpenWebRxSource::connect(OpenWebRxConfig {
        host: "127.0.0.1".into(),
        port,
        freq_khz: 7074.0,
        ..Default::default()
    })
    .expect("connect");
    assert_eq!(src.server_version(), "1.2.106");

    let mut samples = Vec::new();
    while samples.len() < 12_000 {
        match src.next_chunk() {
            Ok(Some(c)) => samples.extend(c.samples),
            Ok(None) | Err(_) => break,
        }
    }
    assert!(samples.len() >= 12_000, "expected 1 s of audio, got {}", samples.len());
    let peak = samples.iter().fold(0f32, |m, s| m.max(s.abs()));
    assert!((peak - 8000.0).abs() < 100.0, "peak {peak}, expected about 8000");
    assert_eq!(src.center_hz(), Some(7_100_000.0));

    let sent: Vec<String> = commands.try_iter().collect();
    let joined = sent.join("\n");
    assert!(
        joined.contains(r#""output_rate":12000"#),
        "must request 12 kHz audio: {sent:?}"
    );
    assert!(joined.contains(r#""action":"start""#), "must start the DSP: {sent:?}");
    assert!(
        joined.contains(r#""offset_freq":-26000"#),
        "7074 kHz on a 7100 kHz profile is a -26000 Hz offset: {sent:?}"
    );
    assert!(joined.contains(r#""mod":"usb""#), "must set the modulation: {sent:?}");
}

#[test]
fn chunk_timestamps_are_contiguous() {
    let (port, _c) = fake_owrx(7_100_000);
    let mut src = OpenWebRxSource::connect(OpenWebRxConfig {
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
    assert!(times.len() >= 3);
    let t0 = times[0].0;
    for (t, offset) in &times {
        let want = t0 + *offset as f64 / 12_000.0;
        assert!((t - want).abs() < 1e-9, "timestamp {t} should be {want}");
    }
}

/// Read the stand-in's audio (60 frames of 512 samples; a band switch comes after 20) and
/// return the first error. Stops once the audio is all in: the stand-in keeps the socket open
/// afterwards, so reading on would only wait for timeouts.
fn run_until_error(src: &mut OpenWebRxSource) -> Option<String> {
    let mut got = 0;
    while got < 50 * 512 {
        match src.next_chunk() {
            Ok(Some(c)) => got += c.samples.len(),
            Ok(None) => return None,
            Err(e) => return Some(e.to_string()),
        }
    }
    None
}

#[test]
fn a_profile_that_does_not_cover_the_frequency_is_an_error() {
    // The receiver is on its 20 m profile (13925-14425 kHz) but 40 m FT8 was asked for.
    let (port, commands) = fake_owrx_with(14_175_000, Some(500_000), None);
    let mut src = OpenWebRxSource::connect(OpenWebRxConfig {
        host: "127.0.0.1".into(),
        port,
        freq_khz: 7074.0,
        ..Default::default()
    })
    .expect("connect");
    let err = run_until_error(&mut src).expect("an error, not silence");
    assert!(err.contains("13925.0-14425.0 kHz") && err.contains("7074.0 kHz"), "{err}");
    let sent = commands.try_iter().collect::<Vec<_>>().join("\n");
    assert!(!sent.contains("offset_freq"), "must not tune outside the profile: {sent}");
}

#[test]
fn a_frequency_inside_the_profile_tunes_normally() {
    let (port, commands) = fake_owrx_with(14_175_000, Some(500_000), None);
    let mut src = OpenWebRxSource::connect(OpenWebRxConfig {
        host: "127.0.0.1".into(),
        port,
        freq_khz: 14074.0,
        ..Default::default()
    })
    .expect("connect");
    let mut n = 0;
    while n < 12_000 {
        match src.next_chunk() {
            Ok(Some(c)) => n += c.samples.len(),
            other => panic!("expected audio, got {other:?}"),
        }
    }
    assert_eq!(src.profile_bandwidth_hz(), Some(500_000.0));
    let sent = commands.try_iter().collect::<Vec<_>>().join("\n");
    assert!(sent.contains(r#""offset_freq":-101000"#), "14074 on a 14175 kHz profile: {sent}");
}

#[test]
fn switching_band_mid_stream_is_reported() {
    // Starts on 40 m; another user then moves the receiver to 20 m.
    let (port, _c) = fake_owrx_with(7_100_000, Some(500_000), Some(14_175_000));
    let mut src = OpenWebRxSource::connect(OpenWebRxConfig {
        host: "127.0.0.1".into(),
        port,
        freq_khz: 7074.0,
        ..Default::default()
    })
    .expect("connect");
    let err = run_until_error(&mut src).expect("the switch must be reported");
    assert!(err.contains("someone may have switched it"), "{err}");
}

#[test]
fn switching_to_another_profile_that_still_covers_it_retunes() {
    // Two profiles that both cover 7074 kHz, with different centres: the offset must follow.
    let (port, commands) = fake_owrx_with(7_100_000, Some(500_000), Some(7_150_000));
    let mut src = OpenWebRxSource::connect(OpenWebRxConfig {
        host: "127.0.0.1".into(),
        port,
        freq_khz: 7074.0,
        ..Default::default()
    })
    .expect("connect");
    assert!(run_until_error(&mut src).is_none(), "still covered: no error");
    let sent = commands.try_iter().collect::<Vec<_>>().join("\n");
    assert!(sent.contains(r#""offset_freq":-26000"#), "first tuning: {sent}");
    assert!(sent.contains(r#""offset_freq":-76000"#), "re-tuned for the new centre: {sent}");
}
