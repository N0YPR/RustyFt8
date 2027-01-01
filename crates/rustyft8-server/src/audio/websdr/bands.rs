// SPDX-FileCopyrightText: 2026 John Rudolf Lewis (N0YPR)
// SPDX-License-Identifier: GPL-3.0-or-later
//! The bands a WebSDR offers, from its `/tmp/bandinfo.js`: each band's centre frequency and
//! width (its sample rate), in kHz.

use crate::audio::AudioError;
use std::io::{Read, Write};
use std::net::TcpStream;
use std::time::Duration;

/// One band of a WebSDR.
#[derive(Clone, Debug, PartialEq)]
pub struct Band {
    /// Its number, as the stream is tuned with.
    pub index: usize,
    pub name: String,
    pub center_khz: f64,
    pub width_khz: f64,
}

impl Band {
    pub fn low_khz(&self) -> f64 {
        self.center_khz - self.width_khz / 2.0
    }
    pub fn high_khz(&self) -> f64 {
        self.center_khz + self.width_khz / 2.0
    }
}

/// The bands in a `bandinfo.js`, in order.
pub fn parse(js: &str) -> Vec<Band> {
    // Each band is an object literal: `{ centerfreq: 14150.0, samplerate: 768.0, ... name: '<b>20M</b>', ... }`.
    let number = |part: &str, key: &str| -> Option<f64> {
        let rest = &part[part.find(key)? + key.len()..];
        let rest = rest.trim_start_matches([':', ' ', '\t']);
        let end = rest.find(|c: char| !(c.is_ascii_digit() || c == '.' || c == '-')).unwrap_or(rest.len());
        rest[..end].parse().ok()
    };
    let text = |part: &str, key: &str| -> Option<String> {
        let rest = &part[part.find(key)? + key.len()..];
        let rest = rest.trim_start_matches([':', ' ', '\t']);
        let quote = rest.chars().next().filter(|c| *c == '\'' || *c == '"')?;
        let body = &rest[1..];
        let raw = &body[..body.find(quote)?];
        // Drop HTML tags (names are often bold).
        let mut out = String::new();
        let mut tag = false;
        for c in raw.chars() {
            match c {
                '<' => tag = true,
                '>' => tag = false,
                c if !tag => out.push(c),
                _ => {}
            }
        }
        Some(out.trim().to_string())
    };
    js.split("centerfreq")
        .skip(1)
        .enumerate()
        .filter_map(|(index, part)| {
            let part = format!("centerfreq{part}");
            Some(Band {
                index,
                center_khz: number(&part, "centerfreq")?,
                width_khz: number(&part, "samplerate")?,
                name: text(&part, "name").unwrap_or_else(|| format!("band {index}")),
            })
        })
        .collect()
}

/// The band to tune for `dial_khz` with a passband `width_khz` wide above it: one that holds
/// it all. Why not, listing what there is, if none does.
pub fn band_for(bands: &[Band], dial_khz: f64, width_khz: f64) -> Result<&Band, String> {
    bands
        .iter()
        .find(|b| dial_khz >= b.low_khz() && dial_khz + width_khz <= b.high_khz())
        .ok_or_else(|| {
            let list: Vec<String> = bands.iter().map(|b| format!("{} {:.0}-{:.0}", b.name, b.low_khz(), b.high_khz())).collect();
            format!("this WebSDR does not cover {dial_khz} kHz; it covers (kHz): {}", list.join(", "))
        })
}

/// Fetch `path` from `host:port` over plain HTTP: the body, if the answer is 200.
pub fn http_get(host: &str, port: u16, path: &str) -> Result<String, AudioError> {
    let at = |e: std::io::Error| AudioError::Open(format!("{host}:{port}: {e}"));
    let mut s = TcpStream::connect((host, port)).map_err(at)?;
    s.set_read_timeout(Some(Duration::from_secs(10))).map_err(at)?;
    write!(s, "GET {path} HTTP/1.0\r\nHost: {host}:{port}\r\nUser-Agent: Mozilla/5.0\r\nConnection: close\r\n\r\n").map_err(at)?;
    let mut raw = Vec::new();
    s.read_to_end(&mut raw).map_err(at)?;
    let text = String::from_utf8_lossy(&raw);
    let (head, body) = text.split_once("\r\n\r\n").ok_or_else(|| AudioError::Open(format!("{host}:{port}{path}: not an HTTP answer")))?;
    let status = head.split_whitespace().nth(1).unwrap_or("");
    if status != "200" {
        return Err(AudioError::Open(format!("{host}:{port}{path}: HTTP {status} (is this a WebSDR?)")));
    }
    Ok(body.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    const UTAH: &str = include_str!("../../../tests/data/websdr_bandinfo.js");

    #[test]
    fn a_real_band_list() {
        let b = parse(UTAH);
        let names: Vec<&str> = b.iter().map(|b| b.name.as_str()).collect();
        assert_eq!(names, ["30M", "20M", "17M", "15M", "12M", "10M Lo", "10M Hi", "6M Low"]);
        assert_eq!((b[1].center_khz, b[1].width_khz, b[1].index), (14150.0, 768.0, 1));
    }

    #[test]
    fn the_band_for_a_dial() {
        let b = parse(UTAH);
        assert_eq!(band_for(&b, 14074.0, 3.5).unwrap().name, "20M");
        assert_eq!(band_for(&b, 28074.0, 3.5).unwrap().name, "10M Lo");
        assert_eq!(band_for(&b, 50313.0, 3.5).unwrap().name, "6M Low");
        let e = band_for(&b, 7074.0, 3.5).unwrap_err();
        assert!(e.contains("7074") && e.contains("20M 13766-14534"), "{e}");
    }
}
