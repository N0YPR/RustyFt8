// SPDX-FileCopyrightText: 2026 John Rudolf Lewis (N0YPR)
// SPDX-License-Identifier: GPL-3.0-or-later
//! When to transmit: a state machine advanced with the current time.

use super::{ft8_waveform, Ptt};
use crate::audio::AudioSink;

/// Timing and level of transmissions.
#[derive(Clone, Debug, PartialEq)]
pub struct TxConfig {
    /// Slot length, seconds (15 for FT8).
    pub period: f64,
    /// When the audio starts within the slot, seconds. WSJT-X sends FT8 0.5 s in, which is
    /// what a decoder reports as DT = 0.
    pub audio_offset: f64,
    /// How long before the audio PTT is keyed, for the radio to switch over.
    pub ptt_lead: f64,
    /// How long PTT stays keyed after the audio has finished.
    pub ptt_tail: f64,
    /// How late, past [`audio_offset`](Self::audio_offset), a transmission may still start.
    /// A late start drops the beginning of the waveform so the rest stays aligned to the slot,
    /// as WSJT-X does; much past a second it begins to cost decodes.
    pub max_late: f64,
    /// How long before PTT is due the source is first asked what to send. It is asked again
    /// on every tick after that until the start window closes, so a reply decoded late still
    /// goes out (late).
    pub ask_ahead: f64,
    /// Output level, as a fraction of full scale. Set it so the radio's ALC stays at zero.
    pub level: f32,
    /// Longest a [`tone`](TxScheduler::tone) runs before it stops by itself, seconds, so a
    /// forgotten tone cannot leave the transmitter on.
    pub tone_max: f64,
}

impl Default for TxConfig {
    fn default() -> Self {
        TxConfig {
            period: 15.0,
            audio_offset: 0.5,
            ptt_lead: 0.2,
            ptt_tail: 0.1,
            max_late: 1.5,
            ask_ahead: 0.1,
            level: 0.5,
            tone_max: 60.0,
        }
    }
}

/// One transmission.
#[derive(Clone, Debug, PartialEq)]
pub struct TxRequest {
    /// The message, e.g. `"K1ABC N0YPR -12"`.
    pub message: String,
    /// Audio frequency of tone 0, Hz.
    pub freq: f32,
}

/// Decides what (if anything) to send in a slot.
pub trait TxSource: Send {
    /// The transmission for the slot starting at `slot_start` (UTC Unix seconds), or `None`.
    /// May be called several times for the same slot while the answer is `None`; once it
    /// returns `Some`, that transmission is committed to and the slot is not asked again.
    fn tx_for_slot(&mut self, slot_start: f64) -> Option<TxRequest>;
}

impl<F: FnMut(f64) -> Option<TxRequest> + Send> TxSource for F {
    fn tx_for_slot(&mut self, slot_start: f64) -> Option<TxRequest> {
        self(slot_start)
    }
}

/// What happened, for logs and the UI.
#[derive(Clone, Debug, PartialEq)]
pub enum TxEvent {
    /// PTT keyed for a transmission.
    Keyed { slot_start: f64, message: String, freq: f32 },
    /// Audio started, `late` seconds after its nominal start (that much was cut from the front).
    Started { slot_start: f64, late: f64 },
    /// Audio finished and PTT released.
    Finished { slot_start: f64 },
    /// Stopped by [`TxScheduler::halt`].
    Halted { slot_start: f64 },
    /// A transmission could not be made, or was abandoned; PTT has been released.
    Failed { slot_start: f64, error: String },
    /// A tone started: PTT keyed and a steady tone at `freq` Hz going out.
    ToneStarted { freq: f32 },
    /// The tone ended and PTT was released: `"stopped"`, `"timeout"` or `"halted"`.
    ToneStopped { reason: &'static str },
}

enum State {
    Idle,
    /// Committed to a transmission; PTT is keyed at `key_at`.
    Armed { slot: f64, key_at: f64, audio_at: f64, samples: Vec<f32>, late: f64, req: TxRequest },
    /// PTT keyed, waiting to start the audio.
    Keyed { slot: f64, audio_at: f64, samples: Vec<f32>, late: f64 },
    /// Audio going out until `ends`.
    Playing { slot: f64, ends: f64 },
    /// A steady tone at `freq` Hz, its audio starting at `start`, until `ends` at the latest.
    Tone { ends: f64, freq: f32, start: f64 },
}

/// Runs transmissions: asks a [`TxSource`] before each slot, keys a [`Ptt`], plays through an
/// [`AudioSink`]. Advance it with [`tick`](Self::tick); [`TxRunner`](super::TxRunner) does that
/// from a real clock.
pub struct TxScheduler {
    cfg: TxConfig,
    source: Box<dyn TxSource>,
    sink: Box<dyn AudioSink>,
    ptt: Box<dyn Ptt>,
    state: State,
    /// The last slot something was decided for (sent, halted or failed): not asked again.
    done_slot: Option<f64>,
}

impl TxScheduler {
    pub fn new(cfg: TxConfig, source: Box<dyn TxSource>, sink: Box<dyn AudioSink>, ptt: Box<dyn Ptt>) -> Self {
        TxScheduler { cfg, source, sink, ptt, state: State::Idle, done_slot: None }
    }

    pub fn config(&self) -> &TxConfig {
        &self.cfg
    }

    /// True from keying PTT until it is released (a tone included).
    pub fn is_transmitting(&self) -> bool {
        matches!(self.state, State::Keyed { .. } | State::Playing { .. } | State::Tone { .. })
    }

    /// True while a tone is going out.
    pub fn is_tone(&self) -> bool {
        matches!(self.state, State::Tone { .. })
    }

    /// Start or stop a tone (WSJT-X's Tune, for setting drive level): key PTT now (not at a
    /// slot) and send a steady tone at `freq` Hz and the configured level, until stopped,
    /// halted, or [`TxConfig::tone_max`] passes. Starting cuts short any transmission in
    /// progress; none starts during the tone.
    pub fn tone(&mut self, on: bool, freq: f32, now: f64) -> Vec<TxEvent> {
        let mut ev = Vec::new();
        if !on {
            if self.is_tone() {
                self.end_tone("stopped", &mut ev);
            }
            return ev;
        }
        if !freq.is_finite() || !(0.0..=5000.0).contains(&freq) {
            ev.push(TxEvent::Failed { slot_start: now, error: format!("tone frequency {freq} Hz is outside 0-5000 Hz") });
            return ev;
        }
        match std::mem::replace(&mut self.state, State::Idle) {
            State::Idle | State::Armed { .. } => {}
            State::Tone { .. } => self.sink.stop(), // a new tone: replace it, stay keyed
            State::Keyed { slot, .. } | State::Playing { slot, .. } => {
                self.sink.stop();
                ev.push(TxEvent::Halted { slot_start: slot });
            }
        }
        if let Err(e) = self.ptt.set(true) {
            let _ = self.ptt.set(false);
            ev.push(TxEvent::Failed { slot_start: now, error: e.to_string() });
            return ev;
        }
        // Silence for the PTT lead, then the tone, ramped in over 10 ms so it does not click.
        let lead = (self.cfg.ptt_lead * 12_000.0) as usize;
        let n = (self.cfg.tone_max * 12_000.0) as usize;
        let mut tone = vec![0f32; lead];
        tone.extend(tone_samples(freq, 0, n, 0.0, self.cfg.level));
        if let Err(e) = self.sink.play(tone, now) {
            let _ = self.ptt.set(false);
            ev.push(TxEvent::Failed { slot_start: now, error: e.to_string() });
            return ev;
        }
        ev.push(TxEvent::ToneStarted { freq });
        let start = now + self.cfg.ptt_lead;
        self.state = State::Tone { ends: start + self.cfg.tone_max, freq, start };
        ev
    }

    /// Change the output level (fraction of full scale, 0..=1), from the next transmission on,
    /// and at once for a tone going out: what the operator does while watching the radio's
    /// ALC. A level outside 0..=1 is refused.
    pub fn set_level(&mut self, level: f32, now: f64) -> Result<(), String> {
        if !level.is_finite() || !(0.0..=1.0).contains(&level) {
            return Err(format!("level {level} is outside 0..1"));
        }
        let old = std::mem::replace(&mut self.cfg.level, level);
        if let State::Tone { ends, freq, start } = self.state {
            // Carry on from where the tone is, in phase, gliding to the new level over 10 ms.
            let samples = |secs: f64| (secs.max(0.0) * 12_000.0).round() as usize;
            let from = samples(now - start);
            let n = samples(ends - now.max(start));
            let lead = vec![0f32; samples(start - now)];
            let mut tone = lead;
            tone.extend(tone_samples(freq, from, n, old, level));
            self.sink.play(tone, now).map_err(|e| e.to_string())?;
        }
        Ok(())
    }

    fn end_tone(&mut self, reason: &'static str, ev: &mut Vec<TxEvent>) {
        self.sink.stop();
        let _ = self.ptt.set(false);
        self.state = State::Idle;
        ev.push(TxEvent::ToneStopped { reason });
    }

    /// Advance to time `now` (corrected UTC, Unix seconds) and return what happened.
    pub fn tick(&mut self, now: f64) -> Vec<TxEvent> {
        let mut ev = Vec::new();
        match std::mem::replace(&mut self.state, State::Idle) {
            State::Idle => self.maybe_start(now, &mut ev),
            State::Tone { ends, freq, start } => {
                if now >= ends {
                    self.end_tone("timeout", &mut ev);
                } else {
                    self.state = State::Tone { ends, freq, start };
                }
            }
            State::Armed { slot, key_at, audio_at, samples, late, req } => {
                if now < key_at {
                    self.state = State::Armed { slot, key_at, audio_at, samples, late, req };
                } else if let Err(e) = self.ptt.set(true) {
                    let _ = self.ptt.set(false);
                    ev.push(TxEvent::Failed { slot_start: slot, error: e.to_string() });
                } else {
                    ev.push(TxEvent::Keyed { slot_start: slot, message: req.message, freq: req.freq });
                    self.state = State::Keyed { slot, audio_at, samples, late };
                }
            }
            State::Keyed { slot, audio_at, samples, late } => {
                if now < audio_at {
                    self.state = State::Keyed { slot, audio_at, samples, late };
                } else {
                    let ends = audio_at + samples.len() as f64 / 12_000.0;
                    match self.sink.play(samples, audio_at) {
                        Ok(()) => {
                            ev.push(TxEvent::Started { slot_start: slot, late });
                            self.state = State::Playing { slot, ends };
                        }
                        Err(e) => self.fail(slot, e.to_string(), &mut ev),
                    }
                }
            }
            State::Playing { slot, ends } => {
                // Release once the audio is out and the tail has passed. A sound card's buffer
                // can finish a little after the computed end; give it up to a second.
                let done = now >= ends + self.cfg.ptt_tail && (!self.sink.is_playing() || now >= ends + 1.0);
                if !done {
                    self.state = State::Playing { slot, ends };
                } else {
                    self.sink.stop();
                    match self.ptt.set(false) {
                        Ok(()) => ev.push(TxEvent::Finished { slot_start: slot }),
                        Err(e) => ev.push(TxEvent::Failed { slot_start: slot, error: e.to_string() }),
                    }
                }
            }
        }
        ev
    }

    /// Stop now: cut the audio and unkey. The current slot is not asked again; to stop for
    /// good, also stop the source asking (e.g. [`QsoEngine::stop_tx`](crate::qso::QsoEngine::stop_tx)).
    pub fn halt(&mut self) -> Vec<TxEvent> {
        let slot = match std::mem::replace(&mut self.state, State::Idle) {
            State::Idle => return Vec::new(),
            State::Tone { .. } => {
                let mut ev = Vec::new();
                self.end_tone("halted", &mut ev);
                return ev;
            }
            State::Armed { slot, .. } | State::Keyed { slot, .. } | State::Playing { slot, .. } => slot,
        };
        self.sink.stop();
        let _ = self.ptt.set(false);
        vec![TxEvent::Halted { slot_start: slot }]
    }

    /// When the next tick has work to do (for a runner deciding how long to sleep).
    pub fn next_due(&self, now: f64) -> f64 {
        match &self.state {
            State::Armed { key_at, .. } => *key_at,
            State::Tone { ends, .. } => *ends,
            State::Keyed { audio_at, .. } => *audio_at,
            State::Playing { ends, .. } => (ends + self.cfg.ptt_tail).max(now),
            // Before the next window: sleep until it opens. In it: keep asking.
            State::Idle => self.window(self.next_slot(now)).0.max(now),
        }
    }

    // ------------------------------------------------------------------------------------

    /// The slot whose start window is open or next to open at `now`.
    fn next_slot(&self, now: f64) -> f64 {
        let p = self.cfg.period;
        let cur = (now / p).floor() * p;
        let (_, close) = self.window(cur);
        if now <= close && self.done_slot != Some(cur) {
            cur
        } else {
            cur + p
        }
    }

    /// When the source is first asked about `slot`, and the last moment a transmission in it
    /// may still be keyed.
    fn window(&self, slot: f64) -> (f64, f64) {
        let c = &self.cfg;
        let audio = slot + c.audio_offset;
        (audio - c.ptt_lead - c.ask_ahead, audio + c.max_late - c.ptt_lead)
    }

    fn maybe_start(&mut self, now: f64, ev: &mut Vec<TxEvent>) {
        let slot = self.next_slot(now);
        let (ask_at, close) = self.window(slot);
        if now < ask_at || now > close || self.done_slot == Some(slot) {
            return;
        }
        let Some(req) = self.source.tx_for_slot(slot) else { return };
        self.done_slot = Some(slot);

        let mut samples = match ft8_waveform(&req.message, req.freq) {
            Ok(w) => w,
            Err(e) => {
                ev.push(TxEvent::Failed { slot_start: slot, error: e.to_string() });
                return;
            }
        };
        // Start on time if PTT can lead it; otherwise as soon as it can, cutting the front so
        // the rest of the waveform stays where it belongs in the slot.
        let nominal = slot + self.cfg.audio_offset;
        let audio_at = nominal.max(now + self.cfg.ptt_lead);
        let late = audio_at - nominal;
        let cut = ((late * 12_000.0).round() as usize).min(samples.len());
        samples.drain(..cut);
        for s in &mut samples {
            *s *= self.cfg.level;
        }

        // Key exactly PTT-lead before the audio (the source is asked a little earlier).
        self.state = State::Armed { slot, key_at: audio_at - self.cfg.ptt_lead, audio_at, samples, late, req };
        self.tick_now(now, ev);
    }

    /// Re-run the state machine at the same instant (keying may already be due).
    fn tick_now(&mut self, now: f64, ev: &mut Vec<TxEvent>) {
        if let State::Armed { key_at, .. } = &self.state {
            if now >= *key_at {
                ev.extend(self.tick(now));
            }
        }
    }

    fn fail(&mut self, slot: f64, error: String, ev: &mut Vec<TxEvent>) {
        self.sink.stop();
        let _ = self.ptt.set(false);
        self.state = State::Idle;
        ev.push(TxEvent::Failed { slot_start: slot, error });
    }
}

impl Drop for TxScheduler {
    /// Never leave the transmitter keyed.
    fn drop(&mut self) {
        if !matches!(self.state, State::Idle) {
            self.sink.stop();
            let _ = self.ptt.set(false);
        }
    }
}

/// `n` samples of a steady tone at `freq` Hz, starting `from` samples into it (so a tone
/// carries on in phase), its level going from `ramp_from` to `level` over the first 10 ms.
fn tone_samples(freq: f32, from: usize, n: usize, ramp_from: f32, level: f32) -> impl Iterator<Item = f32> {
    let w = 2.0 * std::f64::consts::PI * freq as f64 / 12_000.0;
    (0..n).map(move |i| {
        let k = (i as f32 / 120.0).min(1.0);
        let a = ramp_from + (level - ramp_from) * k;
        a * (w * (from + i) as f64).sin() as f32
    })
}
