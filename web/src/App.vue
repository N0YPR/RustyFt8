<!-- SPDX-FileCopyrightText: 2026 John Rudolf Lewis (N0YPR) -->
<!-- SPDX-License-Identifier: GPL-3.0-or-later -->
<!--
  Layout:
  * tablet and up (>= 768 px wide): everything on one screen - waterfall across the top, the
    two decode panes below, the QSO under them (beside them from 1200 px).
  * phone: a switch between Decodes (both panes and the QSO) and Waterfall.
  The waterfall keeps drawing while it is switched away, so it is current when it comes back.
-->
<script setup>
import { computed, ref } from "vue";
import { createConnection } from "./lib/connection.js";
import { createDecodeStore } from "./lib/decodes.js";
import { createSettings } from "./lib/settings.js";
import { utc } from "./lib/waterfall.js";
import WaterfallView from "./components/WaterfallView.vue";
import DecodeList from "./components/DecodeList.vue";
import QsoPanel from "./components/QsoPanel.vue";
import FreqBar from "./components/FreqBar.vue";
import SettingsPanel from "./components/SettingsPanel.vue";

const conn = createConnection();
const store = createDecodeStore(conn);
const settings = createSettings();
const showSettings = ref(false);
const clock = ref(null);

const status = computed(() => {
  const s = conn.state;
  if (!s.connected) return "connecting…";
  if (!s.rowRate) return "connected, waiting for audio";
  return `${s.rowRate.toFixed(1)} rows/s`;
});

// Tapping a decode moves Rx to it, as double-clicking does in WSJT-X.
const pick = (d) => conn.setFreq("rx", d.freq);
</script>

<template>
  <div class="app">
    <header class="app-head">
      <span class="dot" :class="{ live: conn.state.connected }" :title="conn.state.connected ? 'connected' : 'disconnected'"></span>
      <h1>RustyFT8</h1>
      <span class="status">{{ status }}</span>
      <span class="clock">{{ clock ? utc(clock) : "--:--:--" }}</span>
      <button type="button" class="gear" :class="{ on: showSettings }" aria-label="waterfall settings"
        :aria-expanded="showSettings" @click="showSettings = !showSettings">⚙</button>
    </header>

    <nav class="phone-tabs nav nav-underline nav-fill d-md-none" role="tablist">
      <button v-for="v in ['decodes', 'waterfall']" :key="v" type="button" role="tab" class="nav-link"
        :class="{ active: settings.view === v }" :aria-selected="settings.view === v" @click="settings.view = v">
        {{ v === "decodes" ? "Decodes" : "Waterfall" }}
      </button>
    </nav>

    <SettingsPanel v-if="showSettings" :settings="settings" />

    <main class="app-main">
      <section class="wf-pane" :class="{ 'phone-off': settings.view !== 'waterfall' }">
        <WaterfallView :conn="conn" :settings="settings" @clock="clock = $event" />
      </section>
      <section class="work-pane" :class="{ 'phone-off': settings.view !== 'decodes' }">
        <div class="decode-panes">
          <DecodeList title="Band Activity" :entries="store.band" empty="Every decode, at the end of each slot." @pick="pick" />
          <DecodeList title="Rx Frequency" :entries="store.rx"
            empty="Decodes within 10 Hz of your Rx frequency. Tap a decode to listen there." @pick="pick">
            <template #head><span class="rx-head">{{ conn.state.freqs ? conn.state.freqs.rx + " Hz" : "" }}</span></template>
          </DecodeList>
        </div>
        <QsoPanel class="qso-pane" />
      </section>
    </main>

    <FreqBar :conn="conn" />
  </div>
</template>

<style scoped>
.app { display: flex; flex-direction: column; height: 100dvh; overflow: hidden;
  padding: env(safe-area-inset-top) env(safe-area-inset-right) 0 env(safe-area-inset-left); }
.app-head { display: flex; align-items: center; gap: 10px; padding: 8px 12px; background: var(--rf-panel); }
.app-head h1 { font-size: 15px; margin: 0; font-weight: 600; }
.dot { width: 9px; height: 9px; border-radius: 50%; background: var(--bs-danger); flex: none; }
.dot.live { background: var(--rf-rx); }
.status { flex: 1; min-width: 0; font-size: 12px; color: var(--bs-secondary-color); white-space: nowrap; overflow: hidden;
  text-overflow: ellipsis; }
.clock { font-size: 13px; font-variant-numeric: tabular-nums; }
.gear { flex: none; background: none; border: 0; padding: 0 2px; font-size: 18px; line-height: 1; color: var(--bs-secondary-color); }
.gear.on { color: var(--rf-accent); }
.phone-tabs { background: var(--rf-panel); border-bottom: 1px solid var(--bs-border-color); --bs-nav-link-padding-y: 6px;
  --bs-nav-underline-link-active-color: var(--bs-body-color); --bs-nav-underline-border-width: 2px; }
.phone-tabs .nav-link { font-size: 13px; font-weight: 600; color: var(--bs-secondary-color); border-radius: 0; }
.phone-tabs .nav-link.active { border-bottom-color: var(--rf-accent); }

.app-main { flex: 1; min-height: 0; display: flex; flex-direction: column; }
.wf-pane { flex: 1; min-height: 0; display: flex; }
.work-pane { flex: 1; min-height: 0; display: flex; flex-direction: column; }
.decode-panes { flex: 1; min-height: 0; display: grid; grid-template-columns: 1fr 1fr; }
.decode-panes > :deep(* + *) { border-left: 1px solid var(--bs-border-color); }
.qso-pane { flex: none; border-top: 1px solid var(--bs-border-color); }
.rx-head { color: var(--rf-rx); font-variant-numeric: tabular-nums; }

/* Phone: one view at a time. */
@media (max-width: 767.98px) {
  .phone-off { display: none; }
}
/* Tablet and up: all on one screen, the waterfall taking the top part. */
@media (min-width: 768px) {
  .wf-pane { flex: 0 0 40%; border-bottom: 1px solid var(--bs-border-color); }
}
/* Wide: QSO beside the decode panes rather than under them. */
@media (min-width: 1200px) {
  .wf-pane { flex-basis: 45%; }
  .work-pane { flex-direction: row; }
  .qso-pane { width: 380px; border-top: 0; border-left: 1px solid var(--bs-border-color); }
}
</style>
