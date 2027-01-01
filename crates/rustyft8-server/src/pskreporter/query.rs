// SPDX-FileCopyrightText: 2026 John Rudolf Lewis (N0YPR)
// SPDX-License-Identifier: GPL-3.0-or-later
//! Who heard us: PSKReporter's query API (`retrieve.pskreporter.info`, HTTPS, XML).
//!
//! PSKReporter asks clients to query no more than once every five minutes; [`Monitor`] never
//! does. The window asked for is configurable (default 10 minutes, at most 24 hours).

use crate::qso::grid_center;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

/// Shortest time between queries, as PSKReporter requests.
pub const MIN_QUERY_GAP: Duration = Duration::from_secs(300);
/// Default window: reports of us from the last 10 minutes.
pub const DEFAULT_MINUTES: u32 = 10;

/// A station that reported hearing us.
#[derive(Clone, Debug, PartialEq)]
#[cfg_attr(feature = "web", derive(serde::Serialize))]
pub struct HeardBy {
    pub call: String,
    pub grid: String,
    /// SNR they measured, dB.
    pub snr: i32,
    /// RF frequency they heard us on, Hz.
    pub freq: u64,
    pub mode: String,
    /// When, Unix seconds.
    pub time: i64,
    /// Map position: the centre of their grid.
    pub lat: Option<f64>,
    pub lon: Option<f64>,
}

/// One query's outcome, for the UI.
#[derive(Clone, Debug, PartialEq)]
#[cfg_attr(feature = "web", derive(serde::Serialize))]
pub struct HeardReport {
    /// Our callsign, as queried.
    pub call: String,
    /// When the query was made, Unix seconds.
    pub generated: i64,
    /// The window asked for, minutes.
    pub minutes: u32,
    pub spots: Vec<HeardBy>,
    /// Why the query failed (spots are then the last good ones).
    pub error: Option<String>,
}

/// Parse the XML PSKReporter returns, keeping the reports of `call` being heard (we are the
/// sender, they are the receiver), newest report per receiving station.
pub fn parse_heard_by(xml: &str, call: &str) -> Vec<HeardBy> {
    let call = call.to_uppercase();
    let mut best: std::collections::HashMap<String, HeardBy> = std::collections::HashMap::new();
    for chunk in xml.split("<receptionReport ").skip(1) {
        let rec = &chunk[..chunk.find('>').unwrap_or(chunk.len())];
        let attr = |k: &str| -> Option<String> {
            let key = format!("{k}=\"");
            let i = rec.find(&key)? + key.len();
            Some(rec[i..i + rec[i..].find('"')?].to_string())
        };
        if attr("senderCallsign").map(|s| s.to_uppercase()) != Some(call.clone()) {
            continue;
        }
        let Some(rx) = attr("receiverCallsign") else { continue };
        let grid: String = attr("receiverLocator").unwrap_or_default().chars().take(6).collect();
        let pos = grid_center(&grid);
        let h = HeardBy {
            call: rx.to_uppercase(),
            snr: attr("sNR").and_then(|v| v.parse().ok()).unwrap_or(0),
            freq: attr("frequency").and_then(|v| v.parse().ok()).unwrap_or(0),
            mode: attr("mode").unwrap_or_default(),
            time: attr("flowStartSeconds").and_then(|v| v.parse().ok()).unwrap_or(0),
            lat: pos.map(|p| p.0),
            lon: pos.map(|p| p.1),
            grid,
        };
        match best.get(&h.call) {
            Some(old) if old.time >= h.time => {}
            _ => {
                best.insert(h.call.clone(), h);
            }
        }
    }
    let mut v: Vec<HeardBy> = best.into_values().collect();
    v.sort_by_key(|h| std::cmp::Reverse(h.time));
    v
}

/// Ask PSKReporter who heard `call` in the last `minutes` (blocking; respect
/// [`MIN_QUERY_GAP`] yourself, or use [`Monitor`]).
pub fn query_heard_by(call: &str, minutes: u32) -> Result<Vec<HeardBy>, String> {
    // ring, not rustls' default aws-lc-rs: it cross-compiles more simply for a Pi. rustls marks it
    // deprecated only for lacking post-quantum key exchange, which does not matter for fetching
    // public spot reports.
    #[allow(deprecated)]
    let _ = rustls::crypto::ring::default_provider().install_default();
    let url = format!(
        "https://retrieve.pskreporter.info/query?senderCallsign={}&flowStartSeconds=-{}&rronly=1&noactive=1",
        call.to_uppercase(),
        60 * minutes.clamp(1, 1440)
    );
    // Trust what the operating system trusts (not a built-in list), so a network that
    // intercepts HTTPS with its own certificate authority - corporate, school - still works.
    let tls = ureq::tls::TlsConfig::builder().root_certs(ureq::tls::RootCerts::PlatformVerifier).build();
    let agent: ureq::Agent =
        ureq::Agent::config_builder().timeout_global(Some(Duration::from_secs(30))).tls_config(tls).build().into();
    let xml = agent
        .get(&url)
        .header("User-Agent", "RustyFT8")
        .call()
        .map_err(|e| format!("PSKReporter: {e}"))?
        .body_mut()
        .read_to_string()
        .map_err(|e| format!("PSKReporter: {e}"))?;
    Ok(parse_heard_by(&xml, call))
}

fn unix_now() -> i64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_secs() as i64).unwrap_or(0)
}

/// Queries PSKReporter for who heard us every five minutes, on a thread of its own, and hands
/// each result to a callback. Reports older than the window are dropped from what is kept.
///
/// Dropping it stops the thread (within half a second; a query under way finishes first, and
/// its result is not reported).
pub struct Monitor {
    last: Arc<Mutex<Option<HeardReport>>>,
    stop: Arc<std::sync::atomic::AtomicBool>,
}

impl Drop for Monitor {
    fn drop(&mut self) {
        self.stop.store(true, std::sync::atomic::Ordering::SeqCst);
    }
}

impl Monitor {
    /// Start. `call` gives our callsign when asked (None or empty: wait for one);
    /// `on_report` receives each query's outcome.
    pub fn start(
        minutes: u32,
        call: impl Fn() -> Option<String> + Send + 'static,
        on_report: impl Fn(&HeardReport) + Send + 'static,
    ) -> Monitor {
        Self::start_with(minutes, MIN_QUERY_GAP, call, on_report, query_heard_by)
    }

    /// As [`start`](Self::start), with the gap between queries and the query itself given
    /// (for tests).
    pub fn start_with(
        minutes: u32,
        gap: Duration,
        call: impl Fn() -> Option<String> + Send + 'static,
        on_report: impl Fn(&HeardReport) + Send + 'static,
        query: impl Fn(&str, u32) -> Result<Vec<HeardBy>, String> + Send + 'static,
    ) -> Monitor {
        let minutes = minutes.clamp(1, 1440);
        let last: Arc<Mutex<Option<HeardReport>>> = Arc::new(Mutex::new(None));
        let keep = last.clone();
        let stop = Arc::new(std::sync::atomic::AtomicBool::new(false));
        let stopped = stop.clone();
        let stopping = move || stopped.load(std::sync::atomic::Ordering::SeqCst);
        std::thread::Builder::new()
            .name("pskreporter-query".into())
            .spawn(move || {
                let mut queried: Option<Instant> = None;
                while !stopping() {
                    let me = call().map(|c| c.trim().to_uppercase()).filter(|c| !c.is_empty());
                    if let (Some(me), true) = (me, queried.is_none_or(|t| t.elapsed() >= gap)) {
                        queried = Some(Instant::now());
                        let now = unix_now();
                        let report = match query(&me, minutes) {
                            Ok(spots) => HeardReport { call: me, generated: now, minutes, spots, error: None },
                            Err(e) => {
                                // Keep the last good spots, still inside the window.
                                let spots = keep.lock().unwrap().as_ref().filter(|r| r.call == me).map(|r| r.spots.clone()).unwrap_or_default();
                                let spots = spots.into_iter().filter(|s| now - s.time <= 60 * minutes as i64).collect();
                                HeardReport { call: me, generated: now, minutes, spots, error: Some(e) }
                            }
                        };
                        if stopping() {
                            return;
                        }
                        *keep.lock().unwrap() = Some(report.clone());
                        on_report(&report);
                    }
                    std::thread::sleep(Duration::from_millis(500).min(gap));
                }
            })
            .expect("spawn pskreporter thread");
        Monitor { last, stop }
    }

    /// The latest outcome.
    pub fn last(&self) -> Option<HeardReport> {
        self.last.lock().unwrap().clone()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const XML: &str = r#"<?xml version="1.0"?>
<receptionReports >
  <receptionReport receiverCallsign="K1ABC" receiverLocator="FN42ab" senderCallsign="N0YPR" senderLocator="DN70" frequency="14075123" flowStartSeconds="1766448000" mode="FT8" isSender="1" senderDXCC="United States" sNR="-12" />
  <receptionReport receiverCallsign="K1ABC" receiverLocator="FN42ab" senderCallsign="N0YPR" senderLocator="DN70" frequency="14075123" flowStartSeconds="1766448060" mode="FT8" sNR="-8" />
  <receptionReport receiverCallsign="DL1XYZ" receiverLocator="JO62" senderCallsign="N0YPR" frequency="14075200" flowStartSeconds="1766447900" mode="FT8" sNR="-20" />
  <receptionReport receiverCallsign="N0YPR" receiverLocator="DN70" senderCallsign="W9XYZ" frequency="14075000" flowStartSeconds="1766448000" mode="FT8" sNR="0" />
  <lastSequenceNumber value="1"/>
</receptionReports>"#;

    #[test]
    fn parses_who_heard_us_newest_per_station() {
        let v = parse_heard_by(XML, "n0ypr");
        assert_eq!(v.len(), 2, "K1ABC once, DL1XYZ, not the report of us hearing W9XYZ");
        assert_eq!((v[0].call.as_str(), v[0].snr, v[0].time), ("K1ABC", -8, 1_766_448_060), "newest report kept");
        assert_eq!((v[0].grid.as_str(), v[0].freq, v[0].mode.as_str()), ("FN42ab", 14_075_123, "FT8"));
        assert!(v[0].lat.is_some() && v[0].lon.is_some());
        assert_eq!(v[1].call, "DL1XYZ");
        assert!(parse_heard_by("<receptionReports/>", "N0YPR").is_empty());
    }

    #[test]
    fn the_monitor_waits_for_a_call_respects_the_gap_and_keeps_good_spots_on_error() {
        use std::sync::atomic::{AtomicUsize, Ordering};
        let calls = Arc::new(AtomicUsize::new(0));
        let me: Arc<Mutex<Option<String>>> = Arc::new(Mutex::new(None));
        let reports: Arc<Mutex<Vec<HeardReport>>> = Arc::default();
        let (c, m, r) = (calls.clone(), me.clone(), reports.clone());
        let _mon = Monitor::start_with(
            10,
            Duration::from_millis(300),
            move || m.lock().unwrap().clone(),
            move |rep| r.lock().unwrap().push(rep.clone()),
            move |call, minutes| {
                assert_eq!((call, minutes), ("N0YPR", 10));
                let n = c.fetch_add(1, Ordering::SeqCst);
                let fresh = |call: &str| HeardBy {
                    call: call.into(), grid: "FN42".into(), snr: -10, freq: 14_075_000, mode: "FT8".into(),
                    time: unix_now() - 60, lat: None, lon: None,
                };
                if n == 0 { Ok(vec![fresh("K1ABC"), fresh("DL1XYZ")]) } else { Err("down".into()) }
            },
        );
        std::thread::sleep(Duration::from_millis(400));
        assert_eq!(calls.load(Ordering::SeqCst), 0, "no callsign: no query");
        *me.lock().unwrap() = Some("n0ypr".into());
        std::thread::sleep(Duration::from_millis(900));
        let n = calls.load(Ordering::SeqCst);
        assert!((2..=4).contains(&n), "about one query per gap, got {n}");
        let reps = reports.lock().unwrap();
        assert_eq!(reps[0].spots.len(), 2);
        assert_eq!(reps[1].error.as_deref(), Some("down"));
        assert_eq!(reps[1].spots.len(), reps[0].spots.len(), "last good spots kept on error");
    }

    #[test]
    fn dropping_the_monitor_stops_it() {
        use std::sync::atomic::{AtomicUsize, Ordering};
        let calls = Arc::new(AtomicUsize::new(0));
        let c = calls.clone();
        let mon = Monitor::start_with(
            10,
            Duration::from_millis(50),
            || Some("N0YPR".into()),
            |_| {},
            move |_, _| {
                c.fetch_add(1, Ordering::SeqCst);
                Ok(vec![])
            },
        );
        std::thread::sleep(Duration::from_millis(200));
        assert!(calls.load(Ordering::SeqCst) >= 1);
        drop(mon);
        std::thread::sleep(Duration::from_millis(100));
        let n = calls.load(Ordering::SeqCst);
        std::thread::sleep(Duration::from_millis(300));
        assert_eq!(calls.load(Ordering::SeqCst), n, "no queries once dropped");
    }
}
