// SPDX-FileCopyrightText: 2026 John Rudolf Lewis (N0YPR)
// SPDX-License-Identifier: GPL-3.0-or-later
//
// Canned band activity for the fake server: decodes shaped as the server sends them (with
// `info`, as its enrichment fills it in for a station at DN70), PSKReporter spots, and
// waterfall rows with a few signals in them.

/** Where a 4-character grid's centre is: [lat, lon]. */
export function gridCentre(grid) {
  const g = grid.toUpperCase();
  const lon = (g.charCodeAt(0) - 65) * 20 - 180 + Number(g[2]) * 2 + 1;
  const lat = (g.charCodeAt(1) - 65) * 10 - 90 + Number(g[3]) + 0.5;
  return [lat, lon];
}

export const COUNTRIES = {
  K: { name: "United States", prefix: "K", continent: "NA", cq_zone: 5, itu_zone: 8, lat: 37.53, lon: -91.67 },
  VE: { name: "Canada", prefix: "VE", continent: "NA", cq_zone: 5, itu_zone: 9, lat: 44.35, lon: -78.75 },
  JA: { name: "Japan", prefix: "JA", continent: "AS", cq_zone: 25, itu_zone: 45, lat: 36.4, lon: 138.38 },
  EA: { name: "Spain", prefix: "EA", continent: "EU", cq_zone: 14, itu_zone: 37, lat: 40.37, lon: -4.88 },
  VK: { name: "Australia", prefix: "VK", continent: "OC", cq_zone: 30, itu_zone: 59, lat: -23.7, lon: 132.33 },
};

/** `info` for a station heard with a grid, as the server's enrichment produces it. */
export function info(call, grid, country, { km, bearing, regions = [], inMsg = true } = {}) {
  const [lat, lon] = grid ? gridCentre(grid) : [COUNTRIES[country].lat, COUNTRIES[country].lon];
  return {
    call, grid: grid ?? null, grid_in_msg: !!grid && inMsg, km: km ?? null, bearing: bearing ?? null,
    country: COUNTRIES[country], regions, lat, lon, pos: grid ? "grid" : "country", new: null,
  };
}

/** One slot's worth of decodes. */
export const BAND = [
  { snr: -7, dt: 0.2, freq: 1554, msg: "CQ AB9QT EN55", info: info("AB9QT", "EN55", "K", { km: 1520, bearing: 72, regions: ["US-WI"] }) },
  { snr: -11, dt: 0.1, freq: 1611, msg: "W4OVZ KB3ZLY RRR", info: info("KB3ZLY", null, "K") },
  { snr: 3, dt: -0.3, freq: 1663, msg: "W4UTZ NI9Z -05", info: info("NI9Z", null, "K") },
  { snr: -15, dt: 0.4, freq: 812, msg: "CQ JA1XYZ PM95", info: info("JA1XYZ", "PM95", "JA", { km: 8790, bearing: 305 }) },
  { snr: -18, dt: 0.6, freq: 2210, msg: "CQ DX EA8ABC IL18", info: info("EA8ABC", "IL18", "EA", { km: 8460, bearing: 70 }) },
  { snr: -2, dt: 0.0, freq: 1502, msg: "AA2H KF0SPZ -04", info: info("KF0SPZ", null, "K") },
  { snr: -20, dt: 0.9, freq: 2950, msg: "CQ VK3QQ QF22", info: info("VK3QQ", "QF22", "VK", { km: 13400, bearing: 240 }) },
  { snr: 1, dt: 0.1, freq: 1200, msg: "CQ VE3KP FN03", info: info("VE3KP", "FN03", "VE", { km: 2190, bearing: 70, regions: ["CA-ON"] }) },
];

/** PSKReporter spots: stations that heard N0YPR, `ageSec` ago. */
export function spots(now = Date.now() / 1000) {
  return [
    ["K1ABC", "FN42", -12, 30], ["W6XYZ", "CM87", -3, 120], ["KH6AA", "BL11", -19, 240], ["G4ABC", "IO91", -21, 400],
  ].map(([call, grid, snr, age]) => {
    const [lat, lon] = gridCentre(grid);
    return { call, grid, snr, freq: 14_075_512, mode: "FT8", time: now - age, lat, lon };
  });
}

/**
 * A waterfall row while we transmit: the receiver is muted, so only a low floor and our own
 * signal (the radio's monitor of what we send) at `txHz`. `tone` is which of FT8's 8 tones,
 * 6.25 Hz apart, is going out (a pseudo-random sequence, not a real encoding); null sends a
 * steady tone at `txHz` (Tune).
 */
export function txRowBins(txHz, tone, n = 1120, binHz = 3.125) {
  const bins = new Uint8Array(n);
  for (let i = 0; i < n; i++) bins[i] = 8 + ((i * 7919) % 9);
  const i = Math.round((txHz + (tone ?? 0) * 6.25) / binHz);
  if (i >= 0 && i < n) {
    bins[i] = 250;
    if (i > 0) bins[i - 1] = 140;
    if (i + 1 < n) bins[i + 1] = 140;
  }
  return bins;
}

/**
 * A waterfall row of `n` bins with noise and the BAND signals (8 tones, 6.25 Hz apart). The
 * default, 1120 bins of 3.125 Hz, is 0-3500 Hz, as the server sends. `signals: false` gives
 * just the noise: the quiet gap at the end of each slot, after everyone has stopped sending.
 */
export function rowBins(n = 1120, binHz = 3.125, seed = Math.random(), { signals = true } = {}) {
  const bins = new Uint8Array(n);
  let x = Math.floor(seed * 2 ** 31) || 1;
  for (let i = 0; i < n; i++) {
    x = (x * 1103515245 + 12345) & 0x7fffffff;
    bins[i] = 30 + (x % 40);
  }
  for (const d of signals ? BAND : []) {
    const lvl = Math.max(80, Math.min(250, 200 + d.snr * 5));
    const tone = Math.floor((x >> 8) % 8);
    for (let k = 0; k < 8; k++) {
      const i = Math.round((d.freq + k * 6.25) / binHz);
      if (i < n) bins[i] = k === tone ? lvl : Math.max(bins[i], lvl - 70);
    }
  }
  return bins;
}
