// SPDX-FileCopyrightText: 2026 John Rudolf Lewis (N0YPR)
// SPDX-License-Identifier: GPL-3.0-or-later
//! Callsign to country (DXCC entity), from `cty.dat`.
//!
//! `cty.dat` is the Amateur Radio Country Files' prefix table (country-files.com, by AD1C),
//! the one WSJT-X and most loggers use. Each entity is a header line and a list of prefixes:
//!
//! ```text
//! United States:            05:  08:  NA:   37.60:    91.87:     5.0:  K:
//!     AA,AB,...,=AD1C(4)[7],...;
//! ```
//!
//! Header fields: name, CQ zone, ITU zone, continent, latitude, longitude (west positive), UTC
//! offset, primary prefix. A list entry is a prefix, or `=CALL` for one exact callsign, either
//! optionally followed by overrides: `(cq)`, `[itu]`, `<lat/lon>`, `{continent}`, `~utc~`.
//! Entities whose primary prefix starts with `*` are not DXCC entities (WAE or CQ-only) and
//! are skipped, so their calls fall to the DXCC entity they belong to.
//!
//! A copy is built into the binary ([`Cty::bundled`], `data/cty.dat`, MIT-licensed by
//! country-files.com; see `data/cty.dat.LICENSE`), so lookups work offline from the start.
//! `rustyft8 update-cty` saves a newer one to [`default_path`]; [`Cty::best`] uses whichever
//! of the two is newer.

use std::collections::HashMap;
use std::io::{Read, Write};
use std::path::PathBuf;

/// Where `cty.dat` is published (plain HTTP, as WSJT-X fetches it).
pub const CTY_URL: &str = "http://www.country-files.com/bigcty/cty.dat";

/// The default place to keep `cty.dat`: `~/.rustyft8/cty.dat`.
pub fn default_path() -> Option<PathBuf> {
    std::env::var_os("HOME").map(|h| PathBuf::from(h).join(".rustyft8").join("cty.dat"))
}

/// Download the current `cty.dat` from [`CTY_URL`] and check it parses. Returns its text.
pub fn download() -> Result<String, String> {
    let (host, path) = ("www.country-files.com", "/bigcty/cty.dat");
    let mut s = std::net::TcpStream::connect((host, 80)).map_err(|e| format!("{host}: {e}"))?;
    s.set_read_timeout(Some(std::time::Duration::from_secs(30))).ok();
    write!(s, "GET {path} HTTP/1.1\r\nHost: {host}\r\nUser-Agent: rustyft8\r\nConnection: close\r\n\r\n")
        .map_err(|e| e.to_string())?;
    let mut raw = Vec::new();
    s.read_to_end(&mut raw).map_err(|e| e.to_string())?;
    let split = raw.windows(4).position(|w| w == b"\r\n\r\n").ok_or("no HTTP response")?;
    let head = String::from_utf8_lossy(&raw[..split]).to_string();
    let status = head.lines().next().unwrap_or("");
    if !status.contains(" 200") {
        return Err(format!("{CTY_URL}: {status}"));
    }
    let mut body = raw[split + 4..].to_vec();
    if head.to_ascii_lowercase().contains("transfer-encoding: chunked") {
        body = dechunk(&body)?;
    }
    let text = String::from_utf8_lossy(&body).to_string();
    Cty::parse(&text).map_err(|e| format!("downloaded file is not a usable cty.dat: {e}"))?;
    Ok(text)
}

fn dechunk(mut b: &[u8]) -> Result<Vec<u8>, String> {
    let mut out = Vec::new();
    loop {
        let eol = b.windows(2).position(|w| w == b"\r\n").ok_or("bad chunked body")?;
        let size = usize::from_str_radix(String::from_utf8_lossy(&b[..eol]).split(';').next().unwrap_or("").trim(), 16)
            .map_err(|_| "bad chunk size")?;
        b = &b[eol + 2..];
        if size == 0 {
            return Ok(out);
        }
        out.extend_from_slice(b.get(..size).ok_or("truncated chunk")?);
        b = b.get(size + 2..).unwrap_or(&[]);
    }
}

/// What `cty.dat` says about a callsign.
#[derive(Clone, Debug, PartialEq)]
#[cfg_attr(feature = "web", derive(serde::Serialize))]
pub struct Country {
    /// Entity name, e.g. `United States`.
    pub name: String,
    /// Primary prefix, e.g. `K`; with `name`, identifies the DXCC entity.
    pub prefix: String,
    /// `NA`, `SA`, `EU`, `AF`, `AS`, `OC` or `AN`.
    pub continent: String,
    pub cq_zone: u8,
    pub itu_zone: u8,
    /// The entity's reference point (cty.dat's), degrees: latitude north, longitude east.
    pub lat: f64,
    pub lon: f64,
}

#[derive(Clone, Debug)]
struct Entity {
    name: String,
    prefix: String,
    continent: String,
    cq: u8,
    itu: u8,
    lat: f64,
    /// East positive (cty.dat itself writes west positive).
    lon: f64,
}

/// One list entry: the entity it belongs to, and any overrides.
#[derive(Clone, Debug)]
struct Entry {
    entity: usize,
    cq: Option<u8>,
    itu: Option<u8>,
    continent: Option<String>,
}

/// A parsed `cty.dat`.
#[derive(Clone, Debug, Default)]
pub struct Cty {
    entities: Vec<Entity>,
    exact: HashMap<String, Entry>,
    prefixes: HashMap<String, Entry>,
    longest: usize,
    /// The file's version, from its `=VERyyyymmdd` marker, if present.
    pub version: Option<String>,
}

impl Cty {
    /// The copy built into the binary.
    pub fn bundled() -> Cty {
        Cty::parse(include_str!("../../data/cty.dat")).expect("the bundled cty.dat parses")
    }

    /// The newer of the bundled copy and the one at `path` (if it exists and parses).
    pub fn best(path: Option<&std::path::Path>) -> Cty {
        let bundled = Cty::bundled();
        let local = path.and_then(|p| std::fs::read_to_string(p).ok()).and_then(|t| Cty::parse(&t).ok());
        match local {
            Some(l) if l.version > bundled.version => l,
            _ => bundled,
        }
    }

    /// Parse the text of a `cty.dat`.
    pub fn parse(text: &str) -> Result<Cty, String> {
        let mut cty = Cty::default();
        let mut current: Option<usize> = None; // None while skipping a `*` entity
        let mut in_list = false;
        for (n, line) in text.lines().enumerate() {
            if line.trim().is_empty() {
                continue;
            }
            if !in_list && !line.starts_with(' ') && !line.starts_with('\t') {
                let f: Vec<&str> = line.split(':').map(str::trim).collect();
                if f.len() < 8 {
                    return Err(format!("cty.dat line {}: expected an entity header", n + 1));
                }
                let num = |s: &str| s.parse::<u8>().map_err(|_| format!("cty.dat line {}: bad zone {s:?}", n + 1));
                let (cq, itu) = (num(f[1])?, num(f[2])?);
                let deg = |s: &str| s.parse::<f64>().map_err(|_| format!("cty.dat line {}: bad coordinate {s:?}", n + 1));
                let (lat, lon) = (deg(f[4])?, -deg(f[5])?);
                if f[7].starts_with('*') {
                    current = None;
                } else {
                    cty.entities.push(Entity { name: f[0].into(), prefix: f[7].into(), continent: f[3].into(), cq, itu, lat, lon });
                    current = Some(cty.entities.len() - 1);
                }
                in_list = true;
                continue;
            }
            let body = line.trim();
            let end = body.ends_with(';');
            for item in body.trim_end_matches(';').split(',').map(str::trim).filter(|s| !s.is_empty()) {
                if let Some(entity) = current {
                    cty.add(entity, item);
                }
            }
            if end {
                in_list = false;
            }
        }
        if cty.entities.len() < 100 {
            return Err(format!("only {} entities: not a cty.dat", cty.entities.len()));
        }
        Ok(cty)
    }

    /// Number of DXCC entities loaded.
    pub fn entities(&self) -> usize {
        self.entities.len()
    }

    fn add(&mut self, entity: usize, item: &str) {
        let (mut key, mut cq, mut itu, mut cont) = (String::new(), None, None, None);
        let mut chars = item.chars().peekable();
        while let Some(c) = chars.next() {
            let close = match c {
                '(' => ')',
                '[' => ']',
                '<' => '>',
                '{' => '}',
                '~' => '~',
                _ => {
                    key.push(c);
                    continue;
                }
            };
            let mut v = String::new();
            for d in chars.by_ref() {
                if d == close {
                    break;
                }
                v.push(d);
            }
            match c {
                '(' => cq = v.parse().ok(),
                '[' => itu = v.parse().ok(),
                '{' => cont = Some(v),
                _ => {} // lat/lon and UTC offset overrides are not used
            }
        }
        let entry = Entry { entity, cq, itu, continent: cont };
        if let Some(call) = key.strip_prefix('=') {
            if let Some(v) = call.strip_prefix("VER") {
                if v.len() == 8 && v.chars().all(|c| c.is_ascii_digit()) {
                    self.version = Some(v.into());
                    return;
                }
            }
            self.exact.insert(call.to_uppercase(), entry);
        } else {
            self.longest = self.longest.max(key.len());
            self.prefixes.insert(key.to_uppercase(), entry);
        }
    }

    /// The country of `call`, handling portable forms: `KH6/W1AW` and `W1AW/KH6` are Hawaii,
    /// `W1AW/P`, `/M`, `/QRP` and a lone call-area digit (`W1AW/4`) keep the home country.
    pub fn lookup(&self, call: &str) -> Option<Country> {
        let call = call.trim().trim_start_matches('<').trim_end_matches('>').to_uppercase();
        if call.is_empty() {
            return None;
        }
        if let Some(e) = self.exact.get(&call) {
            return Some(self.country(e));
        }
        let part = lookup_part(&call);
        // A rule cty.dat cannot express (WSJT-X: AD1CCty.cpp `lookup_entity`): only KG4 with a
        // two-letter suffix is Guantanamo Bay; KG4 2x1 and 2x3 calls are mainland US.
        if part.starts_with("KG4") && part.len() != 5 && part.len() != 3 {
            if let Some(us) = self.entities.iter().position(|e| e.prefix == "K") {
                return Some(self.country(&Entry { entity: us, cq: None, itu: None, continent: None }));
            }
        }
        self.match_prefix(&part)
    }

    fn match_prefix(&self, s: &str) -> Option<Country> {
        for n in (1..=s.len().min(self.longest)).rev() {
            if let Some(e) = self.prefixes.get(&s[..n]) {
                return Some(self.country(e));
            }
        }
        None
    }

    fn country(&self, e: &Entry) -> Country {
        let ent = &self.entities[e.entity];
        Country {
            name: ent.name.clone(),
            prefix: ent.prefix.clone(),
            continent: e.continent.clone().unwrap_or_else(|| ent.continent.clone()),
            cq_zone: e.cq.unwrap_or(ent.cq),
            itu_zone: e.itu.unwrap_or(ent.itu),
            lat: ent.lat,
            lon: ent.lon,
        }
    }
}

/// The part of a compound callsign that decides its country.
fn lookup_part(call: &str) -> String {
    const IGNORED: [&str; 8] = ["P", "M", "MM", "AM", "QRP", "R", "A", "B"];
    let parts: Vec<&str> = call.split('/').filter(|p| !p.is_empty() && !IGNORED.contains(p)).collect();
    match parts.as_slice() {
        [] => call.to_string(),
        [one] => one.to_string(),
        [a, b, ..] => {
            // A lone digit is a call area within the home country (`W1AW/4`).
            if b.len() == 1 && b.chars().all(|c| c.is_ascii_digit()) {
                return a.to_string();
            }
            // Otherwise the shorter part is the prefix of the country operated from
            // (`KH6/W1AW`, `W1AW/KH6`, `VP2E/K1ABC`); on a tie, the first.
            if b.len() < a.len() { b.to_string() } else { a.to_string() }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const SAMPLE: &str = "\
Sov Mil Order of Malta:   15:  28:  EU:   41.90:   -12.43:    -1.0:  1A:
    1A;
Vienna Intl Ctr:          15:  28:  EU:   48.20:   -16.30:    -1.0:  *4U1V:
    =4U1VIC;
Hawaii:                   31:  61:  OC:   21.12:   157.48:    10.0:  KH6:
    AH6,AH7,KH6,KH7,NH6,NH7,WH6,WH7;
Alaska:                   01:  01:  NA:   61.40:   148.87:     8.0:  KL:
    AL,KL,NL,WL;
United States:            05:  08:  NA:   37.60:    91.87:     5.0:  K:
    AA,AB,K,N,W,=AD1C(4)[7],=KL7/W1AW,
    =W1XYZ{OC};
Canada:                   05:  09:  NA:   44.35:    78.75:     5.0:  VE:
    VA,VE,VA7(3)[2],VE7(3)[2],=VER20251217;
";

    fn sample() -> Cty {
        // Pad with dummy entities to pass the sanity check.
        let mut t = SAMPLE.to_string();
        for i in 0..120 {
            t.push_str(&format!("Dummy {i}:  1:  1:  EU:  0:  0:  0:  Q{i}Z:\n    Q{i}Z;\n"));
        }
        Cty::parse(&t).unwrap()
    }

    #[test]
    fn prefixes_exact_calls_and_overrides() {
        let c = sample();
        assert_eq!(c.version.as_deref(), Some("20251217"));
        let us = c.lookup("W9XYZ").unwrap();
        assert_eq!((us.name.as_str(), us.continent.as_str(), us.cq_zone, us.itu_zone), ("United States", "NA", 5, 8));
        assert_eq!(c.lookup("KH6ABC").unwrap().name, "Hawaii", "longest prefix wins over K");
        let ad1c = c.lookup("AD1C").unwrap();
        assert_eq!((ad1c.cq_zone, ad1c.itu_zone), (4, 7), "an exact call's zone overrides");
        assert_eq!(c.lookup("W1XYZ").unwrap().continent, "OC");
        assert_eq!(c.lookup("VE7ABC").unwrap().cq_zone, 3, "a prefix's zone override");
        assert_eq!(c.lookup("VE3ABC").unwrap().cq_zone, 5);
        assert_eq!(c.lookup("4U1VIC"), None, "non-DXCC (*) entities are skipped");
        assert_eq!(c.lookup("ZZ9ZZZ"), None);
    }

    #[test]
    fn portable_calls() {
        let c = sample();
        assert_eq!(c.lookup("KH6/W1AW").unwrap().name, "Hawaii");
        assert_eq!(c.lookup("W1AW/KH6").unwrap().name, "Hawaii");
        assert_eq!(c.lookup("KL7/W1AW").unwrap().name, "United States", "an exact entry beats the rule");
        assert_eq!(c.lookup("W1AW/P").unwrap().name, "United States");
        assert_eq!(c.lookup("W1AW/4").unwrap().name, "United States");
        assert_eq!(c.lookup("<KH6ABC>").unwrap().name, "Hawaii");
    }

    #[test]
    fn rejects_junk() {
        assert!(Cty::parse("not a cty file").is_err());
        assert!(Cty::parse("").is_err());
    }
}
