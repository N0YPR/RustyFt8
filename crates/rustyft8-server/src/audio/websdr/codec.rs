// SPDX-FileCopyrightText: 2026 John Rudolf Lewis (N0YPR)
// SPDX-License-Identifier: GPL-3.0-or-later
//! The WebSDR audio stream: tagged items in each websocket frame.
//!
//! * `0x81 hi lo` - the sample rate, Hz (0: the server stopped sending).
//! * `0x82 hi lo` - the step scale for compressed blocks.
//! * `0x83 f` - flags: bit 4 chooses the predictor's faster adaptation and no integrator.
//! * `0x80` then 128 bytes - 128 samples, G.711 A-law. The predictor starts afresh.
//! * `0x84` - 128 samples of silence. The predictor starts afresh.
//! * `0x85` then 6 bytes - the receiver's true frequency (ignored here).
//! * `0xF0`..`0xFF` then 1 byte - the S-meter, 12 bits.
//! * A compressed block of 128 samples starts at a byte `0x90`..`0xDF`, whose high nibble sets
//!   the step size and whose low nibble is already data, or at any byte below `0x80` (bit 7 is
//!   the marker, the other 7 bits data), keeping the last step size. Each sample is a residual:
//!   a unary-coded high part (or an escape with an 8-bit literal), then a few low bits and a
//!   sign, MSB first. A 20-tap adaptive predictor turns residuals back into audio.
//!
//! The arithmetic is done as the reference player does it (in JavaScript numbers, with 32-bit
//! integer conversions where it shifts), since any rounding difference would build up in the
//! predictor. Only the predictor's state carries over from one frame to the next.

/// What a frame held, in order.
#[derive(Clone, Debug, PartialEq)]
pub enum Event {
    /// Decoded audio at the current sample rate.
    Samples(Vec<i16>),
    /// The sample rate changed, Hz; 0 means the server stopped the audio.
    Rate(u32),
    /// The S-meter, in the server's units (12 bits).
    Smeter(u16),
}

const BLOCK: usize = 128;
const TAPS: usize = 20;

/// G.711 A-law to 16-bit linear (ITU-T G.711), as the stream's uncompressed blocks use.
fn alaw(code: u8) -> i16 {
    let a = code ^ 0x55;
    let seg = ((a >> 4) & 7) as i32;
    let mut t = (((a & 0x0f) as i32) << 4) + 8;
    if seg >= 1 {
        t += 0x100;
    }
    if seg > 1 {
        t <<= seg - 1;
    }
    (if a & 0x80 != 0 { t } else { -t }) as i16
}

/// A JavaScript number to a 32-bit integer (ECMAScript ToInt32).
fn to_i32(x: f64) -> i32 {
    if !x.is_finite() {
        return 0;
    }
    x.trunc().rem_euclid(4_294_967_296.0) as u64 as u32 as i32
}

/// A JavaScript number stored in an `Int16Array`.
fn to_i16(x: f64) -> i16 {
    if !x.is_finite() {
        return 0;
    }
    x.trunc().rem_euclid(65_536.0) as u32 as u16 as i16
}

/// Decodes the stream, frame by frame.
#[derive(Clone, Debug)]
pub struct Decoder {
    /// Predictor coefficients and history (newest first).
    coef: [f64; TAPS],
    hist: [f64; TAPS],
    /// The integrator (off when `flags` bit 4 is set).
    integ: f64,
    /// Step size (1..=5), from the last block tag.
    step: i32,
    /// Step scale, from `0x82`.
    scale: f64,
    /// Flags, from `0x83`.
    flags: u8,
    rate: u32,
}

impl Default for Decoder {
    fn default() -> Self {
        Decoder { coef: [0.0; TAPS], hist: [0.0; TAPS], integ: 0.0, step: 0, scale: 0.0, flags: 0, rate: 0 }
    }
}

impl Decoder {
    pub fn new() -> Decoder {
        Decoder::default()
    }

    /// The sample rate last announced, Hz (0 before it is).
    pub fn rate(&self) -> u32 {
        self.rate
    }

    fn reset_predictor(&mut self) {
        self.coef = [0.0; TAPS];
        self.hist = [0.0; TAPS];
        self.integ = 0.0;
    }

    /// Decode one websocket frame.
    pub fn push(&mut self, t: &[u8]) -> Vec<Event> {
        let at = |i: usize| -> u8 { t.get(i).copied().unwrap_or(0) };
        let mut out: Vec<Event> = Vec::new();
        let mut samples: Vec<i16> = Vec::new();
        let flush = |samples: &mut Vec<i16>, out: &mut Vec<Event>| {
            if !samples.is_empty() {
                out.push(Event::Samples(std::mem::take(samples)));
            }
        };
        let mut n = 0usize;
        while n < t.len() {
            let b = t[n];
            // Where a compressed block starts: its first data bit within byte `n`.
            let mut bit: Option<u32> = None;
            if b & 0xf0 == 0xf0 {
                flush(&mut samples, &mut out);
                out.push(Event::Smeter(256 * (b & 15) as u16 + at(n + 1) as u16));
                n += 1;
            } else if b == 0x80 {
                samples.extend((0..BLOCK).map(|s| alaw(at(n + 1 + s))));
                n += BLOCK;
                self.reset_predictor();
            } else if (0x90..=0xdf).contains(&b) {
                self.step = 14 - (b >> 4) as i32;
                bit = Some(4);
            } else if b & 0x80 == 0 {
                bit = Some(1);
            } else if b == 0x81 {
                flush(&mut samples, &mut out);
                self.rate = 256 * at(n + 1) as u32 + at(n + 2) as u32;
                out.push(Event::Rate(self.rate));
                n += 2;
            } else if b == 0x82 {
                self.scale = (256 * at(n + 1) as u32 + at(n + 2) as u32) as f64;
                n += 2;
            } else if b == 0x83 {
                self.flags = at(n + 1);
                n += 1;
            } else if b == 0x84 {
                samples.extend(std::iter::repeat_n(0, BLOCK));
                self.reset_predictor();
            } else if b == 0x85 {
                n += 6;
            }
            if let Some(start) = bit {
                n = self.block(t, n, start, &mut samples);
            }
            n += 1;
        }
        flush(&mut samples, &mut out);
        out
    }

    /// Decode a compressed block of 128 samples starting at bit `r` of byte `n`; returns the
    /// index of the last byte it used.
    fn block(&mut self, t: &[u8], mut n: usize, mut r: u32, out: &mut Vec<i16>) -> usize {
        let at = |i: usize| -> u32 { t.get(i).copied().unwrap_or(0) as u32 };
        let re = self.step;
        // The stream only gives steps 1..=5; anything else would be a broken stream.
        if !(1..=5).contains(&re) {
            return t.len();
        }
        let adapt = if self.flags & 16 != 0 { 12 } else { 14 };
        // Residual sizes above which the low bits carry one or two fewer bits, by step.
        const THRESH: [i32; 8] = [999, 999, 8, 4, 2, 1, 99, 99];
        for _ in 0..BLOCK {
            let mut i: i32 = (at(n + 3) | at(n + 2) << 8 | at(n + 1) << 16 | at(n) << 24) as i32;
            let mut limit = 15 - re;
            let mut used: i32 = 0;
            i = i.wrapping_shl(r);
            if i != 0 {
                while (i as u32) & 0x8000_0000 == 0 && used < limit {
                    i = i.wrapping_shl(1);
                    used += 1;
                }
            }
            // The high part: unary (zeros, then a one), or an escape with 8 literal bits.
            let high = if used < limit {
                limit = used;
                used += 1;
                i = i.wrapping_shl(1);
                limit
            } else {
                let v = (i >> 24) & 255;
                used += 8;
                i = i.wrapping_shl(8);
                v
            };
            let mut fewer = 0;
            if high >= THRESH[re as usize] {
                fewer += 1;
            }
            if high >= THRESH[(re - 1) as usize] {
                fewer += 1;
            }
            if re - 1 < fewer {
                fewer = re - 1;
            }
            let mut c: i32 = (((i >> 16) & 0xffff) >> (17 - re)) & (-1i32).wrapping_shl(fewer as u32);
            c += high << (re - 1);
            if i & 1i32.wrapping_shl((32 - re + fewer) as u32) != 0 {
                c |= (1 << fewer) - 1;
                c = !c;
            }
            r += (used + re - fewer) as u32;
            while r >= 8 {
                n += 1;
                r -= 8;
            }
            // Prediction from the history, rounded towards zero.
            let mut p: f64 = 0.0;
            for s in 0..TAPS {
                p += self.coef[s] * self.hist[s];
            }
            let p = to_i32(p);
            let p = if p >= 0 { p >> 12 } else { p.wrapping_add(4095) >> 12 };
            let d = c as f64 * self.scale + self.scale / 2.0;
            let e = to_i32(d) >> 4;
            for s in (0..TAPS).rev() {
                let decay = (to_i32(self.coef[s]) >> 7) as f64;
                self.coef[s] += -decay + (to_i32(self.hist[s] * e as f64) >> adapt) as f64;
                if s != 0 {
                    self.hist[s] = self.hist[s - 1];
                }
            }
            self.hist[0] = p as f64 + d;
            let v = self.hist[0] + (to_i32(self.integ) >> 4) as f64;
            self.integ = if self.flags & 16 != 0 { 0.0 } else { self.integ + (to_i32(self.hist[0]) << 4 >> 3) as f64 };
            out.push(to_i16(v));
        }
        if r == 0 {
            n -= 1;
        }
        n
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_law_is_g711() {
        // Spot values of ITU-T G.711 A-law decoding.
        assert_eq!(alaw(0x00), -5504);
        assert_eq!(alaw(0x01), -5248);
        assert_eq!(alaw(0x55), -8);
        assert_eq!(alaw(0xd5), 8);
        assert_eq!(alaw(0x2a), -32256);
        assert_eq!(alaw(0xaa), 32256);
        assert_eq!(alaw(0x80), 5504);
    }

    #[test]
    fn numbers_convert_as_javascript_does() {
        assert_eq!(to_i32(2_147_483_648.0), -2_147_483_648);
        assert_eq!(to_i32(-1.5), -1);
        assert_eq!(to_i32(4_294_967_297.0), 1);
        assert_eq!(to_i16(32_768.0), -32_768);
        assert_eq!(to_i16(-3.9), -3);
        assert_eq!(to_i16(f64::NAN), 0);
    }

    #[test]
    fn rate_silence_a_law_and_the_s_meter() {
        let mut d = Decoder::new();
        let mut f = vec![0x81, 0x1f, 0x40, 0x82, 0x00, 0x80, 0x83, 0x10, 0x84, 0xf1, 0x23, 0x80];
        f.extend(std::iter::repeat_n(0xd5u8, 128));
        let ev = d.push(&f);
        assert_eq!(ev[0], Event::Rate(8000));
        assert_eq!(d.rate(), 8000);
        let Event::Samples(s) = &ev[1] else { panic!("{ev:?}") };
        assert_eq!(s.len(), 128);
        assert!(s.iter().all(|&v| v == 0), "silence");
        assert_eq!(ev[2], Event::Smeter(256 + 0x23));
        let Event::Samples(s) = &ev[3] else { panic!("{ev:?}") };
        assert_eq!(s, &vec![8i16; 128], "A-law block");
        assert_eq!(ev.len(), 4);
    }

    #[test]
    fn a_compressed_block_gives_128_samples_and_the_next_item_follows() {
        let mut d = Decoder::new();
        // Step 1 (tag 0xD_): each residual of 0 is '1' (unary high part 0) then a sign bit '0',
        // two bits a sample. The tag's low nibble holds the first two, then 31.5 bytes of
        // 0xAA the other 126; the S-meter follows in the next whole byte.
        let mut f = vec![0x82, 0x00, 0x80, 0x83, 0x10, 0xda];
        f.extend(std::iter::repeat_n(0xaau8, 32));
        f.extend([0xf0, 0x07]);
        let ev = d.push(&f);
        let n: usize = ev.iter().map(|e| if let Event::Samples(s) = e { s.len() } else { 0 }).sum();
        assert_eq!(n, 128);
        assert!(ev.contains(&Event::Smeter(7)), "{ev:?}");
    }

    #[test]
    fn nonsense_never_panics() {
        let mut d = Decoder::new();
        let mut x: u32 = 12345;
        for len in [0usize, 1, 2, 3, 7, 50, 300, 2000] {
            let f: Vec<u8> = (0..len)
                .map(|_| {
                    x = x.wrapping_mul(1_103_515_245).wrapping_add(12345);
                    (x >> 16) as u8
                })
                .collect();
            let _ = d.push(&f);
        }
        let _ = d.push(&[0x90]);
        let _ = d.push(&[0x00]);
    }
}
