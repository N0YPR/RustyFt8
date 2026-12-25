// SPDX-FileCopyrightText: 2026 John Rudolf Lewis (N0YPR)
// SPDX-License-Identifier: GPL-3.0-or-later
//! Against the real PSKReporter (network). Ignored by default: run with
//! `cargo test -p rustyft8-server --test pskreporter_live -- --ignored`, at most once per
//! five minutes, as PSKReporter asks.
#![cfg(feature = "pskreporter")]

#[test]
#[ignore]
fn query_who_heard_a_busy_station() {
    let call = std::env::var("PSK_CALL").unwrap_or_else(|_| "W1AW".into());
    let spots = rustyft8_server::pskreporter::query::query_heard_by(&call, 60).expect("query works over HTTPS");
    eprintln!("{} stations heard {call} in the last hour", spots.len());
    for s in spots.iter().take(5) {
        eprintln!("  {} {} {} dB {} Hz {}", s.call, s.grid, s.snr, s.freq, s.mode);
        assert!(!s.call.is_empty());
    }
}
