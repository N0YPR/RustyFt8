<!-- SPDX-FileCopyrightText: 2026 John Rudolf Lewis (N0YPR) -->
<!-- SPDX-License-Identifier: GPL-3.0-or-later -->
<!-- Who we hear (our decodes), who hears us (PSKReporter) and who we worked this session (the
     server's logged QSOs), on a globe. What it shows is set in its settings (the gear) or by
     tapping the legend. -->
<script setup>
import { computed, onBeforeUnmount, onMounted, ref, watch } from "vue";
import { GlobeRenderer, KINDS } from "../lib/globe.js";

const props = defineProps({ conn: Object, store: Object, settings: Object, visible: Boolean });
const canvas = ref();
const selected = ref(null);
const counts = ref({ rx: 0, tx: 0, both: 0, qso: 0 });
// Settings key for each kind; the legend toggles the same ones.
const KEY = { rx: "globeRx", tx: "globeTx", both: "globeBoth", qso: "globeQso" };
const shown = computed(() => Object.fromEntries(Object.entries(KEY).map(([k, key]) => [k, props.settings[key]])));
let globe = null;
let timer = null;

const station = computed(() => props.conn.state.station);
const heardby = computed(() => props.conn.state.heardby);
const windowMin = computed(() => heardby.value?.minutes ?? 10);

function refresh() {
  if (!globe) return;
  const st = station.value, dial = st?.dial;
  const heard = [], gridOf = new Map();
  const cqOnly = props.settings.globeHeard === "cq";
  for (const e of props.store.band) {
    const i = e.info;
    if (e.sep || !i || i.pos !== "grid" || !i.grid) continue;
    gridOf.set(i.call, i.grid);
    if (cqOnly && !/^CQ /.test(e.msg)) continue;
    heard.push({ call: i.call, grid: i.grid, snr: e.snr, freq: dial ? dial + e.freq : null, mode: e.mode || "FT8", time: e.slot });
  }
  // A QSO is placed by the grid it carried, else by one heard from that station.
  const qsos = props.conn.state.logged
    .map((q) => ({ call: q.call, grid: q.grid || gridOf.get(q.call), time: q.end, rpt_sent: q.rpt_sent, rpt_rcvd: q.rpt_rcvd,
      freq: dial ? dial + q.freq : null, mode: "FT8" }))
    .filter((q) => q.grid);
  globe.setData({
    home: st?.qso?.my_grid ? { call: st.qso.my_call, grid: st.qso.my_grid } : null,
    heard,
    heardBy: heardby.value?.spots ?? [],
    qsos,
    now: Date.now() / 1000,
    windowMin: windowMin.value,
  });
  counts.value = globe.counts();
}

onMounted(() => {
  globe = new GlobeRenderer(canvas.value, { onSelect: (s) => (selected.value = s) });
  globe.setShow(shown.value);
  refresh();
  // Keep the fade moving (ages are worked out on each draw), and re-gather the data now and
  // then so stations past the window leave the counts too.
  let n = 0;
  timer = setInterval(() => { if (++n % 6 === 0) refresh(); else if (props.visible) globe.tick(); }, 5000);
});
onBeforeUnmount(() => { clearInterval(timer); globe?.destroy(); });
watch(() => props.store.band.length, refresh);
watch(heardby, refresh);
watch(() => props.conn.state.logged.length, refresh);
watch(() => props.settings.globeHeard, refresh);
watch(shown, (v) => globe?.setShow(v));
watch(() => [station.value?.qso?.my_grid, station.value?.qso?.my_call, station.value?.dial], refresh);
watch(() => props.visible, (v) => { if (v) requestAnimationFrame(() => globe?.resize()); });

function toggle(k) {
  props.settings[KEY[k]] = !props.settings[KEY[k]];
}

const ago = (t) => { const m = Math.round((Date.now() / 1000 - t) / 60); return m < 1 ? "just now" : `${m} min ago`; };
const snrColor = (s) => (s >= 0 ? "#4ade80" : s >= -10 ? "#facc15" : "#fb7a3c");
const mhz = (f) => (f ? `${(f / 1e6).toFixed(3)} MHz` : "");
const pskStatus = computed(() => {
  const h = heardby.value;
  if (!station.value?.qso?.my_call) return "PSKReporter: set your callsign";
  if (!h) return "PSKReporter: waiting for the first report…";
  return h.error ? `PSKReporter: ${h.error}` : `PSKReporter: updated ${ago(h.generated)}`;
});
</script>

<template>
  <div class="globe">
    <canvas ref="canvas"></canvas>
    <div class="panel hud">
      <template v-if="station?.qso?.my_grid"><b>{{ station.qso.my_call }}</b> {{ station.qso.my_grid }} · last {{ windowMin }} min<br></template>
      <template v-else>Set your grid (tap your callsign above) to see the globe.<br></template>
      <span class="dim">{{ pskStatus }}</span>
    </div>
    <div class="panel legend">
      <button v-for="k in ['rx', 'tx', 'both', 'qso']" :key="k" type="button" :class="{ off: !shown[k] }"
        :aria-pressed="shown[k]" @click="toggle(k)">
        <i :style="{ background: `rgb(${KINDS[k].rgb})` }"></i>{{ KINDS[k].label }} <b>{{ counts[k] }}</b>
      </button>
    </div>
    <div v-if="selected" class="panel info">
      <b>{{ selected.call }}</b>&nbsp; {{ selected.grid }} · {{ Math.round(selected.km).toLocaleString() }} km
      <div v-if="selected.rx">We hear them: <span :style="{ color: snrColor(selected.rx.snr) }">{{ selected.rx.snr }} dB</span>
        · {{ mhz(selected.rx.freq) }} {{ selected.rx.mode }} · {{ ago(selected.rx.time) }}</div>
      <div v-if="selected.qso">Worked: sent {{ selected.qso.rpt_sent ?? "?" }}, rcvd {{ selected.qso.rpt_rcvd ?? "?" }}
        · {{ ago(selected.qso.time) }}</div>
      <div v-if="selected.tx">They hear us: <span :style="{ color: snrColor(selected.tx.snr) }">{{ selected.tx.snr }} dB</span>
        · {{ mhz(selected.tx.freq) }} {{ selected.tx.mode }} · {{ ago(selected.tx.time) }}</div>
    </div>
    <button type="button" class="panel home" title="Recentre on your station" @click="globe.recentre()">⌖ home</button>
  </div>
</template>

<style scoped>
.globe { position: relative; flex: 1; min-height: 0; background: #000; color: #9fe3ff; overflow: hidden;
  font: 12.5px/1.35 -apple-system, system-ui, sans-serif; user-select: none; -webkit-user-select: none; }
canvas { display: block; width: 100%; height: 100%; touch-action: none; }
.panel { position: absolute; background: rgba(8, 18, 28, .82); border: 1px solid #1d3a4f; border-radius: 10px; padding: 6px 10px; }
.hud { top: 8px; left: 8px; max-width: calc(100% - 16px); }
.hud b, .info b { color: #e6f7ff; font-weight: 600; }
.dim { color: #5f8ea6; font-size: 11px; }
.legend { bottom: 10px; left: 8px; padding: 2px 3px; font-size: 11px; }
.legend button { background: none; border: 0; color: #cfeeff; font: inherit; padding: 5px 6px; }
.legend button.off { opacity: .35; text-decoration: line-through; }
.legend i { display: inline-block; width: 8px; height: 8px; border-radius: 50%; margin-right: 4px; }
.legend b { color: #e6f7ff; }
.info { bottom: 52px; left: 50%; transform: translateX(-50%); white-space: nowrap; }
.info b { font-size: 14px; }
.home { bottom: 10px; right: 10px; color: #9fe3ff; font-size: 12.5px; }
</style>
