// SPDX-FileCopyrightText: 2026 John Rudolf Lewis (N0YPR)
// SPDX-License-Identifier: GPL-3.0-or-later
//! Keying the transmitter.

/// A PTT failure (the radio did not answer, the port went away, ...).
#[derive(Clone, Debug, PartialEq)]
pub struct PttError(pub String);

impl std::fmt::Display for PttError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "PTT: {}", self.0)
    }
}

impl std::error::Error for PttError {}

/// Puts the radio into and out of transmit.
pub trait Ptt: Send {
    /// Key (`true`) or unkey (`false`) the transmitter. Unkeying must be safe to call when
    /// already unkeyed, and is attempted even after an error.
    fn set(&mut self, transmit: bool) -> Result<(), PttError>;

    /// A human-readable description, for logs and the UI.
    fn describe(&self) -> String;
}

/// No PTT control: the radio's VOX keys it when audio arrives. The simplest setup, and the
/// least precise (VOX adds its own delay and hang time).
#[derive(Clone, Copy, Debug, Default)]
pub struct Vox;

impl Ptt for Vox {
    fn set(&mut self, _transmit: bool) -> Result<(), PttError> {
        Ok(())
    }

    fn describe(&self) -> String {
        "VOX (no PTT control)".into()
    }
}
