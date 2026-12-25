// SPDX-FileCopyrightText: 2026 John Rudolf Lewis (N0YPR)
// SPDX-License-Identifier: GPL-3.0-or-later
//
// Draws the frequency scale, the instantaneous spectrum and the waterfall on three canvases.
//
// Deliberately plain canvas code with no framework: it runs six rows a second plus an
// animation frame, and keeps its own state. WaterfallView.vue owns one and feeds it.
//
// Rows arrive in bursts (network audio comes in lumps, Wi-Fi adds jitter), so they are held
// briefly and drawn at the pace their timestamps say, and the spectrum glides between rows.

import { slotSeconds, signalHz } from "./settings.js";

// Every receive period is the same height on screen, slightly taller than a line of text,
// whatever the screen: a taller pane shows more periods rather than taller ones. Rows arrive
// 6.25 a second (~94 per 15 s period), so several land on each screen pixel; they are
// combined, keeping the strongest value, so a weak signal is not averaged away. The live
// spectrum above is one and a half periods tall.
export const SLOT_CSS_PX = 26;
export const SPECTRUM_CSS_PX = SLOT_CSS_PX * 1.5;
const ROWS_PER_SEC = 6.25;
/** CSS px per row of the server's: a period (15 s FT8, 7.5 s FT4) is always SLOT_CSS_PX. */
export const rowCssPx = (mode) => SLOT_CSS_PX / (slotSeconds(mode) * ROWS_PER_SEC);
// The canvas has one pixel per CSS pixel vertically, tall enough for any phone (~11 minutes);
// the pane clips the rest.
const WATER_CSS_PX = 1200;
const CUSHION = 0.35;       // seconds of network jitter absorbed before drawing a row
// What the waterfall shows, Hz: an SSB passband, so 1500 Hz is always in the middle whatever
// the screen width. Rows from the server are cropped to it (the server sends 0-3500 Hz).
export const VIEW_HZ = [0, 3000];

const PALETTES = {
  classic: [[0, 0, 0, 0], [0.15, 0, 0, 45], [0.4, 0, 50, 170], [0.6, 0, 170, 220], [0.75, 240, 240, 0], [0.9, 255, 90, 0], [1, 255, 255, 255]],
  fire: [[0, 0, 0, 0], [0.35, 120, 0, 0], [0.6, 230, 80, 0], [0.85, 255, 220, 40], [1, 255, 255, 255]],
  gray: [[0, 0, 0, 0], [1, 255, 255, 255]],
};

function buildLut(name) {
  const stops = PALETTES[name] || PALETTES.gray;
  const lut = new Uint32Array(256);
  const le = new Uint8Array(new Uint32Array([1]).buffer)[0] === 1;
  for (let i = 0; i < 256; i++) {
    const x = i / 255;
    let j = 1;
    while (j < stops.length - 1 && stops[j][0] < x) j++;
    const [x0, r0, g0, b0] = stops[j - 1], [x1, r1, g1, b1] = stops[j];
    const f = (x - x0) / (x1 - x0 || 1);
    const r = r0 + f * (r1 - r0), g = g0 + f * (g1 - g0), b = b0 + f * (b1 - b0);
    lut[i] = le ? (255 << 24) | (b << 16) | (g << 8) | r : (r << 24) | (g << 16) | (b << 8) | 255;
  }
  return lut;
}

/** The part of a row inside VIEW_HZ (null if none of it is). */
function crop(row) {
  const { startHz: start, binHz: bin, bins } = row;
  const i0 = Math.max(0, Math.ceil((VIEW_HZ[0] - start) / bin - 1e-6));
  const i1 = Math.min(bins.length, Math.floor((VIEW_HZ[1] - start) / bin + 1e-6));
  if (i1 <= i0) return null;
  if (i0 === 0 && i1 === bins.length) return row;
  return { ...row, startHz: start + i0 * bin, bins: bins.subarray(i0, i1) };
}

export const utc = (t) => new Date(t * 1000).toISOString().substring(11, 19);

// The station that sent a message: the call after CQ (skipping a modifier such as DX or
// POTA), otherwise the second word. Hashed calls (<...>) have none.
function sender(msg) {
  const w = msg.split(/\s+/);
  let c = w[1];
  if (w[0] === "CQ" && w.length >= 3 && /^([A-Z]{1,4}|\d{3})$/.test(w[1]) && w[2].length > 2) c = w[2];
  if (!c || c.startsWith("<")) return null;
  return c;
}

export class WaterfallRenderer {
  /**
   * @param {{scale: HTMLCanvasElement, spectrum: HTMLCanvasElement, water: HTMLCanvasElement}} canvases
   * @param {object} settings  reactive settings (read on every row; see settings.js)
   * @param {{onGeometry?: (g:{start:number, span:number})=>void, onClock?: (t:number)=>void}} hooks
   */
  constructor(canvases, settings, hooks = {}) {
    this.c = canvases;
    this.settings = settings;
    this.hooks = hooks;
    this.wctx = canvases.water.getContext("2d", { alpha: false });
    this.sctx = canvases.scale.getContext("2d");
    this.pctx = canvases.spectrum.getContext("2d");
    this.geom = null;          // {n, start, bin}
    this.freqs = null;         // {rx, tx}
    this.queue = [];
    this.minLat = null;
    this.paused = false;
    this.lut = buildLut(settings.palette);
    this.lutName = settings.palette;
    this.prev = this.cur = null;
    this.floor = null;
    this.lastSlot = null;
    this.lastRowTime = 0;
    this.rowDt = 0.16;
    this.specLo = 0;
    this.specK = 1;
    this.spec = null;          // {from, to, view, at}: spectrum animation
    this.pendingSlotLabels = [];
    this.pendingLabels = [];
    this.placedLabels = new Map();

    this.lastFrame = performance.now();
    this.raf = requestAnimationFrame((t) => this.frame(t));
    this.resizeObserver = new ResizeObserver(() => { this.drawScale(); this.drawSpectrum(); });
    this.resizeObserver.observe(canvases.spectrum);
  }

  destroy() {
    cancelAnimationFrame(this.raf);
    this.resizeObserver.disconnect();
  }

  // ---------------------------------------------------------------- inputs

  /** A waterfall row from the connection; drawn when its time comes. */
  push(row) {
    row = crop(row);
    if (!row) return;
    this.setGeometry(row.bins.length, row.startHz, row.binHz);
    const lat = performance.now() / 1000 - row.time;
    this.minLat = this.minLat === null ? lat : Math.min(this.minLat, lat);
    this.queue.push(row);
  }

  setFreqs(f) {
    this.freqs = f;
    this.drawScale();
    this.drawSpectrum();
  }

  /** Settings changed: redraw what depends on them. */
  refresh() {
    if (this.lutName !== this.settings.palette) {
      this.lut = buildLut(this.settings.palette);
      this.lutName = this.settings.palette;
    }
    this.drawScale();
    this.drawSpectrum();
  }

  /** A decodes message, for the optional callsign labels. */
  addDecodes(msg) {
    const which = this.settings.labels;
    const live = this.lastRowTime > 0 && msg.slot >= this.lastRowTime - 30;
    if (!live || this.paused || which === "none") return;
    for (const d of msg.decodes) {
      const call = sender(d.msg), cq = /^CQ /.test(d.msg);
      if (call && (cq || which === "all")) this.pendingLabels.push({ slot: msg.slot, mode: msg.mode, freq: d.freq, call, cq });
    }
    this.flushLabels();
  }

  // ---------------------------------------------------------------- geometry

  setGeometry(n, start, bin) {
    const g = this.geom;
    if (g && g.n === n && g.start === start && g.bin === bin) return;
    this.geom = { n, start, bin };
    const w = this.c.water;
    w.width = n;
    w.height = WATER_CSS_PX;
    w.style.height = `${WATER_CSS_PX}px`;
    this.wctx.fillStyle = "#000";
    this.wctx.fillRect(0, 0, n, WATER_CSS_PX);
    this.rowImg = this.wctx.createImageData(n, 1);
    this.peak = new Float32Array(n).fill(-Infinity); // the rows waiting for the next pixel row
    this.owed = 0;                                   // how much of a pixel row they fill
    this.lineDue = false;                            // a period boundary falls in them
    this.prev = new Float32Array(n);
    this.cur = new Float32Array(n);
    this.spec = null;
    this.floor = null;
    this.lastSlot = null;
    this.pendingSlotLabels.length = 0;
    this.drawScale();
    if (this.hooks.onGeometry) this.hooks.onGeometry({ start, span: n * bin });
  }

  hzToX(f, w) {
    return ((f - this.geom.start) / (this.geom.n * this.geom.bin)) * w;
  }

  // ---------------------------------------------------------------- the animation frame

  frame(nowMs) {
    this.raf = requestAnimationFrame((t) => this.frame(t));
    const now = nowMs / 1000, dt = Math.min(1, (nowMs - this.lastFrame) / 1000);
    this.lastFrame = nowMs;
    // Each row is due at its audio time plus the lowest latency seen plus a cushion. The
    // latency estimate creeps up slowly so it adapts if the path gets slower, and snaps down
    // whenever a faster row lands.
    if (this.minLat !== null) this.minLat += 0.01 * dt;
    // After the page was hidden (no animation frames) or stalled, catch up at once.
    const behind = this.queue.length > 25;
    while (this.queue.length && (behind || this.queue[0].time + this.minLat + CUSHION <= now)) {
      const r = this.queue.shift();
      if (!this.paused) this.drawRow(r.time, r.bins);
      if (this.hooks.onClock) this.hooks.onClock(r.time);
    }
    if (this.spec && this.c.spectrum.clientWidth) {
      const s = this.spec;
      const a = Math.min(1, (nowMs - s.at) / 1000 / this.rowDt);
      for (let i = 0; i < s.view.length; i++) s.view[i] = s.from[i] + (s.to[i] - s.from[i]) * a;
      this.drawSpectrum();
    }
  }

  // ---------------------------------------------------------------- one waterfall row

  drawRow(time, bins) {
    const n = bins.length, st = this.settings;
    // Smoothing: a 3-tap blur across frequency (signals are two bins wide, so they survive
    // it) and an even blend with the previous row. Averaging dB values takes the speckle out
    // of the noise without smearing FT8's 160 ms symbols much.
    const cur = this.cur, prev = this.prev;
    if (st.smooth) {
      for (let i = 0; i < n; i++) {
        const a = bins[i > 0 ? i - 1 : i], b = bins[i], c = bins[i < n - 1 ? i + 1 : i];
        const f = 0.25 * a + 0.5 * b + 0.25 * c;
        cur[i] = this.floor === null ? f : 0.5 * f + 0.5 * prev[i];
      }
    } else {
      for (let i = 0; i < n; i++) cur[i] = bins[i];
    }
    this.prev = cur;
    this.cur = prev;
    const row = cur;

    // Noise floor: 25th percentile of this row, followed quickly so the receiver's AGC
    // pumping (noise rising in the quiet gap between slots) is flattened out, not lit up.
    const hist = new Uint32Array(256);
    for (let i = 0; i < n; i++) hist[row[i] | 0]++;
    let acc = 0, p25 = 0;
    for (; p25 < 256; p25++) { acc += hist[p25]; if (acc >= n / 4) break; }
    this.floor = this.floor === null ? p25 : this.floor * 0.5 + p25 * 0.5;

    // Values are 0.5 dB steps; map [floor + zero, floor + zero + range] dB onto the palette.
    // The spectrum uses the same range with its baseline a little lower, so the noise shows
    // as a low line rather than sitting on the floor.
    const lo = this.floor + 2 * st.zero;
    const k = 255 / (2 * st.range);
    this.specLo = lo - 6;
    this.specK = k;
    const peak = this.peak;
    for (let i = 0; i < n; i++) {
      const v = (row[i] - lo) * k;
      if (v > peak[i]) peak[i] = v;
    }
    const period = slotSeconds(st.mode);
    const slot = Math.floor(time / period);
    const boundary = this.lastSlot !== null && slot !== this.lastSlot;
    if (boundary) this.lineDue = true;
    // Enough rows for a pixel row: draw it (scrolling the rest down) and start the next.
    this.owed += rowCssPx(st.mode);
    const w = this.wctx;
    if (this.owed >= 1) {
      this.owed -= 1;
      const px = new Uint32Array(this.rowImg.data.buffer), lut = this.lut;
      for (let i = 0; i < n; i++) {
        const v = peak[i];
        px[i] = lut[v <= 0 ? 0 : v >= 255 ? 255 : v | 0];
        peak[i] = -Infinity;
      }
      w.drawImage(this.c.water, 0, 0, n, WATER_CSS_PX - 1, 0, 1, n, WATER_CSS_PX - 1);
      w.putImageData(this.rowImg, 0, 0);
      // A line at each period boundary, labelled once there is room above it.
      if (this.lineDue) {
        w.fillStyle = "rgba(255,255,255,0.55)";
        w.fillRect(0, 0, n, 1);
        this.lineDue = false;
      }
    }

    // The spectrum glides from what it shows now to this row over one row period.
    if (!this.spec || this.spec.view.length !== n) {
      this.spec = { from: new Float32Array(n), to: new Float32Array(n), view: Float32Array.from(row), at: 0 };
    }
    this.spec.from.set(this.spec.view);
    this.spec.to.set(row);
    this.spec.at = performance.now();

    if (boundary) this.pendingSlotLabels.push(slot * period);
    this.lastSlot = slot;
    if (this.lastRowTime) this.rowDt = this.rowDt * 0.9 + Math.min(1, Math.max(0.01, time - this.lastRowTime)) * 0.1;
    this.lastRowTime = time;
    this.flushLabels();
    const cssPerRow = rowCssPx(st.mode);
    while (this.pendingSlotLabels.length && ((time - this.pendingSlotLabels[0]) / this.rowDt) * cssPerRow >= 14) {
      const t = this.pendingSlotLabels.shift();
      this.canvasText(utc(t), 4, ((time - t) / this.rowDt) * cssPerRow - 13, "#fff", "left");
    }
  }

  // Text on the waterfall, sized and placed in CSS pixels whatever the canvas is stretched
  // to. It scrolls down with the rows it was drawn on.
  canvasText(text, x, y, color, align) {
    const water = this.c.water, w = this.wctx;
    if (!water.clientWidth || !water.clientHeight) return;
    w.save();
    w.scale(water.width / water.clientWidth, water.height / water.clientHeight);
    w.font = "bold 11px system-ui, sans-serif";
    w.textBaseline = "top";
    w.textAlign = align;
    w.lineWidth = 3;
    w.lineJoin = "round";
    w.strokeStyle = "rgba(0,0,0,0.85)";
    w.strokeText(text, x, y);
    w.fillStyle = color;
    w.fillText(text, x, y);
    w.restore();
  }

  // Callsign labels sit just right of their signal, halfway down its transmission, once the
  // waterfall has drawn all of it (early decodes can arrive first). A label that would overlap
  // another in the same period is left out.
  flushLabels() {
    if (!this.geom || !this.lastRowTime) return;
    const water = this.c.water, cssW = water.clientWidth, cssH = water.clientHeight;
    for (let i = this.pendingLabels.length - 1; i >= 0; i--) {
      const l = this.pendingLabels[i];
      const txLen = l.mode === "FT4" ? 5.4 : 12.8;
      if (l.slot + txLen > this.lastRowTime) continue;
      this.pendingLabels.splice(i, 1);
      const mid = ((this.lastRowTime - (l.slot + txLen / 2)) / this.rowDt) * rowCssPx(l.mode);
      if (mid > cssH || !cssW) continue;
      const x = this.hzToX(l.freq + signalHz(l.mode), cssW) + 3;
      const width = l.call.length * 7.2 + 4;
      const placed = this.placedLabels.get(l.slot) || [];
      if (placed.some(([a, b]) => x < b && x + width > a)) continue;
      placed.push([x, x + width]);
      this.placedLabels.set(l.slot, placed);
      this.canvasText(l.call, x, mid - 6, l.cq ? "#8ff0b0" : "#fff", "left");
    }
    for (const k of this.placedLabels.keys()) if (k < this.lastRowTime - 120) this.placedLabels.delete(k);
  }

  // ---------------------------------------------------------------- scale and spectrum

  fit(canvas, ctx) {
    const dpr = window.devicePixelRatio || 1;
    const w = canvas.clientWidth, h = canvas.clientHeight;
    const bw = Math.round(w * dpr), bh = Math.round(h * dpr);
    if (canvas.width !== bw || canvas.height !== bh) {
      canvas.width = bw;
      canvas.height = bh;
    }
    ctx.setTransform(dpr, 0, 0, dpr, 0, 0);
    return [w, h];
  }

  drawScale() {
    const ctx = this.sctx;
    const [w, h] = this.fit(this.c.scale, ctx);
    ctx.clearRect(0, 0, w, h);
    if (!this.geom || !w) return;
    const f0 = this.geom.start, f1 = f0 + this.geom.n * this.geom.bin;
    ctx.strokeStyle = "#7d8a99";
    ctx.fillStyle = "#d6dde6";
    ctx.font = "11px system-ui, sans-serif";
    ctx.textAlign = "center";
    ctx.textBaseline = "top";
    const labelEvery = w < 500 ? 1000 : 500;
    for (let f = Math.ceil(f0 / 100) * 100; f <= f1; f += 100) {
      const major = f % labelEvery === 0, x = this.hzToX(f, w);
      ctx.beginPath();
      ctx.moveTo(x + 0.5, h);
      ctx.lineTo(x + 0.5, h - (major ? 8 : 4));
      ctx.stroke();
      if (major && f > f0 && f < f1) ctx.fillText(String(f), x, 2);
    }
    // The RX and TX flags are drawn over this by WaterfallView.vue.
  }

  drawSpectrum() {
    const ctx = this.pctx;
    const [w, h] = this.fit(this.c.spectrum, ctx);
    ctx.clearRect(0, 0, w, h);
    if (!this.geom || !w || !this.spec) return;
    ctx.strokeStyle = "rgba(125, 138, 153, 0.18)";
    for (let f = Math.ceil(this.geom.start / 500) * 500; f < this.geom.start + this.geom.n * this.geom.bin; f += 500) {
      const x = Math.round(this.hzToX(f, w)) + 0.5;
      ctx.beginPath();
      ctx.moveTo(x, 0);
      ctx.lineTo(x, h);
      ctx.stroke();
    }
    // (The RX/TX bands are drawn over this by WaterfallView.vue.)
    // One point per CSS pixel, the strongest bin in it, so narrow signals are not lost.
    const view = this.spec.view, n = this.geom.n, top = 4, span = h - top;
    const lo = this.specLo, k = this.specK;
    const yOf = (v) => h - Math.max(0, Math.min(1, ((v - lo) * k) / 255)) * span;
    ctx.beginPath();
    ctx.moveTo(0, h);
    for (let x = 0; x < w; x++) {
      const i0 = Math.floor((x / w) * n), i1 = Math.max(i0 + 1, Math.floor(((x + 1) / w) * n));
      let m = -1e9;
      for (let i = i0; i < i1 && i < n; i++) if (view[i] > m) m = view[i];
      ctx.lineTo(x, yOf(m));
    }
    ctx.lineTo(w, h);
    ctx.closePath();
    const g = ctx.createLinearGradient(0, top, 0, h);
    g.addColorStop(0, "rgba(255, 176, 32, 0.55)");
    g.addColorStop(1, "rgba(0, 120, 220, 0.25)");
    ctx.fillStyle = g;
    ctx.fill();
    ctx.strokeStyle = "#ffd27a";
    ctx.lineWidth = 1;
    ctx.stroke();
  }
}
