// SPDX-FileCopyrightText: 2026 John Rudolf Lewis (N0YPR)
// SPDX-License-Identifier: GPL-3.0-or-later
//! FT8 decoder: candidate search, fine synchronisation, soft-decision demodulation,
//! LDPC decoding (BP + OSD, optional a-priori), signal subtraction and multi-pass driver.
//!
//! Ported from WSJT-X `ft8_decode.f90`, `decode_candidate.f90` and `subtractft8.f90`.
//!
//! Split by concern: this file holds the public types and the slot lifecycle, [`passes`] drives
//! the sync/decode/subtract passes over a slot, [`decode_candidate`] decodes a single candidate, [`ap`]
//! builds the a-priori bit patterns, and [`subtract`] removes a decoded signal from the audio.

mod ap;
mod decode_candidate;
mod passes;
mod subtract;

pub(crate) use decode_candidate::soft_metrics;

use crate::ft8::dsp::{Candidate, Dsp, NP2};
use crate::fec::ldpc;
use crate::message::{pack77, unpack77, Context};
use crate::ft8::modulate::{gen_cwave, tones_from_bits, GRAYMAP, ICOS7, NMAX, NN};
use rustfft::num_complex::Complex32;

/// WSJT-X `ncontest` values.
pub mod contest {
    /// Ordinary FT8, no contest exchange.
    pub const NONE: i32 = 0;
    /// North American VHF contest (grid exchange).
    pub const NA_VHF: i32 = 1;
    /// European VHF contest (report, serial and 6-character grid).
    pub const EU_VHF: i32 = 2;
    /// ARRL Field Day (class and section).
    pub const FIELD_DAY: i32 = 3;
    /// ARRL RTTY Roundup (RST and state/province or serial).
    pub const RTTY: i32 = 4;
    /// WW Digi contest (grid exchange).
    pub const WW_DIGI: i32 = 5;
    /// DXpedition mode, Fox (the DX station). Not implemented for transmit.
    pub const FOX: i32 = 6;
    /// DXpedition mode, Hound (a station calling the DX).
    pub const HOUND: i32 = 7;
    /// ARRL Digi contest (grid exchange).
    pub const ARRL_DIGI: i32 = 8;
}

/// Decoder settings (the subset of WSJT-X options that affect FT8 decoding).
#[derive(Clone, Debug)]
pub struct Params {
    /// Lowest audio frequency searched (Hz). WSJT-X: `nfa`.
    pub freq_min: i32,
    /// Highest audio frequency searched (Hz). WSJT-X: `nfb`.
    pub freq_max: i32,
    /// RX frequency: candidates within 10 Hz are tried first, and AP is restricted near it.
    /// WSJT-X: `nfqso`.
    pub rx_freq: f32,
    /// TX frequency (AP restriction). WSJT-X: `nftx`.
    pub tx_freq: f32,
    /// Decoding depth 1 (fast) .. 3 (deep). WSJT-X default is 3; WSJT-X: `ndepth`.
    pub depth: i32,
    /// Contest mode, see [`contest`]. WSJT-X: `ncontest`.
    pub contest_mode: i32,
    /// Enable a-priori (AP) decoding; requires `Decoder::set_my_call`. WSJT-X: `lapon`.
    pub use_ap: bool,
    /// Restrict AP to CQ messages only. WSJT-X: `lapcqonly`.
    pub ap_cq_only: bool,
    /// AP frequency window half-width (Hz). WSJT-X: `napwid`.
    pub ap_freq_window: f32,
    /// QSO progress state 0..5 (selects AP message types). WSJT-X: `nQSOProgress`.
    pub qso_progress: usize,
    /// Slot parity: 0 for even (:00/:30) slots, 1 for odd (:15/:45). Selects which previous
    /// slot's decodes feed the a7 decoder.
    pub sequence: usize,
    /// DX station grid (4 or 6 characters) for the a8 decoder.
    pub dx_grid: String,
    /// Try the a8 decoder at `rx_freq` (needs AP enabled, own call, DX call and DX grid).
    pub try_a8: bool,
    /// Extra "rescue" pass after the WSJT-X-identical decode (see [`Decoder::decode_rescue`]).
    /// Off by default so results match WSJT-X exactly; when on, the WSJT-X result is still
    /// produced unchanged and the rescue only *adds* decodes, marked with `ap_type == 9`.
    pub rescue: bool,
    /// Rescue candidates must have at least this coarse sync metric.
    pub rescue_min_sync: f32,
}

impl Default for Params {
    fn default() -> Self {
        Params {
            freq_min: 200,
            freq_max: 4000,
            rx_freq: 1500.0,
            tx_freq: 1500.0,
            depth: 3,
            contest_mode: contest::NONE,
            use_ap: false,
            ap_cq_only: false,
            ap_freq_window: 50.0,
            qso_progress: 0,
            sequence: 0,
            dx_grid: String::new(),
            try_a8: false,
            rescue: false,
            rescue_min_sync: 3.0,
        }
    }
}

/// One decoded message.
#[derive(Clone, Debug, PartialEq)]
pub struct Decoded {
    /// The decoded message text, e.g. `"CQ K1ABC FN42"`.
    pub message: String,
    /// Signal-to-noise ratio in dB (2500 Hz reference bandwidth).
    pub snr: i32,
    /// Time offset of the signal relative to the nominal start (s).
    pub dt: f32,
    /// Audio frequency of tone 0 (Hz).
    pub freq: f32,
    /// Coarse sync metric of the candidate.
    pub sync: f32,
    /// How the decode was obtained: 0 = ordinary decode, 1..=6 = a-priori (AP) type,
    /// 7 = the a7 decoder, 8 = the a8 decoder, 9 = the optional rescue pass
    /// ([`Params::rescue`], which goes beyond what WSJT-X decodes).
    pub ap_type: i32,
    /// Decode quality in 0..1.
    pub quality: f32,
}

/// Samples per half-symbol block used by WSJT-X to time its decoder passes.
const BLOCK: usize = 3456;
const EARLY_BLOCKS: usize = 41;
const FINAL_BLOCKS: usize = 50;
/// Audio needed (from the start of the slot) for [`Decoder::decode_early`]: ~11.8 s.
pub const EARLY_SAMPLES: usize = EARLY_BLOCKS * BLOCK;
/// Audio needed for [`Decoder::decode_final`]: ~14.4 s.
pub const FINAL_SAMPLES: usize = FINAL_BLOCKS * BLOCK;

/// `samples` truncated to `nblk` blocks and zero padded to a full 15 s frame.
fn padded(samples: &[f32], nblk: usize) -> Vec<f32> {
    let mut v = vec![0f32; NMAX];
    let m = (nblk * BLOCK).min(samples.len());
    v[..m].copy_from_slice(&samples[..m]);
    v
}

/// Per-slot decoder state carried from the early to the final stage.
pub struct SlotState {
    decoded: Vec<Decoded>,
    hits: Vec<EarlyHit>,
    early_count: usize,
}

/// A decode kept so it can be subtracted from later audio.
struct EarlyHit {
    itone: [u8; NN],
    freq: f32,
    dt: f32,
    subtracted: bool,
}

struct Hit {
    message: String,
    snr: i32,
    dt: f32,
    freq: f32,
    nharderrors: i32,
    dmin: f32,
    itone: [u8; NN],
    iaptype: i32,
}

/// Counters from the passes of the most recent slot (used by regression tests).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct PassStats {
    /// Successful `decode_candidate` decodes, including repeats of a message already decoded.
    pub successes: usize,
    /// Distinct messages kept.
    pub unique: usize,
    /// Signals subtracted from the audio between passes.
    pub subtractions: usize,
}

/// The FT8 decoder. Keep one instance across cycles so callsign hash tables persist.
pub struct Decoder {
    pub(crate) dsp: Dsp,
    pub(crate) ctx: Context,
    pub(crate) a7: crate::ft8::ap::A7State,
    last_sbase: Vec<f32>,
    pub(crate) stats: PassStats,
    ap: ApSymbols,
    cw_filter: Option<Vec<Complex32>>,
    end_correction: Vec<f32>,
}

#[derive(Clone)]
struct ApSymbols {
    /// +-1 for the 58 bits of "MyCall HisCall"; apsym[0]==99 means unavailable
    apsym: [i32; 58],
    aph10: [i32; 10],
}

const NFILT: usize = 4000;

impl Default for Decoder {
    fn default() -> Self {
        Self::new()
    }
}

impl Decoder {
    pub fn new() -> Self {
        let mut ap = ApSymbols { apsym: [0; 58], aph10: [0; 10] };
        ap.apsym[0] = 99;
        ap.apsym[29] = 99;
        ap.aph10[0] = 99;
        Decoder { dsp: Dsp::new(), ctx: Context::new(), a7: Default::default(), last_sbase: Vec::new(), stats: PassStats::default(), ap, cw_filter: None, end_correction: Vec::new() }
    }

    /// Set own callsign (for AP decoding and hash resolution) and DX callsign.
    pub fn set_calls(&mut self, my_call: &str, dx_call: &str) {
        self.ctx.set_my_call(my_call);
        self.ctx.set_dx_call(dx_call);
        self.ap = self.make_ap(my_call, dx_call);
    }

    pub fn context(&self) -> &Context {
        &self.ctx
    }
    pub fn context_mut(&mut self) -> &mut Context {
        &mut self.ctx
    }

    /// Decode one 15-second frame of 12 kHz audio, scaled like 16-bit samples
    /// (full scale = +-32768). Shorter input is zero padded.
    ///
    /// This follows the sequence WSJT-X uses for a complete slot: an early pass on the audio
    /// available after ~11.8 s (41 half-symbol blocks), subtraction of those signals using the
    /// audio up to ~13.5 s (47 blocks), then the final pass on the full slot. It is
    /// [`decode_early`](Self::decode_early) followed by [`decode_final`](Self::decode_final).
    pub fn decode(&mut self, samples: &[f32], params: &Params) -> Vec<Decoded> {
        let mut slot = self.begin_slot(params);
        let mut out = self.decode_early(&mut slot, samples, params);
        out.extend(self.decode_final(&mut slot, samples, params));
        out.extend(self.decode_rescue(&mut slot, samples, params));
        out
    }

    /// Rescue pass (opt-in, `Params::rescue`): decodes more of a finished slot than WSJT-X does.
    ///
    /// WSJT-X subtracts every successful decode, repeats included, so a signal decoded from two
    /// nearby candidates is removed twice; the second removal can damage a weak station sitting
    /// almost on top of it. This pass starts again from the original audio, subtracts each
    /// *distinct* decoded message once, and searches the cleaner residual for candidates that
    /// have a strong sync metric (`rescue_min_sync`) but did not decode. Call it after
    /// [`decode_final`](Self::decode_final); it returns only new decodes, marked `ap_type == 9`.
    /// It costs roughly as much again as the normal decode, so run it off the critical path.
    pub fn decode_rescue(&mut self, slot: &mut SlotState, samples: &[f32], params: &Params) -> Vec<Decoded> {
        if !params.rescue {
            return Vec::new();
        }
        let mut dd = padded(samples, FINAL_BLOCKS);
        let hits: Vec<([u8; NN], f32, f32)> = slot.hits.iter().map(|h| (h.itone, h.freq, h.dt)).collect();
        for (itone, freq, dt) in hits {
            self.subtract(&mut dd, &itone, freq, dt);
        }
        let before = slot.decoded.len();
        self.run_passes(&mut dd, params, true, params.rescue_min_sync, &mut slot.decoded, &mut slot.hits);
        let mut out = Vec::new();
        for d in slot.decoded[before..].iter_mut() {
            d.ap_type = 9;
            out.push(d.clone());
        }
        out
    }

    /// Start a new slot. Call once per 15 s slot, before [`decode_early`](Self::decode_early).
    pub fn begin_slot(&mut self, params: &Params) -> SlotState {
        let jseq = params.sequence & 1;
        self.a7.begin_slot(jseq);
        self.last_sbase.clear();
        self.stats = PassStats::default();
        SlotState { decoded: Vec::new(), hits: Vec::new(), early_count: 0 }
    }

    /// Early decode on the audio received so far (WSJT-X `nzhsym = 41`): call once at about
    /// 11.8 s into the slot with at least `41 * 3456` samples (`EARLY_SAMPLES`); later samples
    /// are ignored. Returns the decodes found. Does nothing at depth 1, like WSJT-X.
    pub fn decode_early(
        &mut self,
        slot: &mut SlotState,
        samples: &[f32],
        params: &Params,
    ) -> Vec<Decoded> {
        if params.depth == 1 {
            return Vec::new();
        }
        let mut d41 = padded(samples, EARLY_BLOCKS);
        self.run_passes(&mut d41, params, false, 0.0, &mut slot.decoded, &mut slot.hits);
        slot.early_count = slot.decoded.len();
        slot.decoded.clone()
    }

    /// Final decode of the slot (WSJT-X `nzhsym = 47` then `50`): call once the audio up to
    /// about 14.4 s (`FINAL_SAMPLES` samples) is available. Returns only the decodes that were
    /// not already reported by `decode_early`, including a7/a8 results.
    pub fn decode_final(
        &mut self,
        slot: &mut SlotState,
        samples: &[f32],
        params: &Params,
    ) -> Vec<Decoded> {
        let jseq = params.sequence & 1;
        let mut dd: Vec<f32>;
        if params.depth == 1 {
            // Depth 1 skips the early passes and decodes the finished slot once.
            dd = padded(samples, FINAL_BLOCKS);
        } else {
            // Stage 2 (nzhsym = 47): subtract the early decodes from the longer audio.
            dd = padded(samples, 47);
            if !slot.hits.is_empty() {
                let refine = params.depth > 2;
                for h in slot.hits.iter_mut() {
                    if h.dt - 0.5 < 0.396 {
                        self.subtract_refined(&mut dd, &h.itone, h.freq, h.dt, refine);
                        h.subtracted = true;
                    }
                }
                // Stage 3 prologue (nzhsym = 50): splice in the last blocks of fresh audio and
                // subtract any early decodes that were not removed yet.
                let split = 47 * BLOCK;
                let fin = padded(samples, FINAL_BLOCKS);
                dd[split..].copy_from_slice(&fin[split..]);
                let todo: Vec<usize> = (0..slot.hits.len()).filter(|&i| !slot.hits[i].subtracted).collect();
                for i in todo {
                    let h = &slot.hits[i];
                    let (itone, freq, dt) = (h.itone, h.freq, h.dt);
                    self.subtract_refined(&mut dd, &itone, freq, dt, true);
                }
            }
        }
        self.run_passes(&mut dd, params, true, 0.0, &mut slot.decoded, &mut slot.hits);
        let sbase = std::mem::take(&mut self.last_sbase);
        if !sbase.is_empty() {
            let extra = self.run_a7_a8(&dd, &sbase, params, jseq);
            slot.decoded.extend(extra);
        }
        slot.decoded[slot.early_count..].to_vec()
    }
}
