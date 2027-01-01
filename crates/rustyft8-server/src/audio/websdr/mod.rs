// SPDX-FileCopyrightText: 2026 John Rudolf Lewis (N0YPR)
// SPDX-License-Identifier: GPL-3.0-or-later
//! Audio from a WebSDR (PA3FWM's WebSDR software) over the network: the most common public web
//! receiver, with many around the world.
//!
//! # How it works
//!
//! * The bands come from `http://host:port/tmp/bandinfo.js` ([`bands`]); the one holding the
//!   dial and the FT8 passband is chosen.
//! * A websocket to `ws://host:port/~~stream?v=11`, with the `Origin` a browser would send.
//! * One text frame tunes it: `GET /~~param?f=<dial kHz>&band=<n>&lo=0.1&hi=3.5&mode=0&name=`
//!   (USB, 100-3500 Hz). No name is sent.
//! * Binary frames carry the audio, usually 8000 Hz, compressed ([`codec`]). It is resampled
//!   to 12 kHz, and timestamped by [`ArrivalClock`] (a WebSDR's true rate can be a little off
//!   its nominal one).
//!
//! A dropped connection ends the stream; the server reconnects.

pub mod bands;
pub mod codec;

use super::arrival::ArrivalClock;
use super::ws::WebSocket;
use super::{AudioChunk, AudioError, AudioSource, Resampler};
use codec::{Decoder, Event};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

/// The usual port of a WebSDR.
pub const DEFAULT_PORT: u16 = 8901;
/// The passband above the dial, kHz: all of the FT8 sub-band.
pub const PASSBAND_KHZ: (f64, f64) = (0.1, 3.5);
/// No audio for this long ends the stream.
const SILENT_FOR: Duration = Duration::from_secs(10);
const CHUNK: usize = 1200;

/// Which WebSDR, and where to tune it.
#[derive(Clone, Debug, PartialEq)]
pub struct WebSdrConfig {
    pub host: String,
    pub port: u16,
    /// The dial (USB carrier), kHz.
    pub freq_khz: f64,
}

/// A WebSDR's audio.
pub struct WebSdrSource {
    ws: WebSocket,
    dec: Decoder,
    resampler: Option<Resampler>,
    rate: u32,
    pending: Vec<f32>,
    clock: ArrivalClock,
    heard: Instant,
    config: WebSdrConfig,
    band: bands::Band,
}

fn now() -> f64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_secs_f64()).unwrap_or(0.0)
}

/// The tuning message for `dial_khz` on band `band`.
pub fn tune_message(dial_khz: f64, band: usize) -> String {
    format!("GET /~~param?f={dial_khz}&band={band}&lo={}&hi={}&mode=0&name=", PASSBAND_KHZ.0, PASSBAND_KHZ.1)
}

impl WebSdrSource {
    /// Find the band, connect and tune.
    pub fn connect(config: WebSdrConfig) -> Result<Self, AudioError> {
        let (host, port) = (config.host.as_str(), config.port);
        let list = bands::parse(&bands::http_get(host, port, "/tmp/bandinfo.js")?);
        if list.is_empty() {
            return Err(AudioError::Open(format!("{host}:{port}: no bands in its bandinfo.js (is this a WebSDR?)")));
        }
        let band = bands::band_for(&list, config.freq_khz, PASSBAND_KHZ.1).map_err(AudioError::Open)?.clone();
        let origin = format!("http://{host}:{port}");
        let mut ws = WebSocket::connect(host, port, "/~~stream?v=11", &[("Origin", origin.as_str())])?;
        ws.send_text(&tune_message(config.freq_khz, band.index))?;
        Ok(WebSdrSource {
            ws,
            dec: Decoder::new(),
            resampler: None,
            rate: 0,
            pending: Vec::new(),
            clock: ArrivalClock::default(),
            heard: Instant::now(),
            config,
            band,
        })
    }

    fn on_frame(&mut self, frame: &[u8]) {
        let arrived = now();
        for e in self.dec.push(frame) {
            match e {
                Event::Rate(r) if r > 0 && r != self.rate => {
                    self.rate = r;
                    self.resampler = Some(Resampler::new(r as f64, 12_000.0));
                }
                Event::Samples(s) if self.rate > 0 => {
                    self.heard = Instant::now();
                    self.clock.arrived(arrived, s.len() as f64 / self.rate as f64);
                    let x: Vec<f32> = s.iter().map(|&v| v as f32).collect();
                    if let Some(r) = self.resampler.as_mut() {
                        self.pending.extend(r.push(&x));
                    }
                }
                _ => {}
            }
        }
    }
}

impl AudioSource for WebSdrSource {
    fn next_chunk(&mut self) -> Result<Option<AudioChunk>, AudioError> {
        loop {
            if self.pending.len() >= CHUNK {
                let rest = self.pending.split_off(CHUNK);
                let samples = std::mem::replace(&mut self.pending, rest);
                let time = self.clock.take(samples.len());
                return Ok(Some(AudioChunk { samples, time }));
            }
            if self.heard.elapsed() > SILENT_FOR {
                return Err(AudioError::Stream(format!("no audio from the WebSDR for {} s", SILENT_FOR.as_secs())));
            }
            match self.ws.read_frame()? {
                None => return Ok(None),
                Some(f) if f.is_empty() => {}
                Some(f) => self.on_frame(&f),
            }
        }
    }

    fn describe(&self) -> String {
        format!(
            "WebSDR {}:{} {} {:.3} kHz USB{}",
            self.config.host,
            self.config.port,
            self.band.name,
            self.config.freq_khz,
            if self.rate > 0 { format!(" at {} Hz -> 12 kHz", self.rate) } else { String::new() }
        )
    }
}
