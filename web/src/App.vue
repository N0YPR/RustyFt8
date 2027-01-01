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
import { computed, onUnmounted, ref } from "vue";
import { createConnection } from "./lib/connection.js";
import { createDecodeStore } from "./lib/decodes.js";
import { createSettings } from "./lib/settings.js";
import { utc } from "./lib/waterfall.js";
import WaterfallView from "./components/WaterfallView.vue";
import GlobeView from "./components/GlobeView.vue";
import DecodeList from "./components/DecodeList.vue";
import QsoPanel from "./components/QsoPanel.vue";
import FreqBar from "./components/FreqBar.vue";
import WaterfallSettings from "./components/WaterfallSettings.vue";
import GlobeSettings from "./components/GlobeSettings.vue";
import IdentityDialog from "./components/IdentityDialog.vue";
import SettingsView from "./components/SettingsView.vue";
import Notices from "./components/Notices.vue";

const props = defineProps({
  /** Log this browser out; null when the server has no login. */
  logout: { type: Function, default: null },
});
const conn = createConnection();
onUnmounted(() => conn.close());
const store = createDecodeStore(conn);
const settings = createSettings();
const showSettings = ref(false);
const showIdentity = ref(false);
const showMenu = ref(false);
const station = computed(() => conn.state.station);
const myCall = computed(() => station.value?.qso?.my_call ?? "");

const BANDS = [[1.8, 2.0, "160m"], [3.5, 4.0, "80m"], [5.25, 5.45, "60m"], [7.0, 7.3, "40m"], [10.1, 10.15, "30m"],
  [14.0, 14.35, "20m"], [18.068, 18.168, "17m"], [21.0, 21.45, "15m"], [24.89, 24.99, "12m"], [28.0, 29.7, "10m"],
  [50.0, 54.0, "6m"], [144.0, 148.0, "2m"]];
const dial = computed(() => {
  const hz = station.value?.dial;
  if (!hz) return null;
  const mhz = hz / 1e6;
  const band = BANDS.find(([lo, hi]) => mhz >= lo && mhz <= hi)?.[2];
  return { text: mhz.toFixed(3), band };
});
function changeDial() {
  if (!station.value?.rig_control) return;
  const v = window.prompt("Dial frequency, kHz (e.g. 14074)", station.value.dial ? String(station.value.dial / 1000) : "");
  const khz = parseFloat(v ?? "");
  if (Number.isFinite(khz) && khz > 0) conn.send("set_dial", { hz: Math.round(khz * 1000) });
}
// Phone: one switch for Decodes, Waterfall and Globe (the last two share the top pane).
const phoneTabs = [{ id: "decodes", label: "Decodes" }, { id: "waterfall", label: "Waterfall" }, { id: "globe", label: "Globe" }];
const phoneTab = computed(() => (settings.view === "decodes" ? "decodes" : settings.panel));
function choosePhoneTab(id) {
  if (id === "decodes") settings.view = "decodes";
  else { settings.view = "waterfall"; settings.panel = id; }
}
// Answer a decode, as double-clicking does in WSJT-X.
const reply = (d) => conn.send("answer", { slot: d.slot, snr: d.snr, dt: d.dt, freq: d.freq, msg: d.msg });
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
      <button type="button" class="ident" :title="'My station: tap to change'" @click="showIdentity = true">
        {{ myCall || "set call" }}<span v-if="station?.qso?.my_grid" class="grid">{{ " " + station.qso.my_grid }}</span>
      </button>
      <button v-if="dial" type="button" class="dial" :disabled="!station?.rig_control"
        :title="station?.rig_control ? 'Tap to change the dial' : 'Dial (read-only: no rig control)'" @click="changeDial">
        {{ dial.text }}<span v-if="dial.band" class="band">{{ " " + dial.band }}</span>
      </button>
      <span v-if="station?.transmitting" class="tx-pill">TX</span>
      <span class="status">{{ status }}</span>
      <span class="clock">{{ clock ? utc(clock) : "--:--:--" }}</span>
      <button type="button" class="gear menu" aria-label="Settings" title="Settings" @click="showMenu = true">☰</button>
      <!-- Settings for whichever the top pane shows: the waterfall or the globe. -->
      <button type="button" class="gear" :class="{ on: showSettings }" :aria-label="`${settings.panel} settings`"
        :aria-expanded="showSettings" @click="showSettings = !showSettings">⚙</button>
    </header>

    <nav class="phone-tabs nav nav-underline nav-fill d-md-none" role="tablist">
      <button v-for="t in phoneTabs" :key="t.id" type="button" role="tab" class="nav-link"
        :class="{ active: phoneTab === t.id }" :aria-selected="phoneTab === t.id" @click="choosePhoneTab(t.id)">
        {{ t.label }}
      </button>
    </nav>

    <template v-if="showSettings">
      <GlobeSettings v-if="settings.panel === 'globe'" :settings="settings" />
      <WaterfallSettings v-else :settings="settings" />
    </template>

    <main class="app-main">
      <section class="wf-pane" :class="{ 'phone-off': settings.view !== 'waterfall' }">
        <!-- Both stay mounted, so the waterfall keeps drawing while the globe is shown. -->
        <div class="pane" :class="{ hidden: settings.panel !== 'waterfall' }">
          <WaterfallView :conn="conn" :settings="settings" @clock="clock = $event" />
        </div>
        <div class="pane" :class="{ hidden: settings.panel !== 'globe' }">
          <GlobeView :conn="conn" :store="store" :settings="settings" :visible="settings.panel === 'globe'" />
        </div>
        <div class="pane-switch d-none d-md-flex" role="tablist" aria-label="Top pane">
          <button v-for="p in ['waterfall', 'globe']" :key="p" type="button" role="tab" :class="{ on: settings.panel === p }"
            :aria-selected="settings.panel === p" @click="settings.panel = p">{{ p === "waterfall" ? "Waterfall" : "Globe" }}</button>
        </div>
      </section>
      <section class="work-pane" :class="{ 'phone-off': settings.view !== 'decodes' }">
        <div class="decode-panes">
          <DecodeList title="Band Activity" :entries="store.band" empty="Every decode, at the end of each slot."
            :my-call="myCall" @pick="pick" @reply="reply" />
          <DecodeList title="Rx Frequency" :entries="store.rx" :my-call="myCall"
            empty="Decodes within 10 Hz of your Rx frequency. Tap a decode to listen there." @pick="pick" @reply="reply">
            <template #head><span class="rx-head">{{ conn.state.freqs ? conn.state.freqs.rx + " Hz" : "" }}</span></template>
          </DecodeList>
        </div>
        <QsoPanel class="qso-pane" :conn="conn" @identity="showIdentity = true" />
      </section>
    </main>

    <FreqBar :conn="conn" />
    <IdentityDialog v-if="showIdentity" :conn="conn" @close="showIdentity = false" />
    <SettingsView v-if="showMenu" :conn="conn" :display="settings" :logout="props.logout" @close="showMenu = false" />
    <Notices :notices="conn.state.notices" />
  </div>
</template>

<style scoped>
.app { display: flex; flex-direction: column; height: 100dvh; overflow: hidden;
  padding: env(safe-area-inset-top) env(safe-area-inset-right) 0 env(safe-area-inset-left); }
.app-head { display: flex; align-items: center; gap: 10px; padding: 8px 12px; background: var(--rf-panel); }
.app-head h1 { font-size: 15px; margin: 0; font-weight: 600; }
.ident, .dial { background: none; border: 1px solid var(--bs-border-color); border-radius: 6px; padding: 1px 7px;
  font: 600 12.5px var(--bs-font-monospace); color: var(--bs-body-color); white-space: nowrap; }
.ident .grid, .dial .band { color: var(--bs-secondary-color); font-weight: 400; }
.dial:disabled { opacity: 1; border-style: dashed; }
.tx-pill { background: var(--rf-tx); color: #1d0405; font-weight: 800; font-size: 11px; padding: 1px 8px; border-radius: 999px; }
@media (max-width: 479.98px) { .app-head h1 { display: none; } .app-head { gap: 6px; } }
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
.wf-pane { flex: 1; min-height: 0; display: flex; position: relative; }
.pane { position: absolute; inset: 0; display: flex; }
.pane.hidden { visibility: hidden; pointer-events: none; }
.pane-switch { position: absolute; top: 30px; right: 8px; z-index: 5; border: 1px solid var(--bs-border-color); border-radius: 999px;
  overflow: hidden; background: rgba(11, 15, 20, 0.85); }
.pane-switch button { background: none; border: 0; padding: 2px 10px; font-size: 11.5px; font-weight: 600; color: var(--bs-secondary-color); }
.pane-switch button.on { background: var(--rf-accent); color: #1a1200; }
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
