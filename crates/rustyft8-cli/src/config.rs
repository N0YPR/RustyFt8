// SPDX-FileCopyrightText: 2026 John Rudolf Lewis (N0YPR)
// SPDX-License-Identifier: GPL-3.0-or-later
//! `rustyft8 server`'s config file: every option the command line takes, as TOML, with the
//! command line winning where both give one.
//!
//! ```toml
//! source = "soundcard"
//! device = "USB Audio CODEC"
//! tx-device = "USB Audio CODEC"
//! rigctld = "localhost"
//! data-ptt = true
//! tx-level = 0.3
//! ```
//!
//! Keys are the long option names, with `-` or `_`. The file is `--config PATH`, else
//! `~/.rustyft8/server.toml` when it exists. It works by turning the file into options
//! placed before the ones typed, and the `server` command lets a later option replace an
//! earlier one, so clap still checks every value and the command line overrides the file.
//! A flag the file turns on (`data-ptt = true`) cannot be turned off from the command line;
//! leave it out of the file instead.

use clap::{ArgAction, CommandFactory};
use std::ffi::OsString;
use std::path::{Path, PathBuf};

/// The subcommand that reads a config file.
const COMMAND: &str = "server";

/// `args` (the whole command line, program name first) with the config file's options inserted
/// right after `server`. Other commands are returned untouched. `home` is where to look for
/// `.rustyft8/server.toml` when no `--config` is given.
pub fn with_config<C: CommandFactory>(args: Vec<OsString>, home: Option<&Path>) -> Result<Vec<OsString>, String> {
    if args.get(1).and_then(|a| a.to_str()) != Some(COMMAND) {
        return Ok(args);
    }
    let path = match explicit_path(&args[2..])? {
        Some(p) => p,
        None => match home.map(|h| h.join(".rustyft8").join("server.toml")) {
            Some(p) if p.exists() => p,
            _ => return Ok(args),
        },
    };
    let text = std::fs::read_to_string(&path).map_err(|e| format!("{}: {e}", path.display()))?;
    let options = to_options::<C>(&text).map_err(|e| format!("{}: {e}", path.display()))?;
    eprintln!("config: {}", path.display());
    let mut out = args[..2].to_vec();
    out.extend(options.into_iter().map(OsString::from));
    out.extend_from_slice(&args[2..]);
    Ok(out)
}

/// `--config PATH` or `--config=PATH`, if given.
fn explicit_path(args: &[OsString]) -> Result<Option<PathBuf>, String> {
    let mut it = args.iter();
    while let Some(a) = it.next() {
        let Some(a) = a.to_str() else { continue };
        if a == "--" {
            break;
        }
        if a == "--config" {
            return it.next().map(|p| Some(PathBuf::from(p))).ok_or_else(|| "--config needs a file".into());
        }
        if let Some(p) = a.strip_prefix("--config=") {
            return Ok(Some(PathBuf::from(p)));
        }
    }
    Ok(None)
}

/// The command-line options a config file stands for, checked against `server`'s options.
fn to_options<C: CommandFactory>(text: &str) -> Result<Vec<String>, String> {
    let table: toml::Table = text.parse().map_err(|e: toml::de::Error| e.to_string())?;
    let cmd = C::command();
    let server = cmd.find_subcommand(COMMAND).expect("the server subcommand");
    let mut out = Vec::new();
    for (key, value) in &table {
        let name = key.replace('_', "-");
        let arg = server
            .get_arguments()
            .find(|a| a.get_long() == Some(name.as_str()) && name != "config" && name != "help")
            .ok_or_else(|| format!("unknown option `{key}` (see `rustyft8 server --help`)"))?;
        let flag = matches!(arg.get_action(), ArgAction::SetTrue);
        let option = format!("--{name}");
        match value {
            toml::Value::Boolean(on) if flag => {
                if *on {
                    out.push(option);
                }
            }
            _ if flag => return Err(format!("`{key}` is a flag: true or false")),
            toml::Value::String(s) => out.extend([option, s.clone()]),
            toml::Value::Integer(n) => out.extend([option, n.to_string()]),
            toml::Value::Float(x) => out.extend([option, x.to_string()]),
            _ => return Err(format!("`{key}` needs a string or a number")),
        }
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;
    use clap::Parser;

    #[derive(Parser, Debug)]
    struct Cli {
        #[command(subcommand)]
        cmd: Cmd,
    }

    #[derive(clap::Subcommand, Debug)]
    enum Cmd {
        #[command(args_override_self = true)]
        Server {
            #[arg(long, default_value = "soundcard")]
            source: String,
            #[arg(long)]
            device: Option<String>,
            #[arg(long, default_value_t = 0.5)]
            tx_level: f32,
            #[arg(long, default_value_t = 3)]
            depth: i32,
            #[arg(long)]
            data_ptt: bool,
            #[arg(long)]
            hold_tx: bool,
            #[arg(long)]
            config: Option<String>,
        },
        Listen {
            #[arg(long)]
            device: Option<String>,
        },
    }

    fn os(v: &[&str]) -> Vec<OsString> {
        v.iter().map(OsString::from).collect()
    }

    /// A scratch directory of its own under the system temp dir, holding `home/.rustyft8/server.toml`.
    fn home_with(text: &str) -> PathBuf {
        use std::sync::atomic::{AtomicU32, Ordering};
        static N: AtomicU32 = AtomicU32::new(0);
        let home = std::env::temp_dir().join(format!("rustyft8-config-{}-{}", std::process::id(), N.fetch_add(1, Ordering::SeqCst)));
        std::fs::create_dir_all(home.join(".rustyft8")).unwrap();
        std::fs::write(home.join(".rustyft8").join("server.toml"), text).unwrap();
        home
    }

    fn parse(args: &[&str], home: &Path) -> Cmd {
        Cli::try_parse_from(with_config::<Cli>(os(args), Some(home)).unwrap()).unwrap().cmd
    }

    const FILE: &str = "source = \"openwebrx\"\ndevice = \"USB Audio CODEC\"\ntx_level = 0.3\ndepth = 2\ndata-ptt = true\nhold-tx = false\n";

    #[test]
    fn the_file_supplies_options_and_the_command_line_overrides_them() {
        let home = home_with(FILE);
        let Cmd::Server { source, device, tx_level, depth, data_ptt, hold_tx, .. } = parse(&["rustyft8", "server", "--depth", "1"], &home) else {
            panic!()
        };
        assert_eq!(source, "openwebrx");
        assert_eq!(device.as_deref(), Some("USB Audio CODEC"));
        assert_eq!(tx_level, 0.3);
        assert_eq!(depth, 1, "the command line wins");
        assert!(data_ptt);
        assert!(!hold_tx);
    }

    #[test]
    fn an_explicit_config_replaces_the_one_in_home() {
        let home = home_with(FILE);
        let other = home.join("other.toml");
        std::fs::write(&other, "source = \"kiwisdr\"\n").unwrap();
        let p = other.to_str().unwrap();
        for args in [vec!["rustyft8", "server", "--config", p], vec!["rustyft8", "server", &format!("--config={p}")]] {
            let Cmd::Server { source, device, .. } = parse(&args, &home) else { panic!() };
            assert_eq!(source, "kiwisdr");
            assert_eq!(device, None, "the home file is not read as well");
        }
    }

    #[test]
    fn no_file_means_the_defaults() {
        let home = std::env::temp_dir().join("rustyft8-config-nonexistent-home");
        let Cmd::Server { source, data_ptt, .. } = parse(&["rustyft8", "server"], &home) else { panic!() };
        assert_eq!(source, "soundcard");
        assert!(!data_ptt);
    }

    #[test]
    fn other_commands_ignore_the_file() {
        let home = home_with(FILE);
        let Cmd::Listen { device } = parse(&["rustyft8", "listen"], &home) else { panic!() };
        assert_eq!(device, None);
    }

    #[test]
    fn mistakes_in_the_file_are_reported_with_its_name() {
        for (text, want) in [
            ("sorce = \"x\"\n", "unknown option `sorce`"),
            ("data-ptt = \"yes\"\n", "`data-ptt` is a flag"),
            ("device = [1]\n", "needs a string or a number"),
            ("device = \n", "server.toml"),
            ("config = \"x\"\n", "unknown option `config`"),
        ] {
            let home = home_with(text);
            let err = with_config::<Cli>(os(&["rustyft8", "server"]), Some(&home)).unwrap_err();
            assert!(err.contains("server.toml") && err.contains(want), "{text:?}: {err}");
        }
        let err = with_config::<Cli>(os(&["rustyft8", "server", "--config", "/nonexistent/x.toml"]), None).unwrap_err();
        assert!(err.contains("/nonexistent/x.toml"), "{err}");
    }

    #[test]
    fn a_bad_value_is_caught_by_clap_as_if_typed() {
        let home = home_with("depth = \"deep\"\n");
        let args = with_config::<Cli>(os(&["rustyft8", "server"]), Some(&home)).unwrap();
        assert!(Cli::try_parse_from(args).is_err());
    }

    #[test]
    fn the_real_server_command_takes_every_option_from_the_file() {
        let home = home_with("source = \"file\"\nfile = \"a.wav\"\nweb = \"127.0.0.1:9000\"\ncall = \"N0YPR\"\nrigctld = \"pi:4532\"\ndata_ptt = true\nfreq = 14074\ndepth = 2\n");
        let args = with_config::<crate::Cli>(os(&["rustyft8", "server", "--freq", "7074"]), Some(&home)).unwrap();
        let crate::Cmd::Server { rx, web, call, rigctld, data_ptt, .. } = crate::Cli::try_parse_from(args).unwrap().cmd else { panic!() };
        assert_eq!((rx.source.as_str(), rx.file.as_deref(), rx.depth), ("file", Some("a.wav"), 2));
        assert_eq!(rx.freq, 7074.0, "the command line wins");
        assert_eq!((web.as_str(), call.as_deref(), rigctld.as_deref(), data_ptt), ("127.0.0.1:9000", Some("N0YPR"), Some("pi:4532"), true));
    }

    #[test]
    fn the_example_file_names_every_option_correctly() {
        // Uncomment each `# key = value` line of server.example.toml: all must be real options.
        let text: String = include_str!("../server.example.toml")
            .lines()
            .filter_map(|l| l.strip_prefix("# ").filter(|r| r.split_once(" = ").is_some_and(|(k, _)| k.chars().all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-'))))
            .map(|l| format!("{l}\n"))
            .collect();
        let options = to_options::<crate::Cli>(&text).unwrap();
        let documented = text.lines().count();
        let cmd = <crate::Cli as CommandFactory>::command();
        let all = cmd.find_subcommand(COMMAND).unwrap().get_arguments().filter(|a| a.get_long().is_some_and(|l| l != "config" && l != "help")).count();
        assert_eq!(documented, all, "server.example.toml should list every option once");
        assert!(!options.is_empty());
    }
}
