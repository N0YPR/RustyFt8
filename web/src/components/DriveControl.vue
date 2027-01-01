<!-- SPDX-FileCopyrightText: 2026 John Rudolf Lewis (N0YPR) -->
<!-- SPDX-License-Identifier: GPL-3.0-or-later -->
<!-- Transmit drive and the radio's meters. The drive slider is there whenever we can transmit:
     hold the Tone and slide until the radio's ALC shows, then back off. A radio that reports
     its meters (an Icom on the network) also gets them shown, and Auto drive, which does that
     for you; with any other radio neither appears. -->
<script setup>
import { computed, ref } from "vue";

const props = defineProps({ conn: Object });
const st = computed(() => props.conn.state.station);
const send = (type, fields) => props.conn.send(type, fields);

const MIN_DB = -40;
const toDb = (level) => Math.max(MIN_DB, Math.round(20 * Math.log10(Math.max(level, 1e-4)) * 2) / 2);
const toLevel = (db) => Math.min(1, 10 ** (db / 20));
const show = computed(() => !!st.value && (st.value.can_transmit || st.value.tone));

// While dragging, show the slider's value and send it at most every 100 ms, so a tone going
// out follows the finger; otherwise show the server's.
const dragging = ref(null);
let lastSent = 0;
let pending = null;
const db = computed(() => dragging.value ?? toDb(st.value?.tx_level ?? 0.5));
function slide(e) {
  dragging.value = Number(e.target.value);
  const now = performance.now();
  clearTimeout(pending);
  if (now - lastSent >= 100) push();
  else pending = setTimeout(push, 100 - (now - lastSent));
}
function push() {
  lastSent = performance.now();
  if (dragging.value != null) send("set_tx_level", { level: toLevel(dragging.value) });
}
function release(e) {
  clearTimeout(pending);
  dragging.value = Number(e.target.value);
  push();
  dragging.value = null;
}
const dbText = computed(() => `${db.value <= 0 ? "−" : ""}${Math.abs(db.value).toFixed(1)} dB`);

const auto = computed(() => st.value?.auto_drive ?? { running: false, result: null });
function autoDrive() {
  send(auto.value.running ? "halt" : "auto_drive");
}

// Meters, in the order the server lists them, with the last reading of each.
const NAMES = { s: "S", power: "Po", swr: "SWR", alc: "ALC", comp: "COMP", voltage: "Vd", current: "Id" };
const TITLES = { s: "Signal strength", power: "Output power", swr: "SWR", alc: "ALC", comp: "Speech compression", voltage: "Supply voltage", current: "Drain current" };
function valueText(kind, v) {
  if (v == null) return "";
  switch (kind) {
    case "s": return v <= 0 ? `S${Math.max(0, Math.round(9 + v / 6))}` : `S9+${Math.round(v)}`;
    case "power": case "alc": return `${Math.round(v)}%`;
    case "swr": return v.toFixed(1);
    case "comp": return `${Math.round(v)} dB`;
    default: return "";
  }
}
const meters = computed(() => (st.value?.meters ?? []).map((kind) => {
  const r = props.conn.state.meters[kind];
  const level = r?.level ?? 0;
  // ALC shown in warning colours once it acts: for FT8 it should stay at rest.
  const warn = (kind === "alc" && (r?.value ?? 0) > 5) || (kind === "swr" && (r?.value ?? 1) >= 2);
  return { kind, name: NAMES[kind] ?? kind, title: TITLES[kind] ?? kind, level, text: valueText(kind, r?.value), warn };
}));
</script>

<template>
  <div v-if="show || meters.length" class="drive">
    <div v-if="show" class="line">
      <label class="lbl" for="drive-level">Drive</label>
      <input id="drive-level" type="range" class="form-range" :min="MIN_DB" max="0" step="0.5" :value="db"
        aria-label="drive level, dB" :aria-valuetext="dbText" @input="slide" @change="release">
      <span class="val" data-testid="drive-db">{{ dbText }}</span>
      <button v-if="st.can_auto_drive" type="button" class="btn btn-sm" :class="auto.running ? 'btn-danger' : 'btn-outline-info'"
        :disabled="!auto.running && (!st.can_transmit || st.transmitting)" :aria-busy="auto.running"
        :aria-label="auto.running ? 'Stop setting drive' : 'Set drive automatically'"
        title="Find the drive level from the radio's meters (a tone, raised until the ALC acts, then backed off)"
        @click="autoDrive">{{ auto.running ? "Setting drive…" : "Auto drive" }}</button>
    </div>
    <div v-if="show && auto.result && !auto.running" class="result" role="status">{{ auto.result }}</div>
    <div v-if="meters.length" class="meters" role="group" aria-label="radio meters">
      <div v-for="m in meters" :key="m.kind" class="meter" :class="{ warn: m.warn }" :title="m.title">
        <span class="name">{{ m.name }}</span>
        <span class="bar" role="meter" :aria-label="m.title" aria-valuemin="0" aria-valuemax="1" :aria-valuenow="m.level.toFixed(3)"
          :aria-valuetext="m.text || undefined"><i :style="{ width: `${Math.round(m.level * 100)}%` }"></i></span>
        <span class="num">{{ m.text }}</span>
      </div>
    </div>
  </div>
</template>

<style scoped>
.drive { display: flex; flex-direction: column; gap: 3px; }
.line { display: flex; align-items: center; gap: 8px; }
.lbl { font-size: 12px; color: var(--bs-secondary-color); margin: 0; }
.form-range { flex: 1 1 auto; min-width: 80px; height: 1.1rem; }
.val { font: 12px var(--bs-font-monospace); min-width: 5.5em; text-align: right; }
.line .btn { --bs-btn-padding-y: 1px; --bs-btn-padding-x: 8px; --bs-btn-font-size: 12px; white-space: nowrap; }
.result { font-size: 11.5px; color: var(--bs-secondary-color); }
.meters { display: grid; grid-template-columns: repeat(auto-fill, minmax(118px, 1fr)); gap: 2px 10px; }
.meter { display: flex; align-items: center; gap: 5px; font-size: 11px; min-width: 0; }
.name { width: 3.2em; color: var(--bs-secondary-color); }
.bar { flex: 1 1 auto; height: 6px; border-radius: 3px; background: var(--bs-border-color); overflow: hidden; }
.bar i { display: block; height: 100%; background: var(--rf-accent); transition: width .15s linear; }
.meter.warn .bar i { background: var(--rf-tx); }
.num { width: 3.6em; text-align: right; font-family: var(--bs-font-monospace); }
</style>
