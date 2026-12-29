// SPDX-FileCopyrightText: 2026 John Rudolf Lewis (N0YPR)
// SPDX-License-Identifier: GPL-3.0-or-later
//! Builds the browser UI (`web/` at the repository root) and embeds it in the binary.
//!
//! With the `web` feature on:
//!
//! * If `npm` is available, run `npm ci` (first time only) and `npm run build` whenever the UI
//!   sources change, then embed `web/dist`.
//! * If it is not, or `web/` holds no UI sources (a Rust-only machine), embed whatever `web/dist` already holds, or
//!   nothing: the server then serves a page saying the UI was not built. The Rust side never
//!   needs Node to compile or test.
//!
//! Set `RUSTYFT8_SKIP_UI_BUILD=1` to skip npm even when it is installed, or
//! `RUSTYFT8_REQUIRE_UI=1` (as CI does) to fail the build instead of falling back.
//!
//! The output is `$OUT_DIR/ui_assets.rs`: `pub static ASSETS: &[(&str, &[u8])]`, one entry per
//! file in `web/dist`, keyed by its path relative to `dist` with `/` separators.

use std::path::{Path, PathBuf};
use std::process::Command;
use std::{env, fs};

fn main() {
    let manifest = PathBuf::from(env::var("CARGO_MANIFEST_DIR").unwrap());
    let web = manifest.join("../../web");
    let dist = web.join("dist");
    let out = PathBuf::from(env::var("OUT_DIR").unwrap()).join("ui_assets.rs");
    println!("cargo:rerun-if-env-changed=RUSTYFT8_SKIP_UI_BUILD");
    println!("cargo:rerun-if-env-changed=RUSTYFT8_REQUIRE_UI");
    let require = env::var_os("RUSTYFT8_REQUIRE_UI").is_some_and(|v| v != "0" && !v.is_empty());

    if env::var_os("CARGO_FEATURE_WEB").is_none() {
        fs::write(&out, "pub static ASSETS: &[(&str, &[u8])] = &[];\n").unwrap();
        return;
    }

    for p in ["src", "public", "index.html", "package.json", "package-lock.json", "vite.config.js"] {
        println!("cargo:rerun-if-changed={}", web.join(p).display());
    }

    let skip = env::var_os("RUSTYFT8_SKIP_UI_BUILD").is_some_and(|v| v != "0" && !v.is_empty());
    let have_sources = web.join("package.json").is_file();
    if !skip && have_sources && npm_available() {
        if !web.join("node_modules").is_dir() {
            npm(&web, &["ci"]);
        }
        npm(&web, &["run", "build"]);
    } else {
        // Not building it here: pick up a dist/ built some other way when it changes. (Not
        // watched when npm builds it, or writing it would trigger the next rebuild.)
        println!("cargo:rerun-if-changed={}", dist.display());
        if !dist.join("index.html").is_file() {
            let why = if !have_sources {
                "web/ has no package.json"
            } else if skip {
                "npm skipped"
            } else {
                "npm not found"
            };
            if require {
                panic!("RUSTYFT8_REQUIRE_UI is set but the web UI cannot be built ({why}) and web/dist is empty");
            }
            println!(
                "cargo:warning=web UI not built ({why}); the server will serve a placeholder page. \
                 Install Node.js, or run `npm ci && npm run build` in web/."
            );
        }
    }

    let mut files = Vec::new();
    if dist.is_dir() {
        collect(&dist, &dist, &mut files);
    }
    files.sort();
    let mut src = String::from("pub static ASSETS: &[(&str, &[u8])] = &[\n");
    for (rel, abs) in &files {
        src.push_str(&format!("    ({rel:?}, include_bytes!({:?})),\n", abs.display().to_string()));
    }
    src.push_str("];\n");
    fs::write(&out, src).unwrap();
}

fn npm_cmd() -> Command {
    Command::new(if cfg!(windows) { "npm.cmd" } else { "npm" })
}

fn npm_available() -> bool {
    npm_cmd().arg("--version").output().is_ok_and(|o| o.status.success())
}

fn npm(dir: &Path, args: &[&str]) {
    let out = npm_cmd().args(args).current_dir(dir).output().unwrap_or_else(|e| panic!("npm {}: {e}", args.join(" ")));
    if !out.status.success() {
        panic!(
            "`npm {}` in {} failed:\n{}\n{}",
            args.join(" "),
            dir.display(),
            String::from_utf8_lossy(&out.stdout),
            String::from_utf8_lossy(&out.stderr)
        );
    }
}

fn collect(root: &Path, dir: &Path, files: &mut Vec<(String, PathBuf)>) {
    for entry in fs::read_dir(dir).unwrap() {
        let path = entry.unwrap().path();
        if path.is_dir() {
            collect(root, &path, files);
        } else {
            let rel = path.strip_prefix(root).unwrap().components().map(|c| c.as_os_str().to_string_lossy()).collect::<Vec<_>>().join("/");
            files.push((rel, path.canonicalize().unwrap()));
        }
    }
}
