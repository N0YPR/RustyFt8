// SPDX-FileCopyrightText: 2026 John Rudolf Lewis (N0YPR)
// SPDX-License-Identifier: GPL-3.0-or-later
//! Transmit drive: the audio level the radio gets, remembered per band, and finding it
//! automatically from the radio's meters.
//!
//! The right level is the most the radio takes before its ALC starts to act: past that point
//! it holds power where it is set and the signal starts to spread. By hand (WSJT-X's way) that
//! is a steady tone, the level raised until ALC shows, then backed off a little. [`Sweep`] does
//! the same from meter readings: up in steps until ALC rises from rest or output power stops
//! rising, then back off. It needs a radio that reports those meters (an Icom by CI-V).

use std::collections::BTreeMap;
use std::path::Path;

/// Amateur bands by dial frequency, for remembering a level per band.
const BANDS: [(&str, u64, u64); 21] = [
    ("2200m", 135_700, 137_800),
    ("630m", 472_000, 479_000),
    ("160m", 1_800_000, 2_000_000),
    ("80m", 3_500_000, 4_000_000),
    ("60m", 5_250_000, 5_450_000),
    ("40m", 7_000_000, 7_300_000),
    ("30m", 10_100_000, 10_150_000),
    ("20m", 14_000_000, 14_350_000),
    ("17m", 18_068_000, 18_168_000),
    ("15m", 21_000_000, 21_450_000),
    ("12m", 24_890_000, 24_990_000),
    ("10m", 28_000_000, 29_700_000),
    ("6m", 50_000_000, 54_000_000),
    ("4m", 70_000_000, 71_000_000),
    ("2m", 144_000_000, 148_000_000),
    ("1.25m", 222_000_000, 225_000_000),
    ("70cm", 420_000_000, 450_000_000),
    ("33cm", 902_000_000, 928_000_000),
    ("23cm", 1_240_000_000, 1_300_000_000),
    ("13cm", 2_300_000_000, 2_450_000_000),
    ("3cm", 10_000_000_000, 10_500_000_000),
];

/// The band a dial frequency is in; `"other"` outside the bands or when the dial is unknown.
pub fn band_of(dial: Option<u64>) -> &'static str {
    dial.and_then(|hz| BANDS.iter().find(|(_, lo, hi)| (*lo..=*hi).contains(&hz)))
        .map_or("other", |(name, _, _)| name)
}

/// Level (fraction of full scale) from dB relative to full scale, and back.
pub fn db_to_level(db: f32) -> f32 {
    10f32.powf(db / 20.0)
}
pub fn level_to_db(level: f32) -> f32 {
    20.0 * level.max(1e-6).log10()
}

/// Levels per band, as saved in `~/.rustyft8/drive.json`: `{"20m": 0.35, "40m": 0.4}`.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct DriveLevels(pub BTreeMap<String, f32>);

impl DriveLevels {
    pub fn get(&self, band: &str) -> Option<f32> {
        self.0.get(band).copied()
    }
    pub fn set(&mut self, band: &str, level: f32) {
        self.0.insert(band.to_string(), level);
    }

    /// Read a file written by [`save`](Self::save); missing or unreadable is empty, and entries
    /// that are not a level are skipped.
    pub fn load(path: &Path) -> DriveLevels {
        let Ok(text) = std::fs::read_to_string(path) else { return DriveLevels::default() };
        let mut out = BTreeMap::new();
        for pair in text.trim().trim_start_matches('{').trim_end_matches('}').split(',') {
            let Some((k, v)) = pair.split_once(':') else { continue };
            let k = k.trim().trim_matches('"');
            if let Ok(v) = v.trim().parse::<f32>() {
                if !k.is_empty() && (0.0..=1.0).contains(&v) {
                    out.insert(k.to_string(), v);
                }
            }
        }
        DriveLevels(out)
    }

    pub fn save(&self, path: &Path) -> std::io::Result<()> {
        if let Some(dir) = path.parent() {
            std::fs::create_dir_all(dir)?;
        }
        let body: Vec<String> = self.0.iter().map(|(k, v)| format!("\"{k}\": {v:.4}")).collect();
        std::fs::write(path, format!("{{{}}}\n", body.join(", ")))
    }
}

/// Tuning for [`Sweep`].
#[derive(Clone, Copy, Debug)]
pub struct SweepConfig {
    /// Where to start, dB relative to full scale: low enough that no radio limits there.
    pub start_db: f32,
    /// Step up by this much each time.
    pub step_db: f32,
    /// How far below the point where the radio started limiting to settle.
    pub back_off_db: f32,
    /// ALC this far above its resting reading (fraction of the meter's full scale) is the radio
    /// limiting.
    pub alc_rise: f32,
    /// Output power rising by less than this fraction over one step, once it shows at all, is
    /// the radio limiting (a 2 dB step would otherwise raise it by more than half).
    pub power_flat: f32,
}

impl Default for SweepConfig {
    fn default() -> Self {
        SweepConfig { start_db: -30.0, step_db: 2.0, back_off_db: 2.0, alc_rise: 0.05, power_flat: 0.08 }
    }
}

/// One step of the sweep: the level tried, and what the meters read (0..=1 of full scale;
/// `None` for a meter the radio does not have).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Point {
    pub db: f32,
    pub power: Option<f32>,
    pub alc: Option<f32>,
}

/// Why the sweep stopped where it did.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Limit {
    /// ALC rose from rest.
    Alc,
    /// Output power stopped rising.
    Power,
    /// Full scale reached without either: the radio's own input level is set low.
    None,
}

/// What to do next.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Step {
    /// Try this level next (dB).
    Try(f32),
    /// Done: the radio started limiting at `limit_db`; use `chosen_db`.
    Done { limit_db: f32, chosen_db: f32, why: Limit },
}

/// Finds the drive level from meter readings at rising levels. Pure: the caller sets the level,
/// waits for the radio, reads the meters and hands them to [`record`](Self::record).
#[derive(Clone, Debug)]
pub struct Sweep {
    cfg: SweepConfig,
    points: Vec<Point>,
}

impl Sweep {
    pub fn new(cfg: SweepConfig) -> Sweep {
        Sweep { cfg, points: Vec::new() }
    }

    /// The first level to try (dB).
    pub fn first(&self) -> f32 {
        self.cfg.start_db
    }

    /// What the meters read at `p.db`, and what to do next.
    pub fn record(&mut self, p: Point) -> Step {
        self.points.push(p);
        let c = self.cfg;
        let done = |limit_db: f32, why| Step::Done { limit_db, chosen_db: (limit_db - c.back_off_db).clamp(c.start_db, 0.0), why };
        // ALC from rest: rest is the lowest reading among the first few steps.
        let rest = self.points.iter().take(3).filter_map(|p| p.alc).fold(f32::INFINITY, f32::min);
        if let Some(alc) = p.alc {
            if self.points.len() > 1 && alc - rest > c.alc_rise {
                return done(p.db, Limit::Alc);
            }
        }
        // Power flat: no longer rising step on step, once it shows at all.
        if let [.., before, now] = self.points.as_slice() {
            if let (Some(a), Some(b)) = (before.power, now.power) {
                if a > 0.05 && b <= a * (1.0 + c.power_flat) {
                    return done(before.db, Limit::Power);
                }
            }
        }
        if p.db >= 0.0 {
            return Step::Done { limit_db: 0.0, chosen_db: 0.0, why: Limit::None };
        }
        Step::Try((p.db + c.step_db).min(0.0))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bands() {
        assert_eq!(band_of(Some(14_074_000)), "20m");
        assert_eq!(band_of(Some(7_074_000)), "40m");
        assert_eq!(band_of(Some(144_174_000)), "2m");
        assert_eq!(band_of(Some(10_368_100_000)), "3cm");
        assert_eq!(band_of(Some(15_000_000)), "other");
        assert_eq!(band_of(None), "other");
    }

    #[test]
    fn decibels() {
        assert!((db_to_level(-6.0206) - 0.5).abs() < 1e-4);
        assert!((level_to_db(0.1) + 20.0).abs() < 1e-4);
        assert_eq!(db_to_level(0.0), 1.0);
    }

    #[test]
    fn levels_are_saved_and_read_back() {
        let dir = std::env::temp_dir().join(format!("rustyft8-drive-{}", std::process::id()));
        let path = dir.join("drive.json");
        let mut d = DriveLevels::default();
        d.set("20m", 0.35);
        d.set("40m", 0.4);
        d.save(&path).unwrap();
        assert_eq!(DriveLevels::load(&path), d);
        std::fs::write(&path, "{\"20m\": 0.3, \"bad\": 7, \"x\": nope}").unwrap();
        assert_eq!(DriveLevels::load(&path).0.len(), 1, "nonsense skipped");
        assert_eq!(DriveLevels::load(&dir.join("missing.json")), DriveLevels::default());
        let _ = std::fs::remove_dir_all(dir);
    }

    /// A radio whose ALC starts to act at `limit_db`: power follows the drive until then and
    /// is held after, and ALC rises past it.
    fn radio(db: f32, limit_db: f32, alc: bool, power: bool) -> Point {
        let over = (db - limit_db).max(0.0);
        let p = db_to_level(db.min(limit_db)).powi(2) / db_to_level(limit_db).powi(2);
        Point { db, power: power.then_some(p), alc: alc.then_some(0.01 + over * 0.03) }
    }

    fn sweep(limit_db: f32, alc: bool, power: bool) -> (Step, usize) {
        let mut s = Sweep::new(SweepConfig::default());
        let mut db = s.first();
        for n in 1..100 {
            match s.record(radio(db, limit_db, alc, power)) {
                Step::Try(next) => db = next,
                done => return (done, n),
            }
        }
        panic!("never finished");
    }

    #[test]
    fn stops_where_alc_rises_and_backs_off() {
        let (step, steps) = sweep(-9.0, true, true);
        let Step::Done { limit_db, chosen_db, why } = step else { panic!() };
        assert!((-8.0..=-6.0).contains(&limit_db), "limit found near -9 dB: {limit_db}");
        assert_eq!(chosen_db, limit_db - 2.0);
        assert!(matches!(why, Limit::Alc | Limit::Power));
        assert!(steps <= 14, "{steps} steps");
    }

    #[test]
    fn power_alone_is_enough() {
        let (step, _) = sweep(-12.0, false, true);
        let Step::Done { limit_db, why, .. } = step else { panic!() };
        assert_eq!(why, Limit::Power);
        assert!((-12.0..=-10.0).contains(&limit_db), "{limit_db}");
    }

    #[test]
    fn alc_alone_is_enough() {
        let (step, _) = sweep(-16.0, true, false);
        let Step::Done { limit_db, why, .. } = step else { panic!() };
        assert_eq!(why, Limit::Alc);
        assert!((-16.0..=-12.0).contains(&limit_db), "{limit_db}");
    }

    #[test]
    fn full_scale_without_limiting_says_so() {
        let (step, steps) = sweep(10.0, true, true);
        assert_eq!(step, Step::Done { limit_db: 0.0, chosen_db: 0.0, why: Limit::None });
        assert_eq!(steps, 16, "-30 to 0 in 2 dB steps");
    }
}
