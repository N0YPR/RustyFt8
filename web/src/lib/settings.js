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
  labels: "none",     // callsign labels on the waterfall: none, cq, all
  mode: "FT8",        // slot period for the waterfall's slot lines: FT8 15 s, FT4 7.5 s
  view: "decodes",    // the phone-sized layout's current view
};

const KEY = "rustyft8.settings";

export function createSettings() {
  let saved = {};
  try { saved = JSON.parse(localStorage.getItem(KEY) || "{}"); } catch { /* storage unavailable */ }
  const s = reactive({ ...DEFAULTS });
  for (const k of Object.keys(DEFAULTS)) {
    if (k in saved && typeof saved[k] === typeof DEFAULTS[k]) s[k] = saved[k];
  }
  watch(s, () => {
    try { localStorage.setItem(KEY, JSON.stringify(s)); } catch { /* storage unavailable */ }
  }, { deep: true });
  return s;
}

export const slotSeconds = (mode) => (mode === "FT4" ? 7.5 : 15);
export const signalHz = (mode) => (mode === "FT4" ? 83 : 50);   // occupied bandwidth
