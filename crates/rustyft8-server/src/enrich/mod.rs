// SPDX-FileCopyrightText: 2026 John Rudolf Lewis (N0YPR)
// SPDX-License-Identifier: GPL-3.0-or-later
//! Enriching decodes: who sent a message, where they are, and how far away.
//!
//! The decoder reports exactly what WSJT-X would and nothing more. An [`Enricher`] adds, for
//! the station that sent each message:
//!
//! * its callsign and grid: from the message when it carries one (CQs, first calls), else
//!   the grid last heard from that call, since most messages (reports, RR73) carry none;
//! * distance and bearing from your grid (great circle between square centres: a 4-character
//!   grid is good to roughly +-50-100 km);
//! * country, continent and CQ/ITU zones from `cty.dat` ([`Cty`]), if one is loaded;
//! * the US states, Canadian provinces and Australian states the grid square touches
//!   ([`regions_for_grid`]): approximate, as a callsign does not say, and a square on a border
//!   lists every region it touches.
//!
//! Hashed calls (`<...>`) carry no callsign, so they get nothing.

pub mod cty;

pub use cty::{Country, Cty};

use crate::qso::{grid_center, is_grid4, parse, Tail};
use std::collections::HashMap;
use std::sync::OnceLock;

/// What is known about the station that sent a message.
#[derive(Clone, Debug, PartialEq, Default)]
#[cfg_attr(feature = "web", derive(serde::Serialize))]
pub struct Info {
    /// The sender's callsign.
    pub call: String,
    /// Their 4-character grid, if known.
    pub grid: Option<String>,
    /// True when the grid came from this message, false when it was heard earlier.
    pub grid_in_msg: bool,
    /// Great-circle distance from your grid, km.
    pub km: Option<u32>,
    /// Bearing from your grid, degrees from true north.
    pub bearing: Option<u16>,
    /// Country, continent and zones, when a `cty.dat` is loaded and knows the call.
    pub country: Option<Country>,
    /// States/provinces (ISO 3166-2, e.g. `US-CO`) the grid touches, in the call's country.
    pub regions: Vec<String>,
    /// Where to put the station on a map, degrees north / east: the grid square's centre when
    /// the grid is known, else the country's reference point.
    pub lat: Option<f64>,
    pub lon: Option<f64>,
    /// Which of those `lat`/`lon` came from: `"grid"` or `"country"`.
    pub pos: Option<&'static str>,
    /// Worked-before status. Always `None` (null) until a QSO log is kept: unknown, which is
    /// not the same as "everything is new".
    pub new: Option<NewFlags>,
}

/// What would be new if this station were worked (filled in once a QSO log exists).
#[derive(Clone, Debug, PartialEq, Default)]
#[cfg_attr(feature = "web", derive(serde::Serialize))]
pub struct NewFlags {
    /// Never worked this call.
    pub call: bool,
    /// Never worked this call on this band.
    pub call_band: bool,
    /// Never worked this country (DXCC entity).
    pub country: bool,
    /// Never worked this country on this band.
    pub country_band: bool,
    /// Never worked this state/province.
    pub region: bool,
    /// Never worked this grid square.
    pub grid: bool,
}

/// Adds [`Info`] to decodes. Keeps the grids it has heard, so it lives as long as the server.
#[derive(Default)]
pub struct Enricher {
    cty: Option<Cty>,
    my_grid: Option<String>,
    grids: HashMap<String, String>,
}

impl Enricher {
    /// `my_grid` for distances and bearings; `cty` for countries. Either may be absent.
    pub fn new(my_grid: Option<&str>, cty: Option<Cty>) -> Self {
        let my_grid = my_grid.map(|g| g.trim().to_uppercase()).filter(|g| grid_center(g).is_some());
        Enricher { cty, my_grid, grids: HashMap::new() }
    }

    /// Change own grid (a UI set it); `None` or invalid: no distances or bearings.
    pub fn set_my_grid(&mut self, grid: Option<&str>) {
        self.my_grid = grid.map(|g| g.trim().to_uppercase()).filter(|g| grid_center(g).is_some());
    }

    /// What is known about whoever sent `msg`, or `None` if the sender cannot be told.
    pub fn enrich(&mut self, msg: &str) -> Option<Info> {
        // An unresolved hashed call (`<...>`) is not a callsign the parser accepts; stand in a
        // placeholder so the rest of the message can be read, and give up only if the
        // placeholder turns out to be the sender.
        const HASHED: &str = "K0HASH";
        let p = parse(&msg.replace("<...>", HASHED))?;
        let call = p.from.trim_start_matches('<').trim_end_matches('>').to_string();
        if call.is_empty() || call == HASHED {
            return None;
        }
        let in_msg = match &p.tail {
            Tail::Grid(g) => Some(g.clone()),
            Tail::R(Some(g)) => Some(g.clone()),
            _ => None,
        }
        .filter(|g| is_grid4(g));
        if let Some(g) = &in_msg {
            self.grids.insert(call.clone(), g.clone());
        }
        let grid = in_msg.clone().or_else(|| self.grids.get(&call).cloned());
        let country = self.cty.as_ref().and_then(|c| c.lookup(&call));
        let (km, bearing) = match (&self.my_grid, &grid) {
            (Some(me), Some(them)) => distance_bearing(me, them).map(|(d, b)| (Some(d), Some(b))).unwrap_or((None, None)),
            _ => (None, None),
        };
        let regions = grid.as_deref().map(|g| regions_in_country(g, country.as_ref())).unwrap_or_default();
        let (lat, lon, pos) = match (grid.as_deref().and_then(grid_center), &country) {
            (Some((la, lo)), _) => (Some(la), Some(lo), Some("grid")),
            (None, Some(c)) => (Some(c.lat), Some(c.lon), Some("country")),
            (None, None) => (None, None, None),
        };
        Some(Info { call, grid, grid_in_msg: in_msg.is_some(), km, bearing, country, regions, lat, lon, pos, new: None })
    }
}

/// Great-circle distance (km) and initial bearing (degrees) from grid `a` to grid `b`.
pub fn distance_bearing(a: &str, b: &str) -> Option<(u32, u16)> {
    let (la, oa) = grid_center(a)?;
    let (lb, ob) = grid_center(b)?;
    let (la, oa, lb, ob) = (la.to_radians(), oa.to_radians(), lb.to_radians(), ob.to_radians());
    let h = ((lb - la) / 2.0).sin().powi(2) + la.cos() * lb.cos() * ((ob - oa) / 2.0).sin().powi(2);
    let km = 2.0 * 6371.0 * h.sqrt().asin();
    let y = (ob - oa).sin() * lb.cos();
    let x = la.cos() * lb.sin() - la.sin() * lb.cos() * (ob - oa).cos();
    let deg = (y.atan2(x).to_degrees() + 360.0) % 360.0;
    Some((km.round() as u32, deg.round() as u16 % 360))
}

/// The states/provinces (ISO 3166-2 codes) a 4-character grid square touches, from a table
/// built from Natural Earth boundaries (public domain; `tools/gen_grid_regions.py`). Covers
/// US states, Canadian provinces and Australian states; empty elsewhere or at sea.
pub fn regions_for_grid(grid: &str) -> &'static [&'static str] {
    static TABLE: OnceLock<HashMap<&'static str, Vec<&'static str>>> = OnceLock::new();
    let table = TABLE.get_or_init(|| {
        include_str!("../../data/grid_regions.tsv")
            .lines()
            .filter(|l| !l.starts_with('#'))
            .filter_map(|l| l.split_once('\t'))
            .map(|(g, r)| (g, r.split(',').collect()))
            .collect()
    });
    let key = grid.get(..4).map(str::to_uppercase).unwrap_or_default();
    table.get(key.as_str()).map(Vec::as_slice).unwrap_or(&[])
}

/// [`regions_for_grid`], keeping only regions of the station's own country when it is known
/// (a VE station in a square that also touches New York is in Canada).
fn regions_in_country(grid: &str, country: Option<&Country>) -> Vec<String> {
    let iso = country.and_then(|c| match c.prefix.as_str() {
        "K" => Some("US-"),
        "VE" => Some("CA-"),
        "VK" => Some("AU-"),
        _ => None,
    });
    let all = regions_for_grid(grid);
    match (iso, country) {
        (Some(p), _) => all.iter().filter(|r| r.starts_with(p)).map(|r| r.to_string()).collect(),
        // A known country without states in the table (DL, JA, ...): none.
        (None, Some(_)) => Vec::new(),
        // No cty.dat: report what the grid says.
        (None, None) => all.iter().map(|r| r.to_string()).collect(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn distance_and_bearing() {
        // Denver-ish to Boston-ish: about 2800 km, a little north of east.
        let (km, b) = distance_bearing("DN70", "FN42").unwrap();
        assert!((2750..2900).contains(&km), "{km} km");
        assert!((60..80).contains(&b), "{b} deg");
        assert_eq!(distance_bearing("DN70", "DN70").unwrap().0, 0);
        let (_, back) = distance_bearing("FN42", "DN70").unwrap();
        assert!((260..290).contains(&back), "{back} deg");
        assert!(distance_bearing("DN70", "ZZ99").is_none());
    }

    #[test]
    fn regions_from_the_grid_table() {
        assert_eq!(regions_for_grid("DN70"), ["US-CO"]);
        assert_eq!(regions_for_grid("dn70ab"), ["US-CO"], "6-character and lower case");
        assert_eq!(regions_for_grid("QF56"), ["AU-NSW"]);
        assert!(regions_for_grid("FN03").contains(&"CA-ON") && regions_for_grid("FN03").contains(&"US-NY"));
        assert!(regions_for_grid("JO62").is_empty(), "Germany is not in the table");
        assert!(regions_for_grid("AA00").is_empty());
    }

    #[test]
    fn enriches_and_remembers_grids() {
        let mut e = Enricher::new(Some("DN70"), None);
        let i = e.enrich("CQ K1ABC FN42").unwrap();
        assert_eq!((i.call.as_str(), i.grid.as_deref(), i.grid_in_msg), ("K1ABC", Some("FN42"), true));
        assert!(i.km.unwrap() > 2700 && i.bearing.is_some());
        assert!(i.regions.contains(&"US-MA".to_string()));
        // A later report carries no grid: the one heard earlier is used.
        let i = e.enrich("N0YPR K1ABC -12").unwrap();
        assert_eq!((i.grid.as_deref(), i.grid_in_msg), (Some("FN42"), false));
        // R + grid counts as a grid in the message.
        assert_eq!(e.enrich("N0YPR W9XYZ R EN52").unwrap().grid.as_deref(), Some("EN52"));
        // A station never heard with a grid: call only.
        let i = e.enrich("K1ABC W2AAA -05").unwrap();
        assert_eq!((i.call.as_str(), i.grid, i.km), ("W2AAA", None, None));
        // Hashed calls and free text: nothing to say.
        assert_eq!(e.enrich("<...> W9XYZ -10").map(|i| i.call), Some("W9XYZ".into()));
        assert_eq!(e.enrich("K1ABC <...> -10"), None);
        assert_eq!(e.enrich("TNX 73 GL"), None);
    }

    #[test]
    fn regions_follow_the_country() {
        let mut t = String::from("\
United States:            05:  08:  NA:   37.60:    91.87:     5.0:  K:
    K,N,W;
Canada:                   05:  09:  NA:   44.35:    78.75:     5.0:  VE:
    VA,VE;
Fed. Rep. of Germany:     14:  28:  EU:   51.00:   -10.00:    -1.0:  DL:
    DL;
");
        for i in 0..120 {
            t.push_str(&format!("Dummy {i}:  1:  1:  EU:  0:  0:  0:  Q{i}Z:\n    Q{i}Z;\n"));
        }
        let mut e = Enricher::new(Some("DN70"), Some(Cty::parse(&t).unwrap()));
        assert_eq!(e.enrich("CQ VE3ABC FN03").unwrap().regions, ["CA-ON"], "only Canada's side of the border");
        assert_eq!(e.enrich("CQ W2ABC FN03").unwrap().regions, ["US-NY"]);
        let dl = e.enrich("CQ DL1ABC JO62").unwrap();
        assert_eq!(dl.country.as_ref().map(|c| c.name.as_str()), Some("Fed. Rep. of Germany"));
        assert!(dl.regions.is_empty());
    }
}
