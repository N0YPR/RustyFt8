// SPDX-FileCopyrightText: 2026 John Rudolf Lewis (N0YPR)
// SPDX-License-Identifier: GPL-3.0-or-later
//! Spectrum rows for a waterfall display.
//!
//! [`Waterfall`] turns the same 12 kHz audio the decoder sees into a steady stream of power
//! spectra, one [`WaterfallRow`] per hop. It is pure DSP with no I/O, so it can be fed from any
//! [`AudioSource`](crate::audio::AudioSource) and tested on synthetic audio.
//!
//! The defaults are chosen around FT8 rather than copied from WSJT-X's wide graph: a 3840-point
//! Hann-windowed FFT gives 3.125 Hz bins (two per 6.25 Hz tone), and a 1920-sample hop (one FT8
//! symbol, 160 ms) gives 6.25 rows a second with 50 % overlap.
//!
//! Each bin is sent as one byte, `round(2 * dB)` clamped to `0..=255`, so a row costs one byte
//! per bin and the scale is absolute: 0.5 dB steps covering 0 to 127.5 dB, where dB is the
//! power of a bin normalised so that white noise of variance `s^2` reads `10 log10(s^2)`.
//! Audio scaled like 16-bit samples has a noise floor somewhere around 30-60 dB and a
//! full-scale tone near 118 dB. Contrast and brightness are left to the client, as WSJT-X's
//! gain and zero sliders are.

use rustfft::{num_complex::Complex32, Fft, FftPlanner};
use std::sync::Arc;

const SAMPLE_RATE: f32 = 12_000.0;

/// How the spectrum is computed and which part of it is kept.
#[derive(Clone, Debug, PartialEq)]
pub struct WaterfallConfig {
    /// FFT length in samples; the bin width is `12000 / fft_len` Hz.
    pub fft_len: usize,
    /// Samples between successive rows.
    pub hop: usize,
    /// Lowest frequency kept, Hz.
    pub freq_min: f32,
    /// Highest frequency kept, Hz.
    pub freq_max: f32,
}

impl Default for WaterfallConfig {
    fn default() -> Self {
        WaterfallConfig { fft_len: 3840, hop: 1920, freq_min: 0.0, freq_max: 3500.0 }
    }
}

/// One line of the waterfall.
#[derive(Clone, Debug, PartialEq)]
pub struct WaterfallRow {
    /// System time at the centre of the analysis window, seconds since the Unix epoch.
    pub time: f64,
    /// Frequency of `bins[0]`, Hz.
    pub start_hz: f32,
    /// Spacing of the bins, Hz.
    pub bin_hz: f32,
    /// Power per bin, `round(2 * dB)` clamped to a byte (see the module docs).
    pub bins: Vec<u8>,
}

/// Message type byte of a binary waterfall frame on the websocket.
pub const FRAME_WATERFALL: u8 = 1;
/// Version of the waterfall frame layout.
pub const FRAME_VERSION: u8 = 1;
/// Bytes before the bins in an encoded frame.
pub const FRAME_HEADER_LEN: usize = 20;

impl WaterfallRow {
    /// The binary websocket frame for this row. All fields little-endian:
    ///
    /// | offset | type  | field                     |
    /// |-------:|-------|---------------------------|
    /// | 0      | u8    | message type, 1           |
    /// | 1      | u8    | layout version, 1         |
    /// | 2      | u16   | number of bins, `n`       |
    /// | 4      | f64   | time, Unix seconds        |
    /// | 12     | f32   | frequency of bin 0, Hz    |
    /// | 16     | f32   | bin spacing, Hz           |
    /// | 20     | u8[n] | bins, `round(2 * dB)`     |
    pub fn encode(&self) -> Vec<u8> {
        let mut out = Vec::with_capacity(FRAME_HEADER_LEN + self.bins.len());
        out.push(FRAME_WATERFALL);
        out.push(FRAME_VERSION);
        out.extend_from_slice(&(self.bins.len() as u16).to_le_bytes());
        out.extend_from_slice(&self.time.to_le_bytes());
        out.extend_from_slice(&self.start_hz.to_le_bytes());
        out.extend_from_slice(&self.bin_hz.to_le_bytes());
        out.extend_from_slice(&self.bins);
        out
    }
}

/// Turns a stream of audio chunks into waterfall rows.
pub struct Waterfall {
    cfg: WaterfallConfig,
    fft: Arc<dyn Fft<f32>>,
    window: Vec<f32>,
    /// `sum(w^2)`: dividing `|X|^2` by this makes white noise read its variance.
    win_power: f32,
    first_bin: usize,
    nbins: usize,
    /// Audio not yet consumed by a full hop.
    buf: Vec<f32>,
    /// System time of `buf[0]`.
    buf_time: f64,
    work: Vec<Complex32>,
    scratch: Vec<Complex32>,
}

impl Waterfall {
    /// A waterfall with the given configuration.
    ///
    /// # Panics
    /// If `fft_len` or `hop` is zero, or the frequency range is empty or above Nyquist.
    pub fn new(cfg: WaterfallConfig) -> Self {
        assert!(cfg.fft_len > 0 && cfg.hop > 0, "fft_len and hop must be positive");
        let bin_hz = SAMPLE_RATE / cfg.fft_len as f32;
        let first_bin = (cfg.freq_min / bin_hz).floor().max(0.0) as usize;
        let last_bin = ((cfg.freq_max / bin_hz).ceil() as usize).min(cfg.fft_len / 2);
        assert!(last_bin > first_bin, "empty frequency range");

        let n = cfg.fft_len;
        let window: Vec<f32> = (0..n)
            .map(|i| {
                let s = (std::f32::consts::PI * i as f32 / n as f32).sin();
                s * s
            })
            .collect();
        let win_power = window.iter().map(|w| w * w).sum();
        let fft = FftPlanner::<f32>::new().plan_fft_forward(n);
        let scratch = vec![Complex32::default(); fft.get_inplace_scratch_len()];
        Waterfall {
            first_bin,
            nbins: last_bin - first_bin,
            fft,
            window,
            win_power,
            buf: Vec::with_capacity(n + cfg.hop),
            buf_time: 0.0,
            work: vec![Complex32::default(); n],
            scratch,
            cfg,
        }
    }

    /// The configuration in use.
    pub fn config(&self) -> &WaterfallConfig {
        &self.cfg
    }

    /// Frequency of the first bin of every row, Hz.
    pub fn start_hz(&self) -> f32 {
        self.first_bin as f32 * self.bin_hz()
    }

    /// Bin spacing, Hz.
    pub fn bin_hz(&self) -> f32 {
        SAMPLE_RATE / self.cfg.fft_len as f32
    }

    /// Bins per row.
    pub fn nbins(&self) -> usize {
        self.nbins
    }

    /// Add audio and return any rows that are now complete.
    ///
    /// `time` is the system time of `samples[0]`, as in an
    /// [`AudioChunk`](crate::audio::AudioChunk). If it does not follow on from the audio
    /// already buffered (a dropout, or a source restarted), the partial window is discarded so
    /// that row times stay true.
    pub fn push(&mut self, samples: &[f32], time: f64) -> Vec<WaterfallRow> {
        let expected = self.buf_time + self.buf.len() as f64 / SAMPLE_RATE as f64;
        if self.buf.is_empty() || (time - expected).abs() > 0.05 {
            self.buf.clear();
            self.buf_time = time;
        }
        self.buf.extend_from_slice(samples);

        let mut rows = Vec::new();
        let n = self.cfg.fft_len;
        let mut start = 0;
        while self.buf.len() - start >= n {
            let t = self.buf_time + (start + n / 2) as f64 / SAMPLE_RATE as f64;
            rows.push(self.row(start, t));
            start += self.cfg.hop;
        }
        if start > 0 {
            let start = start.min(self.buf.len());
            self.buf.drain(..start);
            self.buf_time += start as f64 / SAMPLE_RATE as f64;
        }
        rows
    }

    fn row(&mut self, start: usize, time: f64) -> WaterfallRow {
        let n = self.cfg.fft_len;
        for (k, (x, w)) in self.buf[start..start + n].iter().zip(&self.window).enumerate() {
            self.work[k] = Complex32::new(x * w, 0.0);
        }
        self.fft.process_with_scratch(&mut self.work, &mut self.scratch);
        // White noise of variance s^2 has E|X_k|^2 = s^2 * sum(w^2), so this reads s^2.
        let bins = (self.first_bin..self.first_bin + self.nbins)
            .map(|k| encode_db(self.work[k].norm_sqr() / self.win_power))
            .collect();
        WaterfallRow { time, start_hz: self.start_hz(), bin_hz: self.bin_hz(), bins }
    }
}

/// `round(2 * 10 log10(p))`, clamped to a byte.
fn encode_db(p: f32) -> u8 {
    if p <= 1.0 {
        return 0;
    }
    (20.0 * p.log10()).round().clamp(0.0, 255.0) as u8
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tone(freq: f32, amp: f32, len: usize) -> Vec<f32> {
        (0..len)
            .map(|i| amp * (2.0 * std::f32::consts::PI * freq * i as f32 / SAMPLE_RATE).sin())
            .collect()
    }

    /// Deterministic uniform noise in [-a, a) (variance a^2 / 3).
    fn noise(a: f32, len: usize) -> Vec<f32> {
        let mut s: u32 = 0x1234_5678;
        (0..len)
            .map(|_| {
                s ^= s << 13;
                s ^= s >> 17;
                s ^= s << 5;
                (s as f32 / u32::MAX as f32 * 2.0 - 1.0) * a
            })
            .collect()
    }

    #[test]
    fn a_tone_peaks_in_its_bin() {
        let mut wf = Waterfall::new(WaterfallConfig::default());
        let rows = wf.push(&tone(1500.0, 1000.0, 12_000), 0.0);
        assert!(!rows.is_empty());
        for r in &rows {
            let (peak, _) = r.bins.iter().enumerate().max_by_key(|(_, v)| **v).unwrap();
            let f = r.start_hz + peak as f32 * r.bin_hz;
            assert!((f - 1500.0).abs() <= r.bin_hz, "peak at {f} Hz");
        }
    }

    #[test]
    fn noise_reads_its_variance() {
        let mut wf = Waterfall::new(WaterfallConfig::default());
        let a = 1000.0;
        let rows = wf.push(&noise(a, 12_000 * 5), 0.0);
        let want_db = 10.0 * (a * a / 3.0).log10();
        let mean_db = rows.iter().flat_map(|r| r.bins[10..].iter()).map(|&b| b as f32 / 2.0).sum::<f32>()
            / rows.iter().map(|r| r.bins.len() - 10).sum::<usize>() as f32;
        // The mean of dB values sits ~2.5 dB below the dB of the mean power for a chi-squared
        // (2 dof) distribution, so allow for that bias.
        assert!((mean_db + 2.5 - want_db).abs() < 1.0, "mean {mean_db} dB, want ~{want_db} dB");
    }

    #[test]
    fn rows_do_not_depend_on_chunking() {
        let audio = noise(500.0, 12_000 * 3);
        let mut whole = Waterfall::new(WaterfallConfig::default());
        let a = whole.push(&audio, 100.0);

        let mut chunked = Waterfall::new(WaterfallConfig::default());
        let mut b = Vec::new();
        let mut pos = 0;
        for (i, len) in [1, 777, 1920, 3839, 4000, 5].iter().cycle().enumerate() {
            if pos >= audio.len() {
                break;
            }
            let end = (pos + len + i).min(audio.len());
            b.extend(chunked.push(&audio[pos..end], 100.0 + pos as f64 / 12_000.0));
            pos = end;
        }
        assert_eq!(a.len(), b.len());
        for (x, y) in a.iter().zip(&b) {
            assert_eq!(x.bins, y.bins);
            assert!((x.time - y.time).abs() < 1e-9);
        }
    }

    #[test]
    fn row_rate_and_times() {
        let cfg = WaterfallConfig::default();
        let mut wf = Waterfall::new(cfg.clone());
        let rows = wf.push(&vec![0.0; 12_000 * 15], 1_700_000_010.0);
        // (N - fft_len) / hop + 1 rows from N samples.
        assert_eq!(rows.len(), (12_000 * 15 - cfg.fft_len) / cfg.hop + 1);
        assert!((rows[0].time - (1_700_000_010.0 + 0.16)).abs() < 1e-6, "centre of first window");
        assert!((rows[1].time - rows[0].time - 0.16).abs() < 1e-6, "one hop apart");
    }

    #[test]
    fn a_time_jump_restarts_the_window() {
        let mut wf = Waterfall::new(WaterfallConfig::default());
        assert!(wf.push(&vec![0.0; 3000], 0.0).is_empty());
        // 10 s later: the 3000 buffered samples must not be glued to this audio.
        let rows = wf.push(&vec![0.0; 3840], 10.0);
        assert_eq!(rows.len(), 1);
        assert!((rows[0].time - 10.16).abs() < 1e-9);
    }

    #[test]
    fn frame_layout() {
        let row = WaterfallRow { time: 1.5, start_hz: 100.0, bin_hz: 3.125, bins: vec![7, 8, 9] };
        let f = row.encode();
        assert_eq!(f.len(), FRAME_HEADER_LEN + 3);
        assert_eq!(&f[..4], &[FRAME_WATERFALL, FRAME_VERSION, 3, 0]);
        assert_eq!(f64::from_le_bytes(f[4..12].try_into().unwrap()), 1.5);
        assert_eq!(f32::from_le_bytes(f[12..16].try_into().unwrap()), 100.0);
        assert_eq!(f32::from_le_bytes(f[16..20].try_into().unwrap()), 3.125);
        assert_eq!(&f[20..], &[7, 8, 9]);
    }
}
