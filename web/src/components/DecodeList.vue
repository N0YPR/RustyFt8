<!-- SPDX-FileCopyrightText: 2026 John Rudolf Lewis (N0YPR) -->
<!-- SPDX-License-Identifier: GPL-3.0-or-later -->
<!-- One WSJT-X decode pane: slot separators and decodes, newest at the bottom. It follows new
     decodes unless the user has scrolled up to read older ones. Tapping a row moves RX to it;
     double-tapping it, or its reply button, answers it. Messages to you are highlighted, as in
     WSJT-X, and what we transmitted shows in yellow. -->
<script setup>
import { nextTick, ref, watch } from "vue";
import { utc } from "../lib/waterfall.js";

const props = defineProps({ title: String, entries: Array, empty: String, myCall: String });
const emit = defineEmits(["pick", "reply"]);
// A message addressed to us: our call is its first word.
const toMe = (e) => !!props.myCall && e.msg.split(" ")[0].replace(/[<>]/g, "") === props.myCall;
const where = (i) => [i.km != null ? `${i.km} km` : "", i.country?.prefix ?? ""].filter(Boolean).join(" ");
const list = ref();

// Tap: move RX to the decode. Double-tap (or double-click): answer it, as double-clicking does
// in WSJT-X. Detected from two clicks on the same row rather than `dblclick`, which phones do
// not reliably send for a double tap.
const DOUBLE_MS = 400;
let lastTap = { id: null, at: 0 };
function tap(e) {
  const now = performance.now();
  if (lastTap.id === e.id && now - lastTap.at < DOUBLE_MS) {
    lastTap = { id: null, at: 0 };
    emit("reply", e);
  } else {
    lastTap = { id: e.id, at: now };
    emit("pick", e);
  }
}

watch(() => props.entries.length, async () => {
  const el = list.value;
  if (!el) return;
  const atBottom = el.scrollHeight - el.scrollTop - el.clientHeight < 40;
  await nextTick();
  if (atBottom) el.scrollTop = el.scrollHeight;
});
</script>

<template>
  <div class="dl">
    <div class="dl-head"><span>{{ title }}</span><slot name="head" /></div>
    <div ref="list" class="dl-list" role="log" :aria-label="title">
      <p v-if="!entries.length" class="dl-empty">{{ empty }}</p>
      <template v-for="e in entries" :key="e.id">
        <div v-if="e.sep" class="dl-sep">{{ utc(e.slot) }} · {{ e.mode }}</div>
        <div v-else-if="e.tx" class="dl-row tx" :class="{ fresh: e.fresh }" :title="`Transmitted at ${e.freq} Hz`">
          <span class="n">Tx</span>
          <span class="n dt"></span>
          <span class="n">{{ Math.round(e.freq) }}</span>
          <span class="msg">{{ e.msg }}</span>
        </div>
        <div v-else class="dl-row" :class="{ cq: e.cq, me: toMe(e), fresh: e.fresh, ap: e.ap && e.ap !== 9, rescue: e.ap === 9 }"
          @click="tap(e)">
          <span class="n">{{ e.snr }}</span>
          <span class="n dt">{{ e.dt.toFixed(1) }}</span>
          <span class="n">{{ Math.round(e.freq) }}</span>
          <span class="msg">{{ e.msg }}</span>
          <span class="info" :title="e.info?.country?.name">{{ e.info ? where(e.info) : "" }}</span>
          <button type="button" class="reply" :aria-label="`Reply to ${e.msg}`" title="Reply" @click.stop="emit('reply', e)">↩</button>
        </div>
      </template>
    </div>
  </div>
</template>

<style scoped>
.dl { min-width: 0; min-height: 0; display: flex; flex-direction: column; }
.dl-head { display: flex; justify-content: space-between; gap: 6px; padding: 4px 8px; font-size: 11px; font-weight: 600;
  color: var(--bs-secondary-color); background: var(--rf-panel); border-bottom: 1px solid var(--bs-border-color);
  white-space: nowrap; }
.dl-list { flex: 1; min-height: 0; overflow-y: auto; font: 11.5px/1.35 var(--bs-font-monospace); }
.dl-empty { margin: 0; padding: 10px 8px; color: var(--bs-secondary-color); font: 12px/1.4 var(--bs-body-font-family); }
.dl-sep { display: flex; align-items: center; gap: 6px; padding: 3px 8px 1px; color: var(--bs-secondary-color); font-size: 10.5px; }
.dl-sep::after { content: ""; flex: 1; border-top: 1px solid var(--bs-border-color); }
.dl-row { display: grid; grid-template-columns: 3ch 4ch minmax(0, 1fr) auto; gap: 0 .8ch; padding: 1px 4px 1px 8px; cursor: pointer;
  align-items: center; touch-action: manipulation; /* a double tap answers, rather than zooming */ }
.dl-row .info { display: none; color: var(--bs-secondary-color); white-space: nowrap; font-size: .9em; }
.dl-row .reply { border: 0; background: none; color: var(--bs-secondary-color); padding: 0 4px; font-size: 1.05em; line-height: 1; }
.dl-row .reply:hover, .dl-row .reply:focus-visible { color: var(--rf-accent); }
.dl-row.me { background: rgba(255, 90, 95, 0.22); }
.dl-row.me .msg { color: #ffc2c4; }
.dl-row .n { text-align: right; font-variant-numeric: tabular-nums; }
.dl-row .dt { display: none; }
.dl-row .msg { overflow-wrap: anywhere; }
/* What we sent, yellow as in WSJT-X. */
.dl-row.tx { background: rgba(255, 214, 10, 0.2); cursor: default; }
.dl-row.tx .msg { color: #ffe680; }
.dl-row.cq { background: rgba(60, 207, 110, 0.13); }
.dl-row.cq .msg { color: var(--rf-cq); }
.dl-row.ap .msg::after { content: " a"; color: var(--bs-secondary-color); }
.dl-row.rescue .msg::after { content: " r"; color: var(--bs-secondary-color); }
.dl-row.fresh { animation: fresh 1.5s ease-out; }
.dl-row:active { background: rgba(255, 176, 32, 0.25); }
@keyframes fresh { from { background: rgba(255, 176, 32, 0.35); } }
@media (min-width: 992px) {
  .dl-list { font-size: 13px; }
  .dl-row { grid-template-columns: 3ch 4ch 4.5ch minmax(0, 1fr) auto auto; }
  .dl-row .dt { display: block; }
  .dl-row .info { display: block; }
}
</style>
