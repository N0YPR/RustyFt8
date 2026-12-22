// SPDX-FileCopyrightText: 2026 John Rudolf Lewis (N0YPR)
// SPDX-License-Identifier: GPL-3.0-or-later
//! Callsign hash tables (10/12/22 bit) and the operator's own calls.

use super::*;

/// State shared across messages: callsign hash tables and the operator's own calls.
#[derive(Clone)]
pub struct Context {
    calls10: Vec<String>,
    calls12: Vec<String>,
    /// Most-recent-first list of (22-bit hash, callsign).
    calls22: Vec<(u32, String)>,
    pub my_call: String,
    pub dx_call: String,
    pub(super) hashmy12: Option<u32>,
    pub(super) hashmy22: Option<u32>,
    pub(super) hashdx10: Option<u32>,
}

impl Default for Context {
    fn default() -> Self {
        Self::new()
    }
}

impl Context {
    pub fn new() -> Self {
        Context {
            calls10: vec![String::new(); 1024],
            calls12: vec![String::new(); 4096],
            calls22: Vec::new(),
            my_call: String::new(),
            dx_call: String::new(),
            hashmy12: None,
            hashmy22: None,
            hashdx10: None,
        }
    }

    /// Set the operator's callsign (used to resolve hashed own-call and for AP decoding).
    pub fn set_my_call(&mut self, call: &str) {
        self.my_call = call.trim().to_uppercase();
        if self.my_call.len() > 2 {
            let c = self.my_call.clone();
            if let Some((_, n12, n22)) = self.save_hash_call(&c) {
                self.hashmy12 = Some(n12);
                self.hashmy22 = Some(n22);
            }
        } else {
            self.hashmy12 = None;
            self.hashmy22 = None;
        }
    }

    /// Set the DX callsign, used to resolve hashed `<...>` forms in received messages.
    pub fn set_dx_call(&mut self, call: &str) {
        self.dx_call = call.trim().to_uppercase();
        if self.dx_call.len() > 2 {
            self.hashdx10 = Some(callsign_hash(&self.dx_call, 10));
        } else {
            self.hashdx10 = None;
        }
    }

    /// `save_hash_call`: remember a callsign under its 10, 12 and 22-bit hashes.
    pub fn save_hash_call(&mut self, c13: &str) -> Option<(u32, u32, u32)> {
        let mut cw = c13.to_string();
        if cw.starts_with(' ') || cw.starts_with("<...>") || cw.is_empty() {
            return None;
        }
        if cw.starts_with('<') {
            cw.remove(0);
        }
        if let Some(i) = cw.find('>') {
            cw.truncate(i);
        }
        let cw = cw.trim_end().to_string();
        if cw.len() < 3 {
            return None;
        }
        let n10 = callsign_hash(&cw, 10);
        if cw != self.my_call {
            self.calls10[n10 as usize] = cw.clone();
        }
        let n12 = callsign_hash(&cw, 12);
        if cw != self.my_call {
            self.calls12[n12 as usize] = cw.clone();
        }
        let n22 = callsign_hash(&cw, 22);
        if let Some(e) = self.calls22.iter_mut().find(|e| e.0 == n22) {
            e.1 = cw;
        } else {
            self.calls22.insert(0, (n22, cw));
            self.calls22.truncate(MAXHASH);
        }
        Some((n10, n12, n22))
    }

    pub(super) fn call_from_hash10(&self, n10: u32) -> String {
        let s = &self.calls10[(n10 & 1023) as usize];
        if s.is_empty() {
            "<...>".into()
        } else {
            format!("<{}>", s)
        }
    }
    pub(super) fn call_from_hash12(&self, n12: u32) -> String {
        let s = &self.calls12[(n12 & 4095) as usize];
        if s.is_empty() {
            "<...>".into()
        } else {
            format!("<{}>", s)
        }
    }
    pub(super) fn call_from_hash22(&self, n22: u32) -> String {
        match self.calls22.iter().find(|e| e.0 == n22) {
            Some(e) => format!("<{}>", e.1),
            None => "<...>".into(),
        }
    }

    /// Number of distinct callsigns known by 22-bit hash.
    pub fn known_calls(&self) -> usize {
        self.calls22.len()
    }
}
