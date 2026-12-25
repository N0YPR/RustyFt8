<!-- SPDX-FileCopyrightText: 2026 John Rudolf Lewis (N0YPR) -->
<!-- SPDX-License-Identifier: GPL-3.0-or-later -->
<!--
  Frequency scale, instantaneous spectrum and waterfall, IC-705 style, with an RX flag (green)
  and a TX flag (red) on top.

  * Tap anywhere to move TX there (the signal is centred on the tap).
  * Drag a flag to move it. The lower flag's tab points left and the higher one's right, so
    the two never cover each other; when RX and TX are equal, RX points left.
-->
<script setup>
import { computed, onBeforeUnmount, onMounted, reactive, ref, watch } from "vue";
import { SPECTRUM_CSS_PX, WaterfallRenderer } from "../lib/waterfall.js";
import { signalHz } from "../lib/settings.js";

const props = defineProps({ conn: Object, settings: Object });
const emit = defineEmits(["clock"]);

const root = ref(), scale = ref(), spectrum = ref(), water = ref();
const geom = ref(null);                 // {start, span} in Hz, once the first row has arrived
let renderer = null;
const off = [];

onMounted(() => {
  renderer = new WaterfallRenderer(
    { scale: scale.value, spectrum: spectrum.value, water: water.value },
    props.settings,
    { onGeometry: (g) => (geom.value = g), onClock: (t) => emit("clock", t) },
  );
  off.push(props.conn.onRow((row) => renderer.push(row)));
  off.push(props.conn.onDecodes((msg) => renderer.addDecodes(msg)));
  renderer.setFreqs(shown.value);
});
onBeforeUnmount(() => {
  off.forEach((f) => f());
  renderer?.destroy();
});

// ---------------------------------------------------------------- where the flags are
// The server owns RX/TX. While a flag is being dragged, and until the server confirms where
// it was dropped, the flag shows the local value instead of the last broadcast.
const local = reactive({ rx: null, tx: null });
const dragging = ref(null);
const shown = computed(() => {
  const f = props.conn.state.freqs;
  if (!f) return null;
  return { rx: local.rx ?? f.rx, tx: local.tx ?? f.tx };
});
watch(shown, (f) => renderer?.setFreqs(f));
watch(() => props.conn.state.freqs, (f) => {
  for (const k of ["rx", "tx"]) if (f && dragging.value !== k && local[k] === f[k]) local[k] = null;
});
watch(() => [props.settings.palette, props.settings.mode, props.settings.range, props.settings.zero], () => renderer?.refresh());

const flags = computed(() => {
  const f = shown.value, g = geom.value;
  if (!f || !g) return [];
  const rxLeft = f.rx <= f.tx;
  const pct = (hz) => ((hz - g.start) / g.span) * 100;
  const w = (signalHz(props.settings.mode) / g.span) * 100;
  return [
    { k: "rx", label: "RX", hz: f.rx, left: rxLeft, x: pct(f.rx), w },
    { k: "tx", label: "TX", hz: f.tx, left: !rxLeft, x: pct(f.tx), w },
  ];
});

function hzAt(clientX) {
  const r = root.value.getBoundingClientRect();
  return geom.value.start + ((clientX - r.left) / r.width) * geom.value.span;
}
function clamp(hz) {
  const g = geom.value, bw = signalHz(props.settings.mode);
  return Math.round(Math.max(g.start, Math.min(g.start + g.span - bw, hz)));
}

// ---------------------------------------------------------------- tap: move TX
function tap(e) {
  if (!geom.value || e.target.closest(".flag-tab")) return;
  props.conn.setFreq("tx", clamp(hzAt(e.clientX) - signalHz(props.settings.mode) / 2));
}

// ---------------------------------------------------------------- drag a flag
let grab = 0, lastSent = 0;
const confirm = { rx: null, tx: null };
function startDrag(k, e) {
  if (!geom.value || !shown.value) return;
  e.preventDefault();
  e.currentTarget.setPointerCapture(e.pointerId);
  clearTimeout(confirm[k]);
  dragging.value = k;
  local[k] = shown.value[k];
  grab = hzAt(e.clientX) - local[k];   // keep the flag where it was grabbed, not under the finger's centre
}
function moveDrag(k, e) {
  if (dragging.value !== k) return;
  local[k] = clamp(hzAt(e.clientX) - grab);
  // Send while moving (at most ~8 a second) so the decoder and other phones follow along.
  const now = performance.now();
  if (now - lastSent > 120) {
    lastSent = now;
    props.conn.setFreq(k, local[k]);
  }
}
function endDrag(k) {
  if (dragging.value !== k) return;
  dragging.value = null;
  props.conn.setFreq(k, local[k]);
  // Show where it was dropped until the server confirms it, or give up waiting.
  confirm[k] = setTimeout(() => (local[k] = null), 1500);
}
</script>

<template>
  <div ref="root" class="wf" @click="tap">
    <canvas ref="scale" class="wf-scale"></canvas>
    <canvas ref="spectrum" class="wf-spectrum" :style="{ height: `${SPECTRUM_CSS_PX}px` }"></canvas>
    <canvas ref="water" class="wf-water"></canvas>
    <div class="flags">
      <div v-for="f in flags" :key="f.k" class="flag" :class="[f.k, { left: f.left, dragging: dragging === f.k }]"
        :style="{ left: f.x + '%', width: f.w + '%' }">
        <div class="flag-band"></div>
        <button type="button" class="flag-tab" :aria-label="`${f.label} ${f.hz} Hz; drag to move`"
          @pointerdown="startDrag(f.k, $event)" @pointermove="moveDrag(f.k, $event)"
          @pointerup="endDrag(f.k)" @pointercancel="endDrag(f.k)">
          {{ dragging === f.k ? f.hz : f.label }}
        </button>
      </div>
    </div>
    <div v-if="flags.length" class="wf-hint">Tap to move TX · drag a flag</div>
  </div>
</template>

<style scoped>
.wf { position: relative; flex: 1; min-height: 0; display: flex; flex-direction: column; background: #000;
  touch-action: none; user-select: none; -webkit-user-select: none; -webkit-touch-callout: none; overflow: hidden; }
canvas { display: block; width: 100%; }
.wf-scale { height: 26px; flex: none; background: var(--rf-panel); }
/* One and a half receive periods tall (SPECTRUM_CSS_PX), set inline. */
.wf-spectrum { flex: none; background: #05080b;
  border-bottom: 1px solid var(--bs-border-color); }
/* A fixed height per row (set by the renderer); the pane shows as much of it as fits. */
.wf-water { flex: none; height: 1200px; }

/* Flags: the band the signal occupies (tone 0 to the top tone), edged and lightly filled all
   the way down the spectrum and waterfall, with a tab hanging from the scale to drag it by. */
.flags { position: absolute; inset: 0; pointer-events: none; }
.flag { position: absolute; top: 0; bottom: 0; }
.flag.rx { --c: var(--rf-rx); --ink: #04150a; z-index: 2; }
.flag.tx { --c: var(--rf-tx); --ink: #1d0405; z-index: 1; }
.flag.dragging { z-index: 3; }
.flag-band { position: absolute; top: 16px; bottom: 0; left: -1px; right: -1px;
  border-left: 1.5px solid color-mix(in srgb, var(--c) 75%, transparent);
  border-right: 1.5px solid color-mix(in srgb, var(--c) 75%, transparent);
  background: color-mix(in srgb, var(--c) 13%, transparent); }
.flag-tab { position: absolute; top: 14px; left: 0; height: 22px; min-width: 30px; padding: 0 7px; border: 0;
  border-radius: 0 7px 7px 0; background: var(--c); color: var(--ink); font: 700 11px/22px var(--bs-body-font-family);
  font-variant-numeric: tabular-nums; white-space: nowrap; pointer-events: auto; touch-action: none; cursor: grab;
  box-shadow: 0 1px 4px rgba(0, 0, 0, .6); }
.flag.left .flag-tab { left: auto; right: 100%; border-radius: 7px 0 0 7px; }
.flag.dragging .flag-tab { cursor: grabbing; transform: scale(1.15); transform-origin: left center; }
.flag.left.dragging .flag-tab { transform-origin: right center; }
/* A bigger invisible target than the tab itself, for fingers. */
.flag-tab::before { content: ""; position: absolute; inset: -10px -8px; }
.wf-hint { position: absolute; right: 8px; bottom: 8px; padding: 2px 9px; border-radius: 999px; font-size: 11px;
  color: var(--bs-secondary-color); background: rgba(11, 15, 20, 0.75); pointer-events: none; }
</style>
