// SPDX-FileCopyrightText: 2026 John Rudolf Lewis (N0YPR)
// SPDX-License-Identifier: GPL-3.0-or-later
//! Country lookups against the real cty.dat built into the server.

use rustyft8_server::enrich::{Cty, Enricher};

#[test]
fn the_bundled_cty_dat() {
    let cty = Cty::bundled();
    assert!(cty.version.as_deref().is_some_and(|v| v.len() == 8), "versioned: {:?}", cty.version);
    assert!(cty.entities() > 330, "{} DXCC entities", cty.entities());
    let name = |c: &str| cty.lookup(c).map(|x| x.name).unwrap_or_else(|| "?".into());
    assert_eq!(name("W1AW"), "United States");
    assert_eq!(name("N0YPR"), "United States");
    assert_eq!(name("VE3ABC"), "Canada");
    assert_eq!(name("KH6ABC"), "Hawaii");
    assert_eq!(name("KL7ABC"), "Alaska");
    assert_eq!(name("W1AW/KH6"), "Hawaii");
    assert_eq!(name("DL1ABC"), "Fed. Rep. of Germany");
    assert_eq!(name("JA1ABC"), "Japan");
    assert_eq!(name("ZL2ABC"), "New Zealand");
    assert_eq!(name("VK2ABC"), "Australia");
    assert_eq!(name("EA8ABC"), "Canary Islands");
    assert_eq!(name("4U1UN"), "United Nations HQ");
    assert_eq!(name("GM3ABC"), "Scotland", "Shetland (*GM/s) is not DXCC; Scotland is");
    // Only KG4 + two letters is Guantanamo Bay (WSJT-X's rule).
    assert_eq!(name("KG4AB"), "Guantanamo Bay");
    assert_eq!(name("KG4TAH"), "United States");
    assert_eq!(name("KG4A"), "United States");
    let ja = cty.lookup("JA1ABC").unwrap();
    assert_eq!((ja.continent.as_str(), ja.cq_zone, ja.itu_zone), ("AS", 25, 45));

    // cty.dat writes longitude west-positive; we report east-positive.
    let us = cty.lookup("W1AW").unwrap();
    assert!((us.lat - 37.6).abs() < 0.01 && (us.lon + 91.87).abs() < 0.01, "{} {}", us.lat, us.lon);

    let mut e = Enricher::new(Some("DN70"), Some(cty));
    // No grid heard yet: placed at the country's reference point, and `new` is unknown.
    let i = e.enrich("N0YPR DL1XYZ -10").unwrap();
    assert_eq!(i.pos, Some("country"));
    assert!(i.lat.unwrap() > 45.0 && i.lon.unwrap() > 5.0, "Germany");
    assert_eq!(i.new, None);
    let i = e.enrich("CQ VE3XYZ FN03").unwrap();
    assert_eq!(i.regions, ["CA-ON"]);
    let i = e.enrich("CQ JA1XYZ PM95").unwrap();
    assert_eq!(i.pos, Some("grid"), "a grid beats the country");
    assert!((i.lat.unwrap() - 35.5).abs() < 0.01 && (i.lon.unwrap() - 139.0).abs() < 0.01);
    assert_eq!(i.country.unwrap().name, "Japan");
    assert!(i.km.unwrap() > 8000);
}

#[test]
fn a_newer_local_copy_wins_and_an_older_or_broken_one_does_not() {
    let bundled = Cty::bundled();
    let v: u64 = bundled.version.as_deref().unwrap().parse().unwrap();
    let text = include_str!("../data/cty.dat");
    let dir = std::env::temp_dir().join(format!("rustyft8-cty-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let file = dir.join("cty.dat");
    let with_version = |n: u64| text.replace(&format!("=VER{v}"), &format!("=VER{n}"));

    std::fs::write(&file, with_version(v + 1)).unwrap();
    assert_eq!(Cty::best(Some(&file)).version, Some((v + 1).to_string()));
    std::fs::write(&file, with_version(v - 1)).unwrap();
    assert_eq!(Cty::best(Some(&file)).version, bundled.version);
    std::fs::write(&file, "garbage").unwrap();
    assert_eq!(Cty::best(Some(&file)).version, bundled.version);
    assert_eq!(Cty::best(None).version, bundled.version);
    let _ = std::fs::remove_dir_all(&dir);
}

#[cfg(feature = "web")] // Info is serialisable only with the web feature
#[test]
fn info_json_has_every_field_with_new_as_null() {
    let mut e = Enricher::new(Some("DN70"), Some(Cty::bundled()));
    let v = serde_json::to_value(e.enrich("CQ VE3XYZ FN03").unwrap()).unwrap();
    for k in ["call", "grid", "grid_in_msg", "km", "bearing", "country", "regions", "lat", "lon", "pos", "new"] {
        assert!(v.get(k).is_some(), "missing {k}: {v}");
    }
    assert!(v["new"].is_null(), "unknown until a QSO log exists");
    assert_eq!(v["pos"], "grid");
    assert!(v["country"]["lat"].is_number() && v["country"]["lon"].is_number());
}
