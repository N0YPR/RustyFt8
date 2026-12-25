// SPDX-FileCopyrightText: 2026 John Rudolf Lewis (N0YPR)
// SPDX-License-Identifier: GPL-3.0-or-later
//
// Per-device display settings, remembered in localStorage (a convenience only: everything
// works with storage blocked).

import { reactive, watch } from "vue";

const DEFAULTS = {
  range: 30,          // dB of signal above the zero that the palette spans
  zero: 6,            // dB above the noise floor where colour starts
  palette: "classic",
  smooth: true,
  labels: "all",      // callsign labels on the waterfall: none, cq, all
  mode: "FT8",        // slot period for the waterfall's slot lines: FT8 15 s, FT4 7.5 s
  view: "decodes",    // the phone-sized layout's current view
  panel: "waterfall", // what the top pane shows: waterfall or globe
  // The globe: which stations to show.
  globeHeard: "all",  // stations we hear: every decode, or only those calling CQ
  globeRx: true,      // we hear them
  globeTx: true,      // they hear us (PSKReporter)
  globeBoth: true,    // both
  globeQso: true,     // worked this session
};

const KEY = "rustyft8.settings";
// Bumped when a default changes in a way that should reach browsers that saved the old one.
// 2: callsign labels on by default (they were off, and every browser saved "none").
const VERSION = 2;

export function createSettings() {
  let saved = {};
  try { saved = JSON.parse(localStorage.getItem(KEY) || "{}"); } catch { /* storage unavailable */ }
  if ((saved.version ?? 1) < 2) delete saved.labels;
  const s = reactive({ ...DEFAULTS });
  for (const k of Object.keys(DEFAULTS)) {
    if (k in saved && typeof saved[k] === typeof DEFAULTS[k]) s[k] = saved[k];
  }
  const save = () => {
    try { localStorage.setItem(KEY, JSON.stringify({ ...s, version: VERSION })); } catch { /* storage unavailable */ }
  };
  watch(s, save, { deep: true });
  save();
  return s;
}

export const slotSeconds = (mode) => (mode === "FT4" ? 7.5 : 15);
export const signalHz = (mode) => (mode === "FT4" ? 83 : 50);   // occupied bandwidth
