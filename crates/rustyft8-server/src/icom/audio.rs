// SPDX-FileCopyrightText: 2026 John Rudolf Lewis (N0YPR)
// SPDX-License-Identifier: GPL-3.0-or-later
//! The radio's audio, both ways, over its audio link: 48 kHz 16-bit mono, which the decoder and
//! transmitter's 12 kHz goes to and from by a factor of four.

use super::link::Link;
use super::{wire, Session};
use crate::audio::{AudioChunk, AudioError, AudioSink, AudioSource, Resampler};
use std::collections::VecDeque;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{Receiver, RecvTimeoutError};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

const RATE: f64 = wire::SAMPLE_RATE as f64;
/// Chunks handed to the decoder: 100 ms.
const CHUNK: usize = 1200;
/// No audio for this long is an error (the radio sends continuously while receiving).
const SILENT_FOR: Duration = Duration::from_secs(3);
/// How often the timing is checked against the arrival of packets.
const RETIME_EVERY: f64 = 5.0;

fn now() -> f64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_secs_f64()).unwrap_or(0.0)
}

/// Received audio for the decoder.
///
/// Chunks are timed by counting samples from the first packet, as the sound card is, so network
/// jitter does not move the slots. A packet lost for good (or the radio's clock running a little
/// fast or slow) would make the count drift, so every few seconds the count is checked against
/// the least-delayed packet in that time and corrected.
pub struct IcomAudioSource {
    rx: Receiver<Vec<u8>>,
    resampler: Resampler,
    pending: Vec<f32>,
    timing: Timing,
    name: String,
    _session: Arc<Session>,
}

impl IcomAudioSource {
    pub(super) fn new(rx: Receiver<Vec<u8>>, name: String, session: Arc<Session>) -> Self {
        IcomAudioSource { rx, resampler: Resampler::new(RATE, 12_000.0), pending: Vec::new(), timing: Timing::default(), name, _session: session }
    }
}

impl AudioSource for IcomAudioSource {
    fn next_chunk(&mut self) -> Result<Option<AudioChunk>, AudioError> {
        while self.pending.len() < CHUNK {
            let p = match self.rx.recv_timeout(SILENT_FOR) {
                Ok(p) => p,
                Err(RecvTimeoutError::Timeout) => return Err(AudioError::Stream(format!("no audio from the {} for {} s", self.name, SILENT_FOR.as_secs()))),
                Err(RecvTimeoutError::Disconnected) => return Err(AudioError::Stream(format!("the {}'s audio link closed", self.name))),
            };
            let Some(pcm) = wire::parse_audio(&p) else { continue };
            let samples: Vec<f32> = pcm.chunks_exact(2).map(|b| i16::from_le_bytes([b[0], b[1]]) as f32).collect();
            let arrived = now();
            self.timing.arrived(arrived, samples.len() as f64 / RATE);
            self.pending.extend(self.resampler.push(&samples));
        }
        let rest = self.pending.split_off(CHUNK);
        let samples = std::mem::replace(&mut self.pending, rest);
        let time = self.timing.take(samples.len());
        Ok(Some(AudioChunk { samples, time }))
    }

    fn describe(&self) -> String {
        format!("{} over the network", self.name)
    }
}

/// When the audio was heard, from a sample count corrected now and then by packet arrivals.
#[derive(Default)]
struct Timing {
    /// System time of the first sample handed out.
    epoch: Option<f64>,
    /// Seconds of 48 kHz audio received so far.
    received: f64,
    /// 12 kHz samples handed out so far.
    emitted: u64,
    /// Smallest (arrival - count) seen since `window`, i.e. the least-delayed packet.
    least_late: f64,
    window: f64,
}

impl Timing {
    /// A packet of `secs` of audio arrived at system time `at`.
    fn arrived(&mut self, at: f64, secs: f64) {
        let epoch = *self.epoch.get_or_insert(at - secs);
        self.received += secs;
        let late = at - (epoch + self.received);
        if self.window == 0.0 {
            self.window = at;
            self.least_late = late;
        }
        self.least_late = self.least_late.min(late);
        if at - self.window >= RETIME_EVERY {
            if self.least_late.abs() > 0.02 {
                self.epoch = Some(epoch + self.least_late);
            }
            self.window = at;
            self.least_late = f64::INFINITY;
        }
    }

    /// The time of the next `n` samples handed out.
    fn take(&mut self, n: usize) -> f64 {
        let t = self.epoch.unwrap_or_else(now) + self.emitted as f64 / 12_000.0;
        self.emitted += n as u64;
        t
    }
}

/// Transmit audio to the radio.
///
/// A thread sends 20 ms frames in real time while there is audio queued. The radio holds
/// [`latency`](Self::latency) of it before it goes out, so the transmitter has to start that much
/// early to be on time (see [`TxConfig::audio_offset`](crate::tx::TxConfig::audio_offset)).
pub struct IcomAudioSink {
    shared: Arc<SinkShared>,
    name: String,
    latency: Duration,
    _session: Arc<Session>,
}

struct SinkShared {
    queue: Mutex<VecDeque<u8>>,
    /// When the last frame went out, for `is_playing`.
    last_sent: Mutex<Option<Instant>>,
    stopped: AtomicBool,
}

impl IcomAudioSink {
    pub(super) fn new(link: Link, name: String, latency: Duration, session: Arc<Session>) -> Self {
        let shared = Arc::new(SinkShared { queue: Mutex::new(VecDeque::new()), last_sent: Mutex::new(None), stopped: AtomicBool::new(false) });
        let s = shared.clone();
        std::thread::Builder::new().name("icom-audio-tx".into()).spawn(move || send_frames(link, s)).expect("spawn audio sender");
        IcomAudioSink { shared, name, latency, _session: session }
    }

    /// How long the radio holds transmit audio before it goes out.
    pub fn latency(&self) -> Duration {
        self.latency
    }
}

/// 12 kHz audio at +-1.0 as the radio wants it: 48 kHz, 16-bit little-endian.
fn to_pcm(samples: &[f32]) -> Vec<u8> {
    let mut r = Resampler::new(12_000.0, RATE);
    let mut up = r.push(samples);
    up.extend(r.flush());
    up.iter().flat_map(|&v| ((v.clamp(-1.0, 1.0) * 32767.0).round() as i16).to_le_bytes()).collect()
}

fn send_frames(link: Link, s: Arc<SinkShared>) {
    let frame = Duration::from_millis(20);
    let mut due: Option<Instant> = None;
    let mut audio_seq: u16 = 0;
    while !link.is_closed() && !s.stopped.load(Ordering::SeqCst) {
        let now = Instant::now();
        let next = {
            let mut q = s.queue.lock().unwrap();
            if q.is_empty() {
                due = None;
                None
            } else if due.is_none_or(|d| now >= d) {
                let n = q.len().min(wire::AUDIO_FRAME);
                let mut pcm: Vec<u8> = q.drain(..n).collect();
                pcm.resize(wire::AUDIO_FRAME, 0);
                Some(pcm)
            } else {
                None
            }
        };
        match next {
            Some(pcm) => {
                let mut at = 0;
                for len in wire::AUDIO_PARTS {
                    let part = &pcm[at..at + len];
                    let seq = audio_seq;
                    let _ = link.send_data(|ids| wire::audio(ids, seq, part));
                    audio_seq = audio_seq.wrapping_add(1);
                    at += len;
                }
                *s.last_sent.lock().unwrap() = Some(now);
                // Keep to an even 20 ms a frame however late this one was sent.
                due = Some(due.unwrap_or(now) + frame);
            }
            None => std::thread::sleep(Duration::from_millis(2)),
        }
    }
}

impl AudioSink for IcomAudioSink {
    fn play(&mut self, samples: Vec<f32>, _time: f64) -> Result<(), AudioError> {
        let pcm = to_pcm(&samples);
        let mut q = self.shared.queue.lock().unwrap();
        q.clear();
        q.extend(pcm);
        Ok(())
    }

    fn stop(&mut self) {
        self.shared.queue.lock().unwrap().clear();
    }

    fn is_playing(&self) -> bool {
        !self.shared.queue.lock().unwrap().is_empty()
            || self.shared.last_sent.lock().unwrap().is_some_and(|t| t.elapsed() < self.latency + Duration::from_millis(40))
    }

    fn describe(&self) -> String {
        format!("{} over the network", self.name)
    }
}

impl Drop for IcomAudioSink {
    fn drop(&mut self) {
        self.shared.stopped.store(true, Ordering::SeqCst);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn timing_counts_samples_and_ignores_jitter() {
        let mut t = Timing::default();
        let start = 1000.0;
        // 10 ms packets, arriving up to 30 ms late in a pattern.
        for i in 0..200 {
            let late = [0.0, 0.03, 0.01, 0.02][i % 4];
            t.arrived(start + (i + 1) as f64 * 0.01 + late, 0.01);
        }
        assert!((t.take(1200) - start).abs() < 1e-9, "the first sample is when the first packet began");
        assert!((t.take(1200) - (start + 0.1)).abs() < 1e-9, "then by count");
    }

    #[test]
    fn timing_catches_up_after_lost_packets() {
        let mut t = Timing::default();
        let start = 1000.0;
        let mut at = start;
        for i in 0..1200 {
            at += 0.01;
            if i == 300 {
                at += 0.2; // 200 ms of audio lost for good: arrivals run ahead of the count
            }
            t.arrived(at, 0.01);
        }
        let first = t.take(CHUNK);
        assert!((first - (start + 0.2)).abs() < 0.005, "re-anchored by the lost time: {}", first - start);
    }

    #[test]
    fn transmit_audio_is_48k_16_bit() {
        let pcm = to_pcm(&vec![0.5f32; 1200]);
        assert!((9600..9700).contains(&pcm.len()), "four times the samples, two bytes each (and the resampler's tail): {}", pcm.len());
        let mid = i16::from_le_bytes([pcm[4000], pcm[4001]]);
        assert!((mid - 16384).abs() < 50, "{mid}");
        let loud = to_pcm(&vec![2.0f32; 1200]);
        assert_eq!(i16::from_le_bytes([loud[4000], loud[4001]]), 32767, "too loud is clipped, not wrapped");
    }
}
