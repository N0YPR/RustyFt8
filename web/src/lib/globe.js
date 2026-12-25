// SPDX-FileCopyrightText: 2026 John Rudolf Lewis (N0YPR)
// SPDX-License-Identifier: GPL-3.0-or-later
//
// A globe of who we hear and who hears us: great-circle arcs from our grid to each station.
// Ported from the pskreporter-visualization-play page. Plain canvas code, no framework:
// GlobeView.vue owns one and feeds it.
//
//   blue = we decoded them    pink = they reported decoding us (PSKReporter)    teal = both
//
// Orthographic projection; drag to rotate, pinch or wheel to zoom, tap a station for details.
// New stations are drawn at full strength with a glow, then fade, and vanish at the window's end;
// ages are worked out on every draw, so call tick() every few seconds to keep the fade moving.
// Map outlines load lazily from geo/*.json as the zoom level needs them.

const D = Math.PI / 180;

// How a station fades with age (minutes, measured from the start of the slot it was heard in;
// decodes arrive about 13 s into a slot): it glows until the next slot's decodes arrive, stays
// at full strength for two cycles after it appeared, then fades, faster at first, to faint near
// the end of the window, and is gone at the window's end.
const HOLD_MIN = 1.0;
const NEW_MIN = 0.5; // glow
export function intensity(ageMin, windowMin) {
  if (ageMin <= HOLD_MIN) return 1;
  const t = (ageMin - HOLD_MIN) / Math.max(0.1, windowMin - HOLD_MIN);
  return t >= 1 ? 0 : 0.1 + 0.9 * (1 - t) * (1 - t);
}
const nowSec = () => Date.now() / 1000;

export const KINDS = { // drawn in this order, so two-way contacts and QSOs end up on top
  tx: { label: "Heard me", rgb: "236,72,153" },
  rx: { label: "Heard", rgb: "80,140,255" },
  both: { label: "Both", rgb: "45,212,191" },
  qso: { label: "QSO", rgb: "250,204,21" },
};
const KIND_RANK = { tx: 0, rx: 1, both: 2, qso: 3 };

// zoom 1 = whole globe on screen; the detailed outlines only load when zoomed in.
const LAYER_DEFS = [
  { url: "geo/coastline.json", min: 0, max: 2, width: 1, color: "rgba(110,210,255,.8)", glow: true },
  { url: "geo/coastline-50m.json", min: 2, max: Infinity, width: 1, color: "rgba(110,210,255,.8)", glow: true, fallback: 0 },
  { url: "geo/countries-50m.json", min: 1.6, max: Infinity, width: 0.9, color: "rgba(150,200,230,.5)" },
  { url: "geo/states-50m.json", min: 2.5, max: Infinity, width: 0.6, color: "rgba(150,200,230,.3)" },
];

// Maidenhead locator (2-10 characters) -> [lat, lon] of the square's centre.
export function gridToLatLon(g) {
  g = String(g || "").trim().toUpperCase();
  if (!/^[A-R]{2}(\d\d([A-X]{2}(\d\d([A-X]{2})?)?)?)?$/.test(g)) return null;
  let w = 20, h = 10;
  let lon = -180 + (g.charCodeAt(0) - 65) * w;
  let lat = -90 + (g.charCodeAt(1) - 65) * h;
  for (let i = 2, s = 0; i < g.length; i += 2, s++) {
    const digits = s % 2 === 0, base = digits ? 48 : 65;
    w /= digits ? 10 : 24; h /= digits ? 10 : 24;
    lon += (g.charCodeAt(i) - base) * w;
    lat += (g.charCodeAt(i + 1) - base) * h;
  }
  return [lat + h / 2, lon + w / 2];
}

const toVec = (lat, lon) => [Math.cos(lat * D) * Math.cos(lon * D), Math.cos(lat * D) * Math.sin(lon * D), Math.sin(lat * D)];
function greatCircle(a, b, n = 48) {
  const va = toVec(a[0], a[1]), vb = toVec(b[0], b[1]);
  const om = Math.acos(Math.min(1, Math.max(-1, va[0] * vb[0] + va[1] * vb[1] + va[2] * vb[2])));
  if (om < 1e-6) return [a, b];
  const pts = [];
  for (let i = 0; i <= n; i++) {
    const t = i / n, s1 = Math.sin((1 - t) * om) / Math.sin(om), s2 = Math.sin(t * om) / Math.sin(om);
    const x = s1 * va[0] + s2 * vb[0], y = s1 * va[1] + s2 * vb[1], z = s1 * va[2] + s2 * vb[2];
    pts.push([Math.atan2(z, Math.hypot(x, y)) / D, Math.atan2(y, x) / D]);
  }
  return pts;
}
const distKm = (a, b) => {
  const va = toVec(a[0], a[1]), vb = toVec(b[0], b[1]);
  return 6371 * Math.acos(Math.min(1, va[0] * vb[0] + va[1] * vb[1] + va[2] * vb[2]));
};
// A [lon,lat] polyline prepared for culling: its centre direction and angular radius.
function prepLine(pts) {
  let x = 0, y = 0, z = 0;
  for (const [lon, lat] of pts) { const v = toVec(lat, lon); x += v[0]; y += v[1]; z += v[2]; }
  const n = Math.hypot(x, y, z) || 1, c = [x / n, y / n, z / n];
  let r = 0;
  for (const [lon, lat] of pts) { const v = toVec(lat, lon); r = Math.max(r, Math.acos(Math.min(1, v[0] * c[0] + v[1] * c[1] + v[2] * c[2]))); }
  return { pts, c, r };
}

const graticule = [];
for (let lon = -180; lon < 180; lon += 30) { const l = []; for (let lat = -90; lat <= 90; lat += 3) l.push([lat, lon]); graticule.push(l); }
for (let lat = -60; lat <= 60; lat += 30) { const l = []; for (let lon = -180; lon <= 180; lon += 3) l.push([lat, lon]); graticule.push(l); }

export class GlobeRenderer {
  /** @param {{onSelect?: (station|null)=>void}} hooks */
  constructor(canvas, hooks = {}) {
    this.canvas = canvas;
    this.ctx = canvas.getContext("2d");
    this.hooks = hooks;
    this.layers = LAYER_DEFS.map((d) => ({ ...d }));
    this.view = { lat: 30, lon: -100, zoom: 1 };
    this.home = null;
    this.stations = [];
    this.selected = null;
    this.show = { rx: true, tx: true, both: true, qso: true };
    this.windowMin = 10;
    this.W = this.H = this.cx = this.cy = this.baseR = 0;
    this.dirty = false;
    this.centred = false;
    this.ptrs = new Map();
    this.bind();
    this.ro = new ResizeObserver(() => this.resize());
    this.ro.observe(canvas);
  }

  destroy() {
    this.ro.disconnect();
    this.unbind();
  }

  /**
   * home: {call, grid} or null. heard / heardBy: spots {call, grid, snr, freq, mode, time}
   * (heard = we decoded them, heardBy = they decoded us). qsos: stations worked this session
   * {call, grid, time, rpt_sent, rpt_rcvd, freq}, shown whatever their age. now: Unix seconds
   * the ages are measured from. windowMin: heard stations older than this are left out.
   */
  setData({ home, heard, heardBy, qsos = [], now, windowMin }) {
    this.windowMin = windowMin || 10;
    const hp = home && gridToLatLon(home.grid);
    if (!hp) { this.home = null; this.stations = []; this.requestDraw(); return; }
    this.home = { call: home.call || "", grid: home.grid, lat: hp[0], lon: hp[1] };
    if (!this.centred) { this.view.lat = hp[0]; this.view.lon = hp[1]; this.centred = true; }
    const byCall = new Map();
    for (const [dir, list] of [["rx", heard], ["tx", heardBy], ["qso", qsos]]) {
      for (const sp of list || []) {
        if (!sp.call || (dir !== "qso" && now - sp.time > this.windowMin * 60)) continue;
        const p = gridToLatLon(sp.grid); if (!p) continue;
        const call = String(sp.call).toUpperCase();
        let st = byCall.get(call);
        if (!st) byCall.set(call, st = { call, grid: sp.grid, lat: p[0], lon: p[1], rx: null, tx: null, qso: null, time: 0 });
        if (String(sp.grid).length > String(st.grid).length) Object.assign(st, { grid: sp.grid, lat: p[0], lon: p[1] });
        if (!st[dir] || sp.time > st[dir].time) st[dir] = { ...sp, age: (now - sp.time) / 60 };
        st.time = Math.max(st.time, sp.time);
        st.age = (now - st.time) / 60;
      }
    }
    const h = [this.home.lat, this.home.lon];
    this.stations = [...byCall.values()].map((st) => ({
      ...st, kind: st.qso ? "qso" : st.rx && st.tx ? "both" : st.rx ? "rx" : "tx",
      arc: greatCircle(h, [st.lat, st.lon]), km: distKm(h, [st.lat, st.lon]),
    }));
    if (this.selected) this.select(this.stations.find((s) => s.call === this.selected.call && this.show[s.kind]) || null);
    this.requestDraw();
  }

  counts() {
    const n = { rx: 0, tx: 0, both: 0, qso: 0 };
    for (const st of this.stations) n[st.kind]++;
    return n;
  }

  /** Redraw so ages (and the fade) move on; stations past the window vanish. */
  tick() {
    this.requestDraw();
  }

  /** Which kinds to draw: {rx, tx, both, qso} booleans. */
  setShow(show) {
    this.show = { ...this.show, ...show };
    if (this.selected && !this.show[this.selected.kind]) this.select(null);
    this.requestDraw();
  }

  recentre() {
    if (this.home) { this.view.lat = this.home.lat; this.view.lon = this.home.lon; }
    this.view.zoom = 1;
    this.requestDraw();
  }

  // ---------------------------------------------------------------- drawing

  resize() {
    const dpr = Math.min(window.devicePixelRatio || 1, 3);
    this.W = this.canvas.clientWidth; this.H = this.canvas.clientHeight;
    if (!this.W || !this.H) return; // hidden
    this.canvas.width = this.W * dpr; this.canvas.height = this.H * dpr;
    this.ctx.setTransform(dpr, 0, 0, dpr, 0, 0);
    this.cx = this.W / 2; this.cy = this.H / 2; this.baseR = Math.min(this.W, this.H) * 0.44;
    this.requestDraw();
  }

  requestDraw() {
    if (!this.dirty) { this.dirty = true; requestAnimationFrame(() => this.draw()); }
  }

  project(lat, lon) {
    const v = this.view, R = this.baseR * v.zoom, p = lat * D, l = (lon - v.lon) * D, p0 = v.lat * D;
    const cp = Math.cos(p), sp = Math.sin(p), cl = Math.cos(l);
    return [this.cx + R * cp * Math.sin(l), this.cy - R * (Math.cos(p0) * sp - Math.sin(p0) * cp * cl),
      Math.sin(p0) * sp + Math.cos(p0) * cp * cl];
  }

  strokeLine(pts, lonFirst) {
    let pen = false;
    for (const q of pts) {
      const [x, y, z] = lonFirst ? this.project(q[1], q[0]) : this.project(q[0], q[1]);
      if (z < 0) { pen = false; continue; }
      if (pen) this.ctx.lineTo(x, y); else { this.ctx.moveTo(x, y); pen = true; }
    }
  }

  loadLayer(L) {
    if (L.loading) return;
    L.loading = true;
    fetch(L.url).then((r) => { if (!r.ok) throw new Error(r.status); return r.json(); })
      .then((c) => { L.lines = c.map(prepLine); this.requestDraw(); })
      .catch(() => { L.loading = false; });
  }

  drawLayer(L, force) {
    const v = this.view;
    if (!force && (v.zoom < L.min || v.zoom >= L.max)) return;
    if (!L.lines) { // not loaded yet: start loading, draw the coarser layer meanwhile
      this.loadLayer(L);
      if (L.fallback != null && this.layers[L.fallback].lines) this.drawLayer(this.layers[L.fallback], true);
      return;
    }
    const ctx = this.ctx, R = this.baseR * v.zoom, vc = toVec(v.lat, v.lon);
    const seen = Math.min(Math.PI / 2, Math.asin(Math.min(1, Math.hypot(this.W, this.H) / 2 / R)));
    ctx.beginPath();
    for (const l of L.lines) {
      const d = Math.acos(Math.min(1, l.c[0] * vc[0] + l.c[1] * vc[1] + l.c[2] * vc[2]));
      if (d - l.r < seen + 0.02) this.strokeLine(l.pts, true);
    }
    if (L.glow) { ctx.lineWidth = 3 * L.width; ctx.strokeStyle = "rgba(60,180,255,.15)"; ctx.stroke(); }
    ctx.lineWidth = L.width; ctx.strokeStyle = L.color; ctx.stroke();
  }

  draw() {
    this.dirty = false;
    if (!this.W || !this.H) return;
    const ctx = this.ctx, R = this.baseR * this.view.zoom, { cx, cy } = this;
    ctx.clearRect(0, 0, this.W, this.H);

    const g = ctx.createRadialGradient(cx - R * 0.3, cy - R * 0.3, R * 0.1, cx, cy, R);
    g.addColorStop(0, "#0d2b3e"); g.addColorStop(1, "#04101a");
    ctx.beginPath(); ctx.arc(cx, cy, R, 0, 2 * Math.PI); ctx.fillStyle = g; ctx.fill();
    ctx.lineWidth = 6; ctx.strokeStyle = "rgba(60,160,255,.18)"; ctx.stroke();
    ctx.lineWidth = 1.2; ctx.strokeStyle = "rgba(90,190,255,.55)"; ctx.stroke();

    ctx.beginPath(); for (const l of graticule) this.strokeLine(l, false);
    ctx.lineWidth = 0.6; ctx.strokeStyle = "rgba(90,170,220,.15)"; ctx.stroke();

    for (let i = this.layers.length - 1; i >= 0; i--) this.drawLayer(this.layers[i]);
    if (!this.home) return;

    const now = nowSec();
    for (const st of this.stations) { // a QSO stays at full strength all session
      st.screen = null; st.age = (now - st.time) / 60; st.alpha = st.qso ? 1 : intensity(st.age, this.windowMin);
    }
    const visible = this.stations.filter((s) => this.show[s.kind] && (s.alpha > 0 || s === this.selected));
    const sorted = visible.sort((a, b) => KIND_RANK[a.kind] - KIND_RANK[b.kind] || a.time - b.time);
    for (const st of sorted) { // arcs, oldest first so fresh ones sit on top
      ctx.beginPath(); this.strokeLine(st.arc, false);
      ctx.lineWidth = st === this.selected ? 2.4 : st.qso ? 2 : st.age <= NEW_MIN ? 1.8 : 1.3;
      ctx.strokeStyle = st === this.selected ? "rgba(230,247,255,.95)" : `rgba(${KINDS[st.kind].rgb},${0.9 * st.alpha})`;
      ctx.stroke();
    }
    const labels = this.view.zoom >= 2 || sorted.length <= 12;
    ctx.font = "11px -apple-system, system-ui, sans-serif";
    for (const st of sorted) { // dots sized by the best SNR in either direction (-24 .. +10 dB)
      const [x, y, z] = this.project(st.lat, st.lon); st.screen = z >= 0 ? [x, y] : null;
      if (z < 0) continue;
      ctx.globalAlpha = st === this.selected ? 1 : Math.max(0.15, st.alpha);
      const snr = Math.max(st.rx ? st.rx.snr : -99, st.tx ? st.tx.snr : -99);
      const r = 2.5 + 3 * Math.max(0, Math.min(1, (snr + 24) / 34));
      if (st.age <= NEW_MIN) { // heard this cycle: a soft glow around the dot
        const glow = ctx.createRadialGradient(x, y, r, x, y, r * 3.2);
        glow.addColorStop(0, `rgba(${KINDS[st.kind].rgb},.55)`); glow.addColorStop(1, `rgba(${KINDS[st.kind].rgb},0)`);
        ctx.beginPath(); ctx.arc(x, y, r * 3.2, 0, 2 * Math.PI); ctx.fillStyle = glow; ctx.fill();
      }
      ctx.beginPath(); ctx.arc(x, y, st === this.selected ? r + 1.5 : r, 0, 2 * Math.PI);
      ctx.fillStyle = `rgb(${KINDS[st.kind].rgb})`; ctx.fill();
      if (st.qso) { // worked: a ring around the dot
        ctx.beginPath(); ctx.arc(x, y, r + 3, 0, 2 * Math.PI);
        ctx.lineWidth = 1.5; ctx.strokeStyle = "#fff6c2"; ctx.stroke();
      }
      if (labels || st === this.selected) { ctx.fillStyle = "#cfeeff"; ctx.fillText(st.call, x + 6, y - 5); }
      ctx.globalAlpha = 1;
    }
    const [hx, hy, hz] = this.project(this.home.lat, this.home.lon);
    if (hz >= 0) {
      ctx.beginPath(); ctx.arc(hx, hy, 6, 0, 2 * Math.PI);
      ctx.lineWidth = 2.5; ctx.strokeStyle = "#4ade80"; ctx.stroke();
      ctx.fillStyle = "#e6f7ff"; ctx.font = "600 12px -apple-system, system-ui, sans-serif";
      ctx.fillText(this.home.call, hx + 9, hy + 4);
    }
  }

  // ---------------------------------------------------------------- input

  select(st) {
    this.selected = st;
    if (this.hooks.onSelect) this.hooks.onSelect(st);
    this.requestDraw();
  }

  bind() {
    const c = this.canvas, v = this.view;
    let pinch0 = 0, zoom0 = 1, tap = null;
    this.h = {
      down: (e) => {
        c.setPointerCapture(e.pointerId);
        this.ptrs.set(e.pointerId, [e.clientX, e.clientY]);
        tap = this.ptrs.size === 1 ? { x: e.clientX, y: e.clientY, t: performance.now() } : null;
        if (this.ptrs.size === 2) { const [a, b] = [...this.ptrs.values()]; pinch0 = Math.hypot(a[0] - b[0], a[1] - b[1]); zoom0 = v.zoom; }
      },
      move: (e) => {
        const prev = this.ptrs.get(e.pointerId); if (!prev) return;
        const cur = [e.clientX, e.clientY]; this.ptrs.set(e.pointerId, cur);
        if (this.ptrs.size === 1) {
          const R = this.baseR * v.zoom;
          v.lon -= (cur[0] - prev[0]) / R / D;
          v.lat = Math.max(-85, Math.min(85, v.lat + (cur[1] - prev[1]) / R / D));
          v.lon = ((v.lon + 540) % 360) - 180;
        } else if (this.ptrs.size === 2) {
          const [a, b] = [...this.ptrs.values()];
          v.zoom = Math.max(0.6, Math.min(12, zoom0 * Math.hypot(a[0] - b[0], a[1] - b[1]) / pinch0));
        }
        this.requestDraw();
      },
      up: (e) => {
        this.ptrs.delete(e.pointerId);
        if (tap && Math.hypot(e.clientX - tap.x, e.clientY - tap.y) < 8 && performance.now() - tap.t < 400) {
          const r = c.getBoundingClientRect(), x = e.clientX - r.left, y = e.clientY - r.top;
          let best = null, bd = 22;
          for (const st of this.stations) if (st.screen && this.show[st.kind]) {
            const d = Math.hypot(st.screen[0] - x, st.screen[1] - y); if (d < bd) { bd = d; best = st; }
          }
          this.select(best);
        }
        tap = null;
      },
      cancel: (e) => { this.ptrs.delete(e.pointerId); tap = null; },
      wheel: (e) => { e.preventDefault(); v.zoom = Math.max(0.6, Math.min(12, v.zoom * Math.exp(-e.deltaY / 400))); this.requestDraw(); },
    };
    c.addEventListener("pointerdown", this.h.down);
    c.addEventListener("pointermove", this.h.move);
    c.addEventListener("pointerup", this.h.up);
    c.addEventListener("pointercancel", this.h.cancel);
    c.addEventListener("wheel", this.h.wheel, { passive: false });
  }

  unbind() {
    const c = this.canvas;
    c.removeEventListener("pointerdown", this.h.down);
    c.removeEventListener("pointermove", this.h.move);
    c.removeEventListener("pointerup", this.h.up);
    c.removeEventListener("pointercancel", this.h.cancel);
    c.removeEventListener("wheel", this.h.wheel);
  }
}
