// SPDX-FileCopyrightText: 2026 John Rudolf Lewis (N0YPR)
// SPDX-License-Identifier: GPL-3.0-or-later
//! Continuous-audio front end: feed it audio chunks with UTC timestamps and it cuts them into
//! 15 s FT8 slots, runs the WSJT-X early decode at ~11.8 s into each slot and the final decode
//! at ~14.4 s, and reports the results as [`SlotEvent`]s.
//!
//! ```no_run
//! use rustyft8::stream::{StreamDecoder, Stage};
//! use rustyft8::Params;
//! let mut sd = StreamDecoder::new(Params::default());
//! # let (chunk, unix_time_of_first_sample) = (vec![0f32; 1024], 0.0);
//! for ev in sd.push(&chunk, unix_time_of_first_sample) {
//!     println!("{:?} slot {} : {} decodes", ev.stage, ev.slot_start, ev.decodes.len());
//! }
//! ```

use crate::clock::{ClockAdjustment, ClockMode, ClockTracker, GpsMonitor, SharedOffset};
use crate::ft8::decode::{Decoded, Decoder, Params, SlotState, EARLY_SAMPLES, FINAL_SAMPLES};
use crate::ft8::modulate::{NMAX, SAMPLE_RATE};
use std::collections::VecDeque;

/// Audio kept for the audio-based clock estimator (seconds).
const RING_SECONDS: usize = 45;

/// Length of an FT8 slot in seconds.
pub const SLOT_SECONDS: f64 = 15.0;
/// A slot joined later than this (seconds after its start) is skipped: its first symbols are
/// missing, so it could not decode reliably.
pub const JOIN_TOLERANCE_S: f64 = 0.2;

/// Which pass of the slot produced an event.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Stage {
    /// Early decode of the audio received by ~11.8 s.
    Early,
    /// Final decode at ~14.4 s; contains only decodes not already reported as `Early`.
    Final,
    /// Optional rescue pass (`Params::rescue`), delivered a few seconds after `Final`: extra
    /// decodes beyond what WSJT-X finds, marked `ap_type == 9`.
    Rescue,
}

/// New decodes for one slot.
#[derive(Clone, Debug)]
pub struct SlotEvent {
    /// UTC start of the slot, in seconds since the Unix epoch.
    pub slot_start: f64,
    pub stage: Stage,
    pub decodes: Vec<Decoded>,
}

struct Active {
    index: i64,
    buf: Vec<f32>,
    filled: usize,
    state: SlotState,
    params: Params,
    early_done: bool,
    final_done: bool,
    rescue_done: bool,
    skip: bool,
    /// Everything decoded in this slot so far (for the decode-based clock estimator).
    all: Vec<Decoded>,
}

/// Slot-aligned streaming decoder. Decoding runs inside [`push`](Self::push) (about 0.5-1 s at
/// the early and final marks), so call it from a worker thread, not the UI thread.
pub struct StreamDecoder {
    decoder: Decoder,
    params: Params,
    active: Option<Active>,
    clock: ClockTracker,
    /// The tracker's offset, published for other threads after every `push`.
    shared: SharedOffset,
    gps: Option<GpsMonitor>,
    adjustments: Vec<ClockAdjustment>,
    /// Raw audio and the uncorrected time of its first sample (audio clock mode only).
    ring: VecDeque<f32>,
    ring_t0: f64,
    slots_done: u32,
    audio_locked: bool,
}

impl StreamDecoder {
    pub fn new(params: Params) -> Self {
        StreamDecoder {
            decoder: Decoder::new(),
            params,
            active: None,
            clock: ClockTracker::default(),
            shared: SharedOffset::default(),
            gps: None,
            adjustments: Vec::new(),
            ring: VecDeque::new(),
            ring_t0: 0.0,
            slots_done: 0,
            audio_locked: false,
        }
    }

    /// The clock tracker. `push` timestamps are *system* time; the tracker's offset is added to
    /// get the UTC used for slot boundaries, so `SlotEvent::slot_start` is corrected UTC.
    pub fn clock(&self) -> &ClockTracker {
        &self.clock
    }

    /// The clock correction this decoder keeps, for other threads: everything that must agree
    /// with the decoder on where the slots are (transmitting above all) reads its time from
    /// this. Updated after every [`push`](Self::push), so a correction applies to transmissions
    /// from the next tick on.
    pub fn shared_offset(&self) -> SharedOffset {
        self.shared.clone()
    }

    /// Mutable access to the clock tracker (to set the offset or mode by hand).
    pub fn clock_mut(&mut self) -> &mut ClockTracker {
        &mut self.clock
    }

    /// Choose how the clock offset is maintained (see [`ClockMode`]). The default is
    /// [`ClockMode::System`]: the system clock is used as is. Selecting it again later
    /// removes any correction that another source had applied.
    pub fn set_clock_mode(&mut self, mode: ClockMode) {
        self.clock.set_mode(mode);
        self.audio_locked = false;
        self.ring.clear();
    }

    /// Use a GPS monitor as the time source (switches to [`ClockMode::Gps`]).
    pub fn attach_gps(&mut self, monitor: GpsMonitor) {
        self.gps = Some(monitor);
        self.set_clock_mode(ClockMode::Gps);
    }

    /// Start afresh after a break in the audio (another source, a reconnect): the slot under
    /// way is dropped, not decoded, and audio is collected from the next slot boundary. The
    /// clock correction is kept.
    pub fn restart(&mut self) {
        self.active = None;
        self.ring.clear();
        self.audio_locked = false;
    }

    /// Clock corrections made since the last call.
    pub fn take_adjustments(&mut self) -> Vec<ClockAdjustment> {
        std::mem::take(&mut self.adjustments)
    }

    /// The underlying decoder, e.g. to call `set_calls`.
    pub fn decoder_mut(&mut self) -> &mut Decoder {
        &mut self.decoder
    }

    /// The decoder and its settings together (e.g. for `QsoEngine::apply_to_decoder`).
    pub fn decoder_and_params_mut(&mut self) -> (&mut Decoder, &mut Params) {
        (&mut self.decoder, &mut self.params)
    }

    /// Decoder settings; changes apply from the next slot.
    pub fn params_mut(&mut self) -> &mut Params {
        &mut self.params
    }

    /// Feed mono 12 kHz audio (scaled like 16-bit samples, +-32768). `t0` is the UTC time, in
    /// seconds since the Unix epoch, of `samples[0]`. Chunks must be in time order; a gap is
    /// treated as silence. Returns the events that became due.
    pub fn push(&mut self, samples: &[f32], t0: f64) -> Vec<SlotEvent> {
        let mut events = Vec::new();
        // Run any rescue pass owed for the slot that just finished before looking at new audio:
        // the Final event was already returned by the previous call.
        self.run_pending_rescue(&mut events);
        self.feed_ring(samples, t0);
        self.poll_gps();
        let mut done = 0usize;
        while done < samples.len() {
            let t = t0 + self.clock.offset() + done as f64 / SAMPLE_RATE;
            let index = (t / SLOT_SECONDS).floor() as i64;
            let offset = (((t - index as f64 * SLOT_SECONDS) * SAMPLE_RATE).round() as usize).min(NMAX - 1);
            if self.active.as_ref().map(|a| a.index) != Some(index) {
                self.finish_slot(&mut events);
                self.start_slot(index, offset);
            }
            let take = (samples.len() - done).min(NMAX - offset);
            let a = self.active.as_mut().unwrap();
            if !a.skip {
                a.buf[offset..offset + take].copy_from_slice(&samples[done..done + take]);
                a.filled = a.filled.max(offset + take);
                let before = events.len();
                self.run_due(&mut events);
                self.update_clock_after_final(&events[before..]);
            }
            done += take;
        }
        self.shared.set(self.clock.offset());
        events
    }

    /// Close the current slot (e.g. at shutdown): runs the final pass if enough audio arrived.
    pub fn flush(&mut self) -> Vec<SlotEvent> {
        let mut events = Vec::new();
        self.finish_slot(&mut events);
        events
    }

    fn start_slot(&mut self, index: i64, offset: usize) {
        let mut params = self.params.clone();
        params.sequence = (index & 1) as usize;
        let state = self.decoder.begin_slot(&params);
        self.active = Some(Active {
            index,
            buf: vec![0f32; NMAX],
            filled: 0,
            state,
            params,
            early_done: false,
            final_done: false,
            rescue_done: false,
            all: Vec::new(),
            skip: offset as f64 > JOIN_TOLERANCE_S * SAMPLE_RATE,
        });
    }

    fn finish_slot(&mut self, events: &mut Vec<SlotEvent>) {
        self.run_pending_rescue(events);
        if let Some(a) = self.active.as_mut() {
            // A stream that stopped just short of the final mark still gets its final pass.
            if !a.skip && !a.final_done && a.filled >= EARLY_SAMPLES {
                a.filled = a.filled.max(FINAL_SAMPLES);
                self.run_due(events);
            }
        }
        self.run_pending_rescue(events);
        self.active = None;
    }

    /// If the active slot's final decode is done and a rescue pass is enabled but not yet run,
    /// run it now and emit a [`Stage::Rescue`] event.
    fn run_pending_rescue(&mut self, events: &mut Vec<SlotEvent>) {
        let Some(a) = self.active.as_mut() else { return };
        if a.skip || !a.final_done || a.rescue_done || !a.params.rescue {
            return;
        }
        a.rescue_done = true;
        let decodes = self.decoder.decode_rescue(&mut a.state, &a.buf, &a.params);
        events.push(SlotEvent { slot_start: a.index as f64 * SLOT_SECONDS, stage: Stage::Rescue, decodes });
    }

    fn run_due(&mut self, events: &mut Vec<SlotEvent>) {
        let a = self.active.as_mut().unwrap();
        let slot_start = a.index as f64 * SLOT_SECONDS;
        if !a.early_done && a.filled >= EARLY_SAMPLES {
            a.early_done = true;
            let decodes = self.decoder.decode_early(&mut a.state, &a.buf, &a.params);
            a.all.extend(decodes.iter().cloned());
            events.push(SlotEvent { slot_start, stage: Stage::Early, decodes });
        }
        if !a.final_done && a.filled >= FINAL_SAMPLES {
            a.final_done = true;
            let decodes = self.decoder.decode_final(&mut a.state, &a.buf, &a.params);
            a.all.extend(decodes.iter().cloned());
            events.push(SlotEvent { slot_start, stage: Stage::Final, decodes });
        }
    }
}

impl StreamDecoder {
    fn feed_ring(&mut self, samples: &[f32], t0: f64) {
        if self.clock.mode() != ClockMode::Audio {
            return;
        }
        let end = self.ring_t0 + self.ring.len() as f64 / SAMPLE_RATE;
        if self.ring.is_empty() || (t0 - end).abs() > 0.05 {
            self.ring.clear();
            self.ring_t0 = t0;
        }
        self.ring.extend(samples.iter().copied());
        let cap = RING_SECONDS * SAMPLE_RATE as usize;
        if self.ring.len() > cap {
            let drop = self.ring.len() - cap;
            self.ring.drain(..drop);
            self.ring_t0 += drop as f64 / SAMPLE_RATE;
        }
    }

    /// Between slots (or before the first), follow the GPS monitor.
    fn poll_gps(&mut self) {
        let safe = self.active.as_ref().map(|a| a.final_done || a.skip).unwrap_or(true);
        if !safe {
            return;
        }
        if let Some(g) = self.gps.as_ref().and_then(|m| m.latest()) {
            if let Some(adj) = self.clock.observe_gps(&g) {
                self.adjustments.push(adj);
            }
        }
    }

    /// After a slot's final decode, update the offset from decodes or audio. The new offset
    /// takes effect from the next chunk, i.e. in the last 0.6 s of the slot that just finished.
    fn update_clock_after_final(&mut self, events: &[SlotEvent]) {
        if !events.iter().any(|e| e.stage == Stage::Final) {
            return;
        }
        self.slots_done += 1;
        let adj = match self.clock.mode() {
            ClockMode::Decodes => {
                let all = self.active.as_ref().map(|a| a.all.clone()).unwrap_or_default();
                self.clock.observe_decodes(&all)
            }
            ClockMode::Audio => {
                let min = crate::clock::audio::MIN_AUDIO;
                // Look often until locked, then only occasionally to follow drift.
                let due = !self.audio_locked || self.slots_done % 4 == 0;
                if due && self.ring.len() >= min {
                    let audio: Vec<f32> = self.ring.iter().copied().collect();
                    let r = self.clock.observe_audio(&audio, self.ring_t0);
                    if r.is_some() {
                        self.audio_locked = true;
                    }
                    r
                } else {
                    None
                }
            }
            _ => None,
        };
        if let Some(a) = adj {
            self.adjustments.push(a);
        }
    }
}
