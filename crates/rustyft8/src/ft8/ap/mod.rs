// SPDX-FileCopyrightText: 2026 John Rudolf Lewis (N0YPR)
// SPDX-License-Identifier: GPL-3.0-or-later
//! A-priori decoders that look beyond a single slot's candidate search.
//!
//! * [`a7`] re-examines the audio where stations were heard in the *previous* same-parity slot,
//!   testing a list of likely follow-up messages (WSJT-X `ft8_a7.f90`).
//! * [`a8`] does the same at the RX frequency for the configured DX call and grid
//!   (WSJT-X `ft8_a8d.f90`).
//!
//! [`A7State`] is the table of what was heard, carried from one slot to the next.

mod a7;
mod a8;
mod table;

pub use table::{A7Entry, A7State};

use crate::ft8::decode::{soft_metrics, Decoded, Decoder, Params};
use crate::fec::ldpc::encode_with_crc;
use crate::message::{is_std_call, pack77, split_message, unpack77};
use crate::ft8::modulate::{gen_cwave_ds, tones_from_bits, NN};
use rustfft::{num_complex::Complex32, FftPlanner};

fn hamming_metric(llr: &[f32; 174], cw: &[u8; 174]) -> (f32, i32) {
    let mut d = 0f32;
    let mut nh = 0;
    for i in 0..174 {
        let hd = (llr[i] >= 0.0) as u8;
        if hd != cw[i] {
            d += llr[i].abs();
        }
        if (2 * cw[i] as i32 - 1) as f32 * llr[i] < 0.0 {
            nh += 1;
        }
    }
    (d, nh)
}

fn db(x: f32) -> f32 {
    if x > 1.259e-10 {
        10.0 * x.log10()
    } else {
        -99.0
    }
}

impl Decoder {

    /// Run a7/a8 for a finished slot; returns additional decodes (also entered in the tables).
    pub(crate) fn run_a7_a8(
        &mut self,
        dd: &[f32],
        sbase: &[f32],
        params: &Params,
        jseq: usize,
    ) -> Vec<Decoded> {
        use crate::ft8::decode::contest;
        let mut out = Vec::new();
        if !params.use_ap || params.contest_mode == contest::FOX || params.contest_mode == contest::HOUND {
            return out;
        }
        let hiscall = self.ctx.dx_call.clone();
        let mut la8 = true;
        if !self.a7.tables[jseq][0].is_empty() {
            let (found, l8) = self.run_a7(dd, sbase, jseq, &hiscall);
            la8 = l8;
            for d in found {
                self.a7.save(jseq, d.dt, d.freq, &d.message);
                out.push(d);
            }
        }
        if la8 && self.ctx.dx_call.len() >= 3 && params.dx_grid.len() >= 4 && params.try_a8 {
            let my = self.ctx.my_call.clone();
            let dx = self.ctx.dx_call.clone();
            if let Some(d) = self.decode_a8(dd, &my, &dx, &params.dx_grid, params.rx_freq) {
                self.a7.save(jseq, d.dt, params.rx_freq, &d.message);
                out.push(d);
            }
        }
        out
    }
}
