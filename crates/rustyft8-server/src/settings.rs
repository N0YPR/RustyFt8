// SPDX-FileCopyrightText: 2026 John Rudolf Lewis (N0YPR)
// SPDX-License-Identifier: GPL-3.0-or-later
//! The server's settings: one TOML file, `~/.rustyft8/server.toml`, in sections.
//!
//! [`SettingsFile`] reads it (writing the [template](TEMPLATE) first if there is none),
//! checks it, and writes changes back, changing only the values that changed, so comments and
//! layout survive an edit from the web UI. Writes go to a temporary file renamed into place,
//! readable by the owner alone (it holds the radio's password).
//!
//! It also takes over older setups on first use: a flat file of command-line option names
//! (`source = "icom"`, `tx-device = ...`), as `server` read before it had sections, is
//! rewritten in sections with the original kept as `server.toml.bak`; and a callsign saved by
//! the web UI in `station.json` moves into `[station]`.

use serde::{Deserialize, Serialize};
use std::fmt;
use std::path::{Path, PathBuf};
use toml_edit::{DocumentMut, Item, Table};

/// The file written when there is none: every setting at its default, with comments.
pub const TEMPLATE: &str = include_str!("../server.toml");

/// Every setting.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Settings {
    pub station: StationSettings,
    pub radio: RadioSettings,
    pub transmit: TransmitSettings,
    pub clock: ClockSettings,
    pub decode: DecodeSettings,
    pub pskreporter: PskSettings,
    pub web: WebSettings,
}

/// `[station]`: who we are.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields, rename_all = "kebab-case")]
pub struct StationSettings {
    pub call: String,
    pub grid: String,
    /// cty.dat to use; empty for the newest available.
    pub cty: String,
}

/// Where the audio comes from.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Source {
    #[default]
    Soundcard,
    Icom,
    Openwebrx,
    Kiwisdr,
    Websdr,
    File,
}

impl Source {
    pub fn name(self) -> &'static str {
        match self {
            Source::Soundcard => "soundcard",
            Source::Icom => "icom",
            Source::Openwebrx => "openwebrx",
            Source::Kiwisdr => "kiwisdr",
            Source::Websdr => "websdr",
            Source::File => "file",
        }
    }
}

/// Which channel of a stereo sound card.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Channel {
    #[default]
    Left,
    Right,
    Mono,
}

/// `[radio]`: the receiver, and for an Icom the whole radio.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields, rename_all = "kebab-case")]
pub struct RadioSettings {
    pub source: Source,
    /// Sound-card input; empty for the system default.
    pub device: String,
    pub channel: Channel,
    pub host: String,
    /// 0 for the source's usual port.
    pub port: u16,
    pub user: String,
    pub password: String,
    /// Dial, kHz, for a network receiver.
    pub freq: f64,
    pub file: String,
}

impl Default for RadioSettings {
    fn default() -> Self {
        RadioSettings {
            source: Source::default(),
            device: String::new(),
            channel: Channel::default(),
            host: String::new(),
            port: 0,
            user: String::new(),
            password: String::new(),
            freq: 7074.0,
            file: String::new(),
        }
    }
}

impl RadioSettings {
    /// The port to use: the one set, else the source's usual one.
    pub fn port_or_default(&self) -> u16 {
        match (self.port, self.source) {
            (0, Source::Icom) => 50001,
            (0, Source::Websdr) => 8901,
            (0, _) => 8073,
            (p, _) => p,
        }
    }
}

/// `[transmit]`: where transmit audio goes and how the radio is keyed.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields, rename_all = "kebab-case")]
pub struct TransmitSettings {
    /// Sound-card output ("default" for the system default); empty for none.
    pub device: String,
    /// Directory to write each transmission to as a WAV file instead; empty for none.
    pub wav: String,
    /// rigctld, `host[:port]`; empty for none.
    pub rigctld: String,
    pub data_ptt: bool,
    pub hold_tx: bool,
}

/// How the clock is corrected.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ClockSource {
    #[default]
    System,
    Decodes,
    Audio,
}

/// `[clock]`.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields, rename_all = "kebab-case")]
pub struct ClockSettings {
    pub mode: ClockSource,
}

/// `[decode]`.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields, rename_all = "kebab-case")]
pub struct DecodeSettings {
    pub depth: i32,
    pub ft4: bool,
}

impl Default for DecodeSettings {
    fn default() -> Self {
        DecodeSettings { depth: 3, ft4: false }
    }
}

/// `[pskreporter]`.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields, rename_all = "kebab-case")]
pub struct PskSettings {
    pub query: bool,
    pub minutes: u32,
    pub send: bool,
}

impl Default for PskSettings {
    fn default() -> Self {
        PskSettings { query: true, minutes: 10, send: false }
    }
}

/// `[web]`.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields, rename_all = "kebab-case")]
pub struct WebSettings {
    pub listen: String,
    /// The password's hash ([`crate::auth::hash_password`]), never the password; empty until
    /// one is chosen.
    pub password: String,
    /// The secret session cookies are signed with; made when the password is set.
    pub session_secret: String,
}

impl Default for WebSettings {
    fn default() -> Self {
        WebSettings { listen: "0.0.0.0:8080".into(), password: String::new(), session_secret: String::new() }
    }
}

/// A setting that is not acceptable, and why.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct FieldError {
    pub section: &'static str,
    pub field: &'static str,
    pub message: String,
}

impl fmt::Display for FieldError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "[{}] {}: {}", self.section, self.field, self.message)
    }
}

/// Several [`FieldError`]s as one message, one per line.
pub fn describe(errors: &[FieldError]) -> String {
    errors.iter().map(|e| e.to_string()).collect::<Vec<_>>().join("\n")
}

impl Settings {
    /// Check the settings against each other; every problem found, not just the first.
    /// Callsign and grid are checked as the station checks them, and are accepted in any case
    /// (see [`normalise`](Self::normalise)).
    pub fn validate(&self) -> Result<(), Vec<FieldError>> {
        let mut errs = Vec::new();
        let mut err = |section, field, message: String| errs.push(FieldError { section, field, message });
        let st = &self.station;
        if let Err(e) = crate::station::check_identity(&st.call, "") {
            err("station", "call", e);
        }
        if let Err(e) = crate::station::check_identity("", &st.grid) {
            err("station", "grid", e);
        }
        let r = &self.radio;
        let need_host = matches!(r.source, Source::Icom | Source::Openwebrx | Source::Kiwisdr | Source::Websdr);
        if need_host && r.host.trim().is_empty() {
            err("radio", "host", format!("{} needs the host name or address", r.source.name()));
        }
        if r.source == Source::Icom && r.user.trim().is_empty() {
            err("radio", "user", "an Icom needs the network user name set on the radio".into());
        }
        if r.source == Source::File && r.file.trim().is_empty() {
            err("radio", "file", "give the WAV file to replay".into());
        }
        if matches!(r.source, Source::Openwebrx | Source::Kiwisdr | Source::Websdr) && !(r.freq.is_finite() && r.freq > 0.0) {
            err("radio", "freq", "the dial frequency, in kHz, e.g. 14074".into());
        }
        let t = &self.transmit;
        if !t.device.is_empty() && !t.wav.is_empty() {
            err("transmit", "wav", "transmit to a sound card or to WAV files, not both".into());
        }
        if t.data_ptt && t.rigctld.is_empty() {
            err("transmit", "data-ptt", "data PTT needs rigctld".into());
        }
        let transmits = r.source == Source::Icom || !t.device.is_empty() || !t.wav.is_empty();
        if self.decode.ft4 && transmits {
            err("decode", "ft4", "transmitting is FT8 only for now: turn FT4 off, or set no transmitter".into());
        }
        if !(1..=3).contains(&self.decode.depth) {
            err("decode", "depth", "1, 2 or 3".into());
        }
        if !(1..=1440).contains(&self.pskreporter.minutes) {
            err("pskreporter", "minutes", "1 to 1440".into());
        }
        if !self.web.password.is_empty() && !crate::auth::is_password_hash(&self.web.password) {
            err("web", "password", "this is the password's hash, not the password: set it with `rustyft8 password`".into());
        }
        if self.web.listen.parse::<std::net::SocketAddr>().is_err() {
            err("web", "listen", format!("{:?} is not an address and port, e.g. 0.0.0.0:8080", self.web.listen));
        }
        if errs.is_empty() { Ok(()) } else { Err(errs) }
    }

    /// Tidy what people type: callsign and grid upper-cased, surrounding spaces dropped.
    pub fn normalise(&mut self) {
        self.station.call = self.station.call.trim().to_uppercase();
        self.station.grid = self.station.grid.trim().to_uppercase();
        // A receiver's web page pasted as its address: the host, and its port if it has one.
        let (host, port) = crate::audio::split_address(&self.radio.host);
        self.radio.host = host;
        if let Some(p) = port {
            self.radio.port = p;
        }
        self.radio.user = self.radio.user.trim().to_string();
    }
}

impl Settings {
    /// What the web UI is shown: every setting except the secrets. The radio's password is
    /// replaced by `radio.password_set`; the web password's hash and the session secret are
    /// left out (the password changes through the login, not here).
    pub fn to_public(&self) -> serde_json::Value {
        let mut v = serde_json::to_value(self).expect("settings serialise");
        let set = !self.radio.password.is_empty();
        if let Some(r) = v["radio"].as_object_mut() {
            r.remove("password");
            r.insert("password_set".into(), set.into());
        }
        if let Some(w) = v["web"].as_object_mut() {
            w.remove("password");
            w.remove("session-secret");
        }
        v
    }

    /// These settings with the changes the web UI sent: `sent` is shaped as
    /// [`to_public`](Self::to_public) gave, with any sections and settings left out unchanged.
    /// The radio's password changes only when `radio.password` is sent; the web password and
    /// session secret never change here. Not yet checked ([`validate`](Self::validate)).
    pub fn with_changes(&self, sent: &serde_json::Value) -> Result<Settings, Vec<FieldError>> {
        let mut v = serde_json::to_value(self).expect("settings serialise");
        let bad = |section: &'static str, field: &'static str, message: String| vec![FieldError { section, field, message }];
        let Some(sent) = sent.as_object() else { return Err(bad("", "", "expected the settings, by section".into())) };
        for (section, fields) in sent {
            let Some(cur) = v.get_mut(section.as_str()).and_then(|c| c.as_object_mut()) else {
                return Err(bad("", "", format!("there is no [{section}] section")));
            };
            let Some(fields) = fields.as_object() else { return Err(bad("", "", format!("[{section}] must be a table"))) };
            for (key, value) in fields {
                let secret = (section == "web" && (key == "password" || key == "session-secret")) || key == "password_set";
                if secret {
                    continue;
                }
                if !cur.contains_key(key) {
                    return Err(bad("", "", format!("[{section}] has no setting {key:?}")));
                }
                cur.insert(key.clone(), value.clone());
            }
        }
        serde_json::from_value(v).map_err(|e| bad("", "", e.to_string()))
    }
}

/// The settings file: its settings, and its text as last read or written.
#[derive(Debug)]
pub struct SettingsFile {
    path: PathBuf,
    doc: DocumentMut,
    settings: Settings,
}

impl SettingsFile {
    /// Read the settings at `path`, writing the template there first if it does not exist.
    /// An older flat file is rewritten in sections; `legacy_identity`, if given and present
    /// (`~/.rustyft8/station.json`), supplies the callsign and grid when `[station]` has none.
    /// Returns what was done besides reading, for the log.
    pub fn open(path: impl Into<PathBuf>, legacy_identity: Option<&Path>) -> Result<(SettingsFile, Vec<String>), String> {
        let path = path.into();
        let at = |e: String| format!("{}: {e}", path.display());
        let mut notes = Vec::new();
        let mut doc: DocumentMut = if path.exists() {
            let text = std::fs::read_to_string(&path).map_err(|e| at(e.to_string()))?;
            text.parse().map_err(|e: toml_edit::TomlError| at(e.to_string()))?
        } else {
            notes.push(format!("settings: wrote {} with the defaults", path.display()));
            TEMPLATE.parse().expect("the template parses")
        };
        let mut dirty = !path.exists();
        if is_flat(&doc) {
            let (migrated, dropped) = migrate_flat(&doc).map_err(at)?;
            let bak = path.with_extension("toml.bak");
            std::fs::copy(&path, &bak).map_err(|e| at(format!("cannot keep a copy as {}: {e}", bak.display())))?;
            notes.push(format!("settings: rewrote {} in sections; the old file is {}", path.display(), bak.display()));
            for d in dropped {
                notes.push(format!("settings: dropped {d}"));
            }
            doc = migrated;
            dirty = true;
        }
        let mut settings: Settings = toml_edit::de::from_document(doc.clone()).map_err(|e| at(e.to_string().trim().to_string()))?;
        if let Some((call, grid)) = legacy_identity.filter(|_| settings.station.call.is_empty()).and_then(read_station_json) {
            notes.push(format!("settings: callsign {call} {grid} taken from station.json"));
            settings.station.call = call;
            settings.station.grid = grid;
            set_changed(&mut doc, &Settings::default(), &settings);
            dirty = true;
        }
        // Tidy what was typed by hand as the menu would (a page URL as a receiver's address
        // becomes its host and port), and keep it tidied.
        let typed = settings.clone();
        settings.normalise();
        if settings != typed {
            set_changed(&mut doc, &typed, &settings);
            dirty = true;
        }
        settings.validate().map_err(|e| at(format!("\n{}", describe(&e))))?;
        let file = SettingsFile { path: path.clone(), doc, settings };
        if dirty {
            file.write().map_err(at)?;
        }
        Ok((file, notes))
    }

    pub fn path(&self) -> &Path {
        &self.path
    }

    pub fn settings(&self) -> &Settings {
        &self.settings
    }

    /// Replace the settings with `new` (normalised), if they are acceptable, and save them.
    /// Only the values that changed are rewritten.
    pub fn update(&mut self, mut new: Settings) -> Result<(), Vec<FieldError>> {
        new.normalise();
        new.validate()?;
        if new == self.settings {
            return Ok(());
        }
        let mut doc = self.doc.clone();
        set_changed(&mut doc, &self.settings, &new);
        let before = std::mem::replace(&mut self.doc, doc);
        if let Err(e) = self.write() {
            self.doc = before;
            return Err(vec![FieldError { section: "file", field: "", message: e }]);
        }
        self.settings = new;
        Ok(())
    }

    /// Change some settings: [`update`](Self::update) with `change` applied to a copy.
    pub fn update_with(&mut self, change: impl FnOnce(&mut Settings)) -> Result<(), Vec<FieldError>> {
        let mut new = self.settings.clone();
        change(&mut new);
        self.update(new)
    }

    fn write(&self) -> Result<(), String> {
        if let Some(dir) = self.path.parent() {
            std::fs::create_dir_all(dir).map_err(|e| e.to_string())?;
        }
        let tmp = self.path.with_extension("toml.tmp");
        write_private(&tmp, self.doc.to_string().as_bytes()).map_err(|e| e.to_string())?;
        std::fs::rename(&tmp, &self.path).map_err(|e| e.to_string())
    }
}

/// Write `bytes` to a new file at `path` that only its owner can read.
fn write_private(path: &Path, bytes: &[u8]) -> std::io::Result<()> {
    use std::io::Write;
    let mut opts = std::fs::OpenOptions::new();
    opts.write(true).create(true).truncate(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        opts.mode(0o600);
    }
    let mut f = opts.open(path)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        f.set_permissions(std::fs::Permissions::from_mode(0o600))?;
    }
    f.write_all(bytes)?;
    f.sync_all()
}

/// Write into `doc` each value that differs between `old` and `new`, keeping the comments and
/// spacing around it; a missing section or key is added.
fn set_changed(doc: &mut DocumentMut, old: &Settings, new: &Settings) {
    let old = toml_edit::ser::to_document(old).expect("settings serialise");
    let new = toml_edit::ser::to_document(new).expect("settings serialise");
    // The serialiser makes each section an inline table; the file has them as tables.
    for (section, item) in new.iter() {
        let Some(new_table) = item.as_table_like() else { continue };
        if doc.get(section).and_then(Item::as_table).is_none() {
            doc.insert(section, Item::Table(Table::new()));
        }
        let table = doc[section].as_table_mut().expect("a table");
        for (key, value) in new_table.iter() {
            let Some(value) = value.as_value() else { continue };
            let was = old.get(section).and_then(Item::as_table_like).and_then(|t| t.get(key)).and_then(Item::as_value).map(|v| v.to_string());
            let present = table.get(key).and_then(Item::as_value).is_some();
            if present && was.as_deref().map(str::trim) == Some(value.to_string().trim()) {
                continue;
            }
            let mut value = value.clone();
            match table.get_mut(key) {
                // In place, so the key keeps the comment lines above it.
                Some(item) => {
                    if let Some(cur) = item.as_value() {
                        keep_decor(cur, &mut value);
                    }
                    *item = Item::Value(value);
                }
                None => {
                    value.decor_mut().clear();
                    table.insert(key, Item::Value(value));
                }
            }
        }
    }
}

/// Give `new` the spacing and comment of `cur`, keeping a trailing comment in its column.
fn keep_decor(cur: &toml_edit::Value, new: &mut toml_edit::Value) {
    let decor = cur.decor().clone();
    let raw = |v: &toml_edit::Value| {
        let mut v = v.clone();
        v.decor_mut().clear();
        v.to_string().chars().count()
    };
    let suffix = decor.suffix().and_then(|s| s.as_str()).unwrap_or("").to_string();
    let gap = suffix.len() - suffix.trim_start_matches(' ').len();
    let rest = &suffix[gap..];
    *new.decor_mut() = decor;
    if rest.starts_with('#') {
        let gap = (gap + raw(cur)).saturating_sub(raw(new)).max(1);
        new.decor_mut().set_suffix(format!("{}{rest}", " ".repeat(gap)));
    }
}

/// A file from before sections: values at the top level.
fn is_flat(doc: &DocumentMut) -> bool {
    doc.iter().any(|(_, item)| item.is_value())
}

/// A flat file rewritten in sections, on the template: `(document, what was dropped)`. Keys
/// were the command-line option names, with `-` or `_`.
fn migrate_flat(flat: &DocumentMut) -> Result<(DocumentMut, Vec<String>), String> {
    let mut doc: DocumentMut = TEMPLATE.parse().expect("the template parses");
    let mut dropped = Vec::new();
    let mut unknown = Vec::new();
    for (key, item) in flat.iter() {
        let Some(value) = item.as_value() else {
            unknown.push(format!("[{key}]"));
            continue;
        };
        let key = key.replace('_', "-");
        let (section, name) = match key.as_str() {
            "source" | "file" | "host" | "port" | "freq" | "device" | "channel" => ("radio", key.as_str()),
            "icom-user" => ("radio", "user"),
            "icom-password" => ("radio", "password"),
            "ft4" | "depth" => ("decode", key.as_str()),
            "clock" => ("clock", "mode"),
            "web" => ("web", "listen"),
            "call" | "grid" | "cty" => ("station", key.as_str()),
            "tx-device" => ("transmit", "device"),
            "tx-wav" => ("transmit", "wav"),
            "rigctld" | "data-ptt" | "hold-tx" => ("transmit", key.as_str()),
            "psk-minutes" => ("pskreporter", "minutes"),
            "psk-send" => ("pskreporter", "send"),
            "no-psk" => {
                let on = value.as_bool().ok_or("no-psk must be true or false")?;
                let mut value = toml_edit::Value::from(!on);
                if let Some(item) = doc["pskreporter"].get_mut("query") {
                    if let Some(cur) = item.as_value() {
                        keep_decor(cur, &mut value);
                    }
                    *item = Item::Value(value);
                }
                continue;
            }
            "tx-level" => {
                dropped.push("tx-level (the drive level is kept per band from the web UI now)".into());
                continue;
            }
            "seconds" | "config" => {
                dropped.push(key.clone());
                continue;
            }
            _ => {
                unknown.push(key.clone());
                continue;
            }
        };
        // Dials could be whole kHz.
        let mut value = match value.as_integer() {
            Some(i) if name == "freq" => toml_edit::Value::from(i as f64),
            _ => value.clone(),
        };
        // The template's comment stays with the key; the old value takes its place.
        match doc[section].get_mut(name) {
            Some(item) => {
                if let Some(cur) = item.as_value() {
                    keep_decor(cur, &mut value);
                }
                *item = Item::Value(value);
            }
            None => doc[section][name] = Item::Value(value),
        }
    }
    if !unknown.is_empty() {
        return Err(format!("not a setting: {}", unknown.join(", ")));
    }
    Ok((doc, dropped))
}

/// The callsign and grid the web UI saved before they lived in the settings file:
/// `{"call": "N0YPR", "grid": "DN70"}`.
fn read_station_json(path: &Path) -> Option<(String, String)> {
    let text = std::fs::read_to_string(path).ok()?;
    let field = |k: &str| {
        let key = format!("\"{k}\"");
        let rest = &text[text.find(&key)? + key.len()..];
        let rest = &rest[rest.find('"')? + 1..];
        Some(rest[..rest.find('"')?].to_string())
    };
    let (call, grid) = (field("call")?, field("grid").unwrap_or_default());
    crate::station::check_identity(&call, &grid).ok().filter(|(c, _)| !c.is_empty())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A scratch directory of its own, removed afterwards.
    struct Dir(PathBuf);
    impl Dir {
        fn new(name: &str) -> Dir {
            let d = std::env::temp_dir().join(format!("rustyft8-settings-{name}-{}", std::process::id()));
            let _ = std::fs::remove_dir_all(&d);
            std::fs::create_dir_all(&d).unwrap();
            Dir(d)
        }
        fn file(&self, name: &str) -> PathBuf {
            self.0.join(name)
        }
    }
    impl Drop for Dir {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    #[test]
    fn the_template_is_the_defaults_and_lists_every_setting() {
        let doc: DocumentMut = TEMPLATE.parse().unwrap();
        let s: Settings = toml_edit::de::from_document(doc.clone()).unwrap();
        assert_eq!(s, Settings::default());
        let all = toml_edit::ser::to_document(&Settings::default()).unwrap();
        for (section, t) in all.iter() {
            for (key, _) in t.as_table_like().unwrap().iter() {
                assert!(doc.get(section).and_then(|t| t.get(key)).is_some(), "[{section}] {key} is not in the template");
            }
        }
        assert_eq!(Settings::default().validate(), Ok(()));
    }

    #[test]
    fn a_missing_file_is_written_from_the_template_readable_only_by_its_owner() {
        let d = Dir::new("new");
        let path = d.file("sub/server.toml");
        let (f, notes) = SettingsFile::open(&path, None).unwrap();
        assert_eq!(f.settings(), &Settings::default());
        assert_eq!(std::fs::read_to_string(&path).unwrap(), TEMPLATE);
        assert!(notes[0].contains("wrote"), "{notes:?}");
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            assert_eq!(std::fs::metadata(&path).unwrap().permissions().mode() & 0o777, 0o600);
        }
        // Opened again: nothing to say.
        assert!(SettingsFile::open(&path, None).unwrap().1.is_empty());
    }

    #[test]
    fn a_change_rewrites_only_its_own_line() {
        let d = Dir::new("edit");
        let path = d.file("server.toml");
        let mine = TEMPLATE.replace("[radio]\n", "[radio]\n# my radio, on the shack network\n");
        std::fs::write(&path, &mine).unwrap();
        let (mut f, _) = SettingsFile::open(&path, None).unwrap();
        f.update_with(|s| {
            s.radio.source = Source::Icom;
            s.radio.host = " 192.168.1.50 ".into();
            s.radio.user = "n0ypr".into();
            s.station.call = "n0ypr".into();
        })
        .unwrap();
        let text = std::fs::read_to_string(&path).unwrap();
        let changed: Vec<_> = mine.lines().zip(text.lines()).filter(|(a, b)| a != b).map(|(_, b)| b.to_string()).collect();
        assert_eq!(mine.lines().count(), text.lines().count(), "{text}");
        assert_eq!(changed.len(), 4, "{changed:#?}");
        assert!(text.contains("# my radio, on the shack network"));
        // Trailing comments stay in their column.
        let col = |l: &str| l.find('#');
        assert!(changed.iter().all(|l| col(l) == Some(30) || l.starts_with("source")), "{changed:#?}");
        assert!(changed.iter().any(|l| l.starts_with("host = \"192.168.1.50\"") && l.contains("# icom, openwebrx")), "{changed:#?}");
        assert!(changed.iter().any(|l| l.starts_with("call = \"N0YPR\"")), "normalised: {changed:#?}");
        let (again, _) = SettingsFile::open(&path, None).unwrap();
        assert_eq!(again.settings(), f.settings());
    }

    #[test]
    fn unacceptable_settings_are_refused_with_every_reason_and_nothing_is_written() {
        let d = Dir::new("bad");
        let path = d.file("server.toml");
        let (mut f, _) = SettingsFile::open(&path, None).unwrap();
        let errs = f
            .update_with(|s| {
                s.station.grid = "DN7".into();
                s.radio.source = Source::Icom;
                s.transmit.device = "USB".into();
                s.transmit.wav = "/tmp".into();
                s.transmit.data_ptt = true;
                s.decode.depth = 4;
                s.web.listen = "everywhere".into();
            })
            .unwrap_err();
        let fields: Vec<_> = errs.iter().map(|e| format!("{}.{}", e.section, e.field)).collect();
        assert_eq!(fields, ["station.grid", "radio.host", "radio.user", "transmit.wav", "transmit.data-ptt", "decode.depth", "web.listen"]);
        assert_eq!(std::fs::read_to_string(&path).unwrap(), TEMPLATE);
        assert_eq!(f.settings(), &Settings::default());
    }

    #[test]
    fn a_typo_in_the_file_is_an_error_naming_it() {
        let d = Dir::new("typo");
        let path = d.file("server.toml");
        std::fs::write(&path, "[radio]\nsorce = \"icom\"\n").unwrap();
        let e = SettingsFile::open(&path, None).unwrap_err();
        assert!(e.contains("sorce") && e.contains("server.toml"), "{e}");
        std::fs::write(&path, "[radio]\nsource = \"yaesu\"\n").unwrap();
        let e = SettingsFile::open(&path, None).unwrap_err();
        assert!(e.contains("yaesu"), "{e}");
        std::fs::write(&path, "[radio]\nsource = \"icom\"\n").unwrap();
        let e = SettingsFile::open(&path, None).unwrap_err();
        assert!(e.contains("[radio] host") && e.contains("[radio] user"), "{e}");
    }

    #[test]
    fn an_old_flat_file_is_rewritten_in_sections_and_kept() {
        let d = Dir::new("flat");
        let path = d.file("server.toml");
        let old = "# my station\nsource = \"icom\"\nhost = \"192.168.1.50\"\nicom_user = \"n0ypr\"\nicom-password = \"secret\"\n\
                   freq = 14074\ndepth = 2\nclock = \"decodes\"\nweb = \"0.0.0.0:9000\"\ncall = \"N0YPR\"\ngrid = \"DN70\"\n\
                   tx-wav = \"/tmp/tx\"\nrigctld = \"localhost\"\ndata-ptt = true\nhold-tx = true\nno-psk = true\n\
                   psk-minutes = 30\npsk-send = true\ntx-level = 0.3\n";
        std::fs::write(&path, old).unwrap();
        let (f, notes) = SettingsFile::open(&path, None).unwrap();
        let s = f.settings();
        assert_eq!((s.radio.source, s.radio.host.as_str(), s.radio.user.as_str(), s.radio.password.as_str()), (Source::Icom, "192.168.1.50", "n0ypr", "secret"));
        assert_eq!((s.radio.freq, s.decode.depth, s.clock.mode, s.web.listen.as_str()), (14074.0, 2, ClockSource::Decodes, "0.0.0.0:9000"));
        assert_eq!((s.station.call.as_str(), s.station.grid.as_str()), ("N0YPR", "DN70"));
        assert_eq!((s.transmit.wav.as_str(), s.transmit.rigctld.as_str(), s.transmit.data_ptt, s.transmit.hold_tx), ("/tmp/tx", "localhost", true, true));
        assert_eq!((s.pskreporter.query, s.pskreporter.minutes, s.pskreporter.send), (false, 30, true));
        assert_eq!(std::fs::read_to_string(d.file("server.toml.bak")).unwrap(), old);
        assert!(notes.iter().any(|n| n.contains("tx-level")), "{notes:?}");
        let text = std::fs::read_to_string(&path).unwrap();
        assert!(text.contains("[radio]") && text.contains("# icom: the network user name"), "the template's comments: {text}");
        // Read as sections from now on.
        let (again, notes) = SettingsFile::open(&path, None).unwrap();
        assert_eq!(again.settings(), s);
        assert!(notes.is_empty());
        // Something that was never an option is refused, and the file left alone.
        std::fs::write(&path, "sauce = 1\n").unwrap();
        assert!(SettingsFile::open(&path, None).unwrap_err().contains("sauce"));
        assert_eq!(std::fs::read_to_string(&path).unwrap(), "sauce = 1\n");
    }

    #[test]
    fn the_callsign_from_station_json_moves_into_the_settings() {
        let d = Dir::new("ident");
        let (path, json) = (d.file("server.toml"), d.file("station.json"));
        std::fs::write(&json, "{\"call\": \"N0YPR\", \"grid\": \"DN70LQ\"}\n").unwrap();
        let (f, notes) = SettingsFile::open(&path, Some(&json)).unwrap();
        assert_eq!((f.settings().station.call.as_str(), f.settings().station.grid.as_str()), ("N0YPR", "DN70LQ"));
        assert!(notes.iter().any(|n| n.contains("station.json")), "{notes:?}");
        assert!(std::fs::read_to_string(&path).unwrap().contains("call = \"N0YPR\""));
        // Once the settings have a callsign, station.json is not looked at.
        std::fs::write(&json, "{\"call\": \"K1ABC\", \"grid\": \"\"}\n").unwrap();
        assert_eq!(SettingsFile::open(&path, Some(&json)).unwrap().0.settings().station.call, "N0YPR");
    }

    #[test]
    fn the_web_ui_never_sees_the_secrets_and_cannot_change_the_web_password() {
        let mut s = Settings::default();
        s.radio.password = "radio secret".into();
        s.web.password = crate::auth::hash_password("web secret").unwrap();
        s.web.session_secret = "abc".into();
        let shown = s.to_public();
        let text = shown.to_string();
        assert!(!text.contains("radio secret") && !text.contains("argon2") && !text.contains("\"abc\""), "{text}");
        assert_eq!(shown["radio"]["password_set"], true);

        // Sent back as shown, with a change: secrets kept.
        let mut sent = shown.clone();
        sent["station"]["call"] = "N0YPR".into();
        sent["web"]["password"] = "hacked".into();
        sent["web"]["session-secret"] = "hacked".into();
        let got = s.with_changes(&sent).unwrap();
        assert_eq!(got.station.call, "N0YPR");
        assert_eq!((got.radio.password.as_str(), got.web.session_secret.as_str()), ("radio secret", "abc"));
        assert_eq!(got.web.password, s.web.password);
        // A new radio password only when sent; a section left out is unchanged.
        let got = s.with_changes(&serde_json::json!({ "radio": { "password": "new one" } })).unwrap();
        assert_eq!((got.radio.password.as_str(), got.station.call.as_str()), ("new one", ""));
        // Nonsense is refused.
        for bad in [serde_json::json!({ "radoi": {} }), serde_json::json!({ "radio": { "sorce": "icom" } }), serde_json::json!({ "decode": { "depth": "deep" } }), serde_json::json!(3)] {
            assert!(s.with_changes(&bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn a_websdr_needs_its_address_and_dial_and_takes_a_pasted_page_url() {
        let mut s = Settings::default();
        s.radio.source = Source::Websdr;
        s.radio.freq = 0.0;
        let fields: Vec<_> = s.validate().unwrap_err().iter().map(|e| e.field).collect();
        assert_eq!(fields, ["host", "freq"]);
        s.radio.host = "http://websdr2.sdrutah.org:8902/index1a.html?tune=14290usb".into();
        s.radio.freq = 14074.0;
        s.normalise();
        assert_eq!((s.radio.host.as_str(), s.radio.port), ("websdr2.sdrutah.org", 8902));
        assert_eq!(s.validate(), Ok(()));
        s.radio.port = 0;
        assert_eq!(s.radio.port_or_default(), 8901);
        s.transmit.wav = "/tmp/tx".into();
        assert_eq!(s.validate(), Ok(()), "receive from a WebSDR, transmit elsewhere");
    }

    #[test]
    fn a_page_url_typed_into_the_file_becomes_the_host_and_port() {
        let d = Dir::new("url");
        let path = d.file("server.toml");
        std::fs::write(&path, "[radio]\nsource = \"websdr\"\nhost = \"http://websdr2.sdrutah.org:8902/index1a.html?tune=14290usb\"  # the page\nfreq = 14074.0\n").unwrap();
        let (f, _) = SettingsFile::open(&path, None).unwrap();
        assert_eq!((f.settings().radio.host.as_str(), f.settings().radio.port), ("websdr2.sdrutah.org", 8902));
        let text = std::fs::read_to_string(&path).unwrap();
        assert!(text.contains("host = \"websdr2.sdrutah.org\"") && text.contains("# the page"), "saved tidied, comment kept: {text}");
    }
}
