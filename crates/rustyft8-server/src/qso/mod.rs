// SPDX-FileCopyrightText: 2026 John Rudolf Lewis (N0YPR)
// SPDX-License-Identifier: GPL-3.0-or-later
//! QSO automation: turns decoded messages into the next message to transmit.
//!
//! The *policy* layer on top of the [`rustyft8`] decoder: which station to work, when to reply
//! and when to give up. It owns no audio, clock, radio or UI, so it stays testable on its own.
//!
//! The logic follows WSJT-X's auto-sequencer (`auto_sequence`, `processMessage`, `genStdMsgs`
//! in `mainwindow.cpp`) for standard FT8 QSOs, restructured as a testable state machine that
//! owns no audio, clock, radio or UI.
//!
//! # Typical use
//!
//! ```no_run
//! use rustyft8_server::qso::{QsoConfig, QsoEngine, Rx, Select};
//! use rustyft8::stream::{Stage, StreamDecoder};
//! # use rustyft8::Params;
//! # let mut stream = StreamDecoder::new(Params::default());
//! # let (chunk, t0) = (vec![0f32; 1000], 0.0);
//! let mut qso = QsoEngine::new(QsoConfig {
//!     my_call: "K1ABC".into(),
//!     my_grid: "FN42".into(),
//!     reply_to_my_cq: Some(Select::MaxSnr), // when I call CQ, answer the strongest reply
//!     answer_cqs: None,                     // or Some(..) to auto-answer others' CQs
//!     ..QsoConfig::default()
//! });
//! for ev in stream.push(&chunk, t0) {
//!     let rx: Vec<Rx> = ev.decodes.iter().map(|d| Rx::from_decoded(d, ev.slot_start)).collect();
//!     let _events = qso.on_decodes(&rx);          // may log a QSO, stop TX, ...
//!     // Keep the decoder in step (AP decoding of the partner's replies):
//!     let (decoder, params) = stream.decoder_and_params_mut();
//!     qso.apply_to_decoder(decoder, params);
//! }
//! // Shortly before each slot boundary:
//! let next_slot_start = 1_700_000_015.0;
//! if let (Some(plan), _events) = qso.tx_for_slot(next_slot_start) {
//!     // encode plan.message, play it at plan.freq starting 0.5 s into the slot
//!     let _ = plan;
//! }
//! ```
//!
//! # Timing
//! Replies go out in the slot after the one that carried the message, so a decode arriving
//! at the ~14.4 s final event leaves about 0.6 s before the next slot starts. WSJT-X tolerates
//! starting up to 0.75 s late; decodes from the early event give more room.

mod engine;
mod messages;
mod parse;

pub use engine::{
    Progress, QsoConfig, QsoEngine, QsoEvent, QsoRecord, Rx, Select, StopReason, TxPlan,
};
pub use messages::gen_std_msgs;
pub use parse::{
    base_call, grid_center, grid_distance_km, is_grid4, looks_like_call, parse, std_call_gui,
    Parsed, Tail,
};

#[cfg(test)]
mod tests;
