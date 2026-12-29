// SPDX-FileCopyrightText: 2026 John Rudolf Lewis (N0YPR)
// SPDX-License-Identifier: GPL-3.0-or-later
//! Message to transmit audio.

use rustyft8::{gen_wave, pack77, tones_from_bits, unpack77, Context};

/// FT8 audio length: 79 symbols of 1920 samples at 12 kHz (12.64 s).
pub const FT8_SAMPLES: usize = 79 * 1920;

/// Why a transmission cannot be made.
#[derive(Clone, Debug, PartialEq)]
pub enum TxError {
    /// The message would not go out as written (too long for free text, an invalid callsign
    /// or report, ...). Holds the text and what it would have been sent as.
    Message { text: String, would_send: Option<String> },
    /// The audio frequency is outside 0-5000 Hz (as WSJT-X allows) or not a number.
    Freq(f32),
}

impl std::fmt::Display for TxError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            TxError::Message { text, would_send: Some(s) } => {
                write!(f, "{text:?} cannot be sent as written: it would go out as {s:?}")
            }
            TxError::Message { text, would_send: None } => write!(f, "{text:?} cannot be encoded"),
            TxError::Freq(hz) => write!(f, "transmit frequency {hz} Hz is outside 0-5000 Hz"),
        }
    }
}

impl std::error::Error for TxError {}

/// The FT8 waveform for `message` with tone 0 at `freq` Hz: 12 kHz, peak amplitude 1.0,
/// [`FT8_SAMPLES`] long, ramped at both ends as WSJT-X does.
///
/// The message is packed and unpacked again, and refused unless it comes back exactly as given
/// (after upper-casing and collapsing spaces). Without that check an over-long message would
/// silently go out as truncated free text.
pub fn ft8_waveform(message: &str, freq: f32) -> Result<Vec<f32>, TxError> {
    if !freq.is_finite() || !(0.0..=5000.0).contains(&freq) {
        return Err(TxError::Freq(freq));
    }
    let want = message.to_uppercase().split_whitespace().collect::<Vec<_>>().join(" ");
    let mut ctx = Context::new();
    let packed = pack77(&want, &mut ctx);
    let back = unpack77(&packed.bits, false, &mut ctx);
    if back.as_deref().map(str::trim) != Some(want.as_str()) {
        return Err(TxError::Message { text: message.to_string(), would_send: back });
    }
    Ok(gen_wave(&tones_from_bits(&packed.bits), freq as f64))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn standard_messages_encode() {
        for m in ["CQ N0YPR DN70", "K1ABC N0YPR -12", "N0YPR K1ABC R+05", "K1ABC N0YPR RR73", "cq  n0ypr   dn70"] {
            let w = ft8_waveform(m, 1500.0).unwrap_or_else(|e| panic!("{m}: {e}"));
            assert_eq!(w.len(), FT8_SAMPLES);
            assert!(w.iter().all(|s| s.abs() <= 1.0 + 1e-6));
        }
    }

    #[test]
    fn short_free_text_is_fine_but_long_is_refused() {
        assert!(ft8_waveform("TNX 73 GL", 1500.0).is_ok());
        let err = ft8_waveform("THIS IS FAR TOO LONG FOR FT8", 1500.0).unwrap_err();
        match &err {
            TxError::Message { would_send: Some(s), .. } => assert!(s.len() <= 13, "truncated to {s:?}"),
            e => panic!("unexpected {e:?}"),
        }
        assert!(err.to_string().contains("cannot be sent as written"));
    }

    #[test]
    fn frequency_range() {
        assert_eq!(ft8_waveform("CQ N0YPR DN70", -1.0), Err(TxError::Freq(-1.0)));
        assert_eq!(ft8_waveform("CQ N0YPR DN70", 6000.0), Err(TxError::Freq(6000.0)));
        assert!(ft8_waveform("CQ N0YPR DN70", f32::NAN).is_err());
    }
}
