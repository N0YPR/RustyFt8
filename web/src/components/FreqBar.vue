<!-- SPDX-FileCopyrightText: 2026 John Rudolf Lewis (N0YPR) -->
<!-- SPDX-License-Identifier: GPL-3.0-or-later -->
<!-- RX and TX audio frequency. The server owns them: these controls ask for a change and show
     whatever the server broadcasts, so every phone and the decoder agree. -->
<script setup>
const props = defineProps({ conn: Object });
const groups = [
  { k: "rx", label: "Rx", other: "tx", copy: "←Tx", copyTitle: "set Rx to the Tx frequency" },
  { k: "tx", label: "Tx", other: "rx", copy: "←Rx", copyTitle: "set Tx to the Rx frequency" },
];

const value = (k) => props.conn.state.freqs?.[k] ?? "";
function step(k, d) {
  const f = props.conn.state.freqs;
  if (f) props.conn.setFreq(k, f[k] + d);
}
function copy(g) {
  const f = props.conn.state.freqs;
  if (f) props.conn.setFreq(g.k, f[g.other]);
}
function commit(k, e) {
  const v = parseInt(e.target.value, 10);
  if (Number.isFinite(v)) props.conn.setFreq(k, v);
  e.target.value = value(k);
}
</script>

<template>
  <footer class="fb" :class="{ offline: !conn.state.connected || !conn.state.freqs }">
    <div v-for="g in groups" :key="g.k" class="fb-group" :class="g.k">
      <span class="fb-label">{{ g.label }}</span>
      <button type="button" class="btn btn-sm btn-dark" :aria-label="`${g.label} down 10 Hz`" @click="step(g.k, -10)">−</button>
      <input class="form-control form-control-sm" inputmode="numeric" enterkeyhint="done" :aria-label="`${g.label} frequency, Hz`"
        :value="value(g.k)" @change="commit(g.k, $event)" @keydown.enter="$event.target.blur()">
      <button type="button" class="btn btn-sm btn-dark" :aria-label="`${g.label} up 10 Hz`" @click="step(g.k, 10)">+</button>
      <button type="button" class="btn btn-sm btn-dark fb-copy" :aria-label="g.copyTitle" :title="g.copyTitle" @click="copy(g)">{{ g.copy }}</button>
    </div>
  </footer>
</template>

<style scoped>
.fb { display: flex; flex-wrap: wrap; gap: 6px 14px; padding: 8px 10px calc(8px + env(safe-area-inset-bottom));
  background: var(--rf-panel); border-top: 1px solid var(--bs-border-color); }
.fb.offline .fb-group { opacity: .45; pointer-events: none; }
.fb-group { flex: 1 1 170px; display: flex; align-items: center; gap: 4px; min-width: 0; max-width: 320px; }
.fb-label { width: 1.9em; font-size: 12px; font-weight: 700; }
.rx .fb-label { color: var(--rf-rx); }
.tx .fb-label { color: var(--rf-tx); }
.btn { flex: none; min-width: 34px; height: 34px; font-size: 16px; line-height: 1; border-color: var(--bs-border-color); }
.fb-copy { font-size: 11.5px; color: var(--bs-secondary-color); }
input { flex: 1; min-width: 0; width: 4.5em; height: 34px; text-align: center; font-size: 15px; font-variant-numeric: tabular-nums; }
/* Phone width: both groups on one row, buttons slimmed so the number keeps four digits. */
@media (max-width: 479.98px) {
  .fb { gap: 6px 8px; padding-left: 8px; padding-right: 8px; }
  .fb-group { gap: 3px; }
  .fb-label { width: 1.5em; }
  .btn { min-width: 28px; padding: 0 3px; }
  .fb-copy { min-width: 0; font-size: 10.5px; }
  input { min-width: 3.6em; font-size: 14px; padding: 0 2px; }
}
.rx input { border-color: color-mix(in srgb, var(--rf-rx) 45%, var(--bs-border-color)); }
.tx input { border-color: color-mix(in srgb, var(--rf-tx) 45%, var(--bs-border-color)); }
</style>
