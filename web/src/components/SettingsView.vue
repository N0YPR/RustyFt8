<!-- SPDX-FileCopyrightText: 2026 John Rudolf Lewis (N0YPR) -->
<!-- SPDX-License-Identifier: GPL-3.0-or-later -->
<!-- The settings menu: the server's settings (server.toml), section by section, and this
     device's display settings. Edit any section and Save: the server checks everything,
     saves it, and puts it into effect; a new radio or transmitter connects without a restart,
     and its status shows at the top of its section. Full screen on a phone, a sheet beside the
     station on a tablet. -->
<script setup>
import { computed, reactive, ref, watch } from "vue";
import WaterfallSettings from "./WaterfallSettings.vue";
import GlobeSettings from "./GlobeSettings.vue";
import { changePassword } from "../lib/auth.js";

const props = defineProps({
  conn: Object,
  display: Object, // this device's display settings (lib/settings.js)
  logout: { type: Function, default: null },
});
const emit = defineEmits(["close"]);

const server = computed(() => props.conn.state.settings);
const status = computed(() => props.conn.state.status);
const clone = (v) => JSON.parse(JSON.stringify(v ?? {}));

// The form: a copy of the server's settings, edited here until saved.
const form = ref(clone(server.value));
const radioPassword = ref(null); // a new radio password, only when being changed
const errors = ref({});          // "section.field" -> message
const general = ref([]);         // errors not about one setting
const notes = ref([]);
const saving = ref(false);
// Saved, and waiting for the server's new settings (they come after its reply).
let syncing = false;
const dirty = computed(() => JSON.stringify(form.value) !== JSON.stringify(server.value ?? {}) || radioPassword.value !== null);
// The server's settings change (saved here, or from another browser): take them, unless
// there are edits here not yet saved.
watch(server, (v) => {
  if (!dirty.value || saving.value || syncing) form.value = clone(v);
  syncing = false;
});

function save() {
  errors.value = {};
  general.value = [];
  notes.value = [];
  saving.value = true;
  const sent = clone(form.value);
  delete sent.radio?.password_set;
  if (radioPassword.value !== null) sent.radio.password = radioPassword.value;
  props.conn.send("save_settings", { settings: sent });
}
watch(() => props.conn.state.saved, (r) => {
  if (!r || !saving.value) return;
  saving.value = false;
  if (r.ok) {
    radioPassword.value = null;
    notes.value = r.notes;
    // The form now holds what was saved; the server's settings follow, tidied (the callsign
    // upper-cased and so on), and replace it.
    syncing = true;
  } else {
    for (const e of r.errors) {
      if (e.section && e.field) errors.value[`${e.section}.${e.field}`] = e.message;
      else general.value.push(e.message);
    }
  }
});
function discard() {
  form.value = clone(server.value);
  radioPassword.value = null;
  errors.value = {};
  general.value = [];
}
const err = (key) => errors.value[key];

// Sound cards, asked for when the menu opens.
props.conn.send("list_devices");
const inputs = computed(() => props.conn.state.devices?.inputs ?? []);
const outputs = computed(() => props.conn.state.devices?.outputs ?? []);

const SOURCES = [
  ["soundcard", "Sound card"], ["icom", "Icom on the network"], ["openwebrx", "OpenWebRX receiver"],
  ["kiwisdr", "KiwiSDR receiver"], ["websdr", "WebSDR receiver"], ["file", "Recording (WAV file)"],
];
const src = computed(() => form.value.radio?.source);
const networked = computed(() => ["icom", "openwebrx", "kiwisdr", "websdr"].includes(src.value));
const PORTS = { icom: "0: 50001", websdr: "0: 8901" };

// Where transmit audio goes: one choice over [transmit] device and wav.
const output = computed({
  get() {
    const t = form.value.transmit ?? {};
    return t.device ? "soundcard" : t.wav ? "wav" : "none";
  },
  set(v) {
    const t = form.value.transmit;
    if (v === "soundcard") { t.wav = ""; t.device = t.device || outputs.value.find((d) => d.default)?.name || "default"; }
    else if (v === "wav") { t.device = ""; t.wav = t.wav || "/tmp/rustyft8-tx"; }
    else { t.device = ""; t.wav = ""; }
  },
});

const STATES = { off: "Off", connecting: "Connecting", ok: "Working", error: "Problem" };
const statusOf = (part) => status.value?.[part] ?? { state: "off" };

// The web password: through the login, not the settings file.
const pw = reactive({ current: "", next: "", again: "", message: "", ok: false });
async function setPassword() {
  pw.message = "";
  pw.ok = false;
  if (pw.next.length < 8) return (pw.message = "At least 8 characters.");
  if (pw.next !== pw.again) return (pw.message = "The two new passwords differ.");
  const why = await changePassword(pw.current, pw.next);
  if (why) return (pw.message = why.charAt(0).toUpperCase() + why.slice(1) + ".");
  Object.assign(pw, { current: "", next: "", again: "", ok: true, message: "Password changed. Other browsers must log in again." });
}
</script>

<template>
  <div class="backdrop" @click.self="emit('close')">
    <section class="sheet" role="dialog" aria-modal="true" aria-label="Settings">
      <header class="top">
        <h2>Settings</h2>
        <button type="button" class="btn-close btn-close-white" aria-label="Close settings" @click="emit('close')"></button>
      </header>

      <div class="body">
        <p v-if="!server" class="muted">Waiting for the server's settings…</p>
        <template v-else>
          <div v-for="g in general" :key="g" class="alert-line" role="alert">{{ g }}</div>
          <div v-for="n in notes" :key="n" class="note" role="status">{{ n }}</div>

          <fieldset>
            <legend>Station</legend>
            <label for="s-call">Callsign</label>
            <input id="s-call" v-model="form.station.call" class="form-control form-control-sm" :class="{ bad: err('station.call') }" autocapitalize="characters">
            <small v-if="err('station.call')" class="why">{{ err("station.call") }}</small>
            <label for="s-grid">Grid square</label>
            <input id="s-grid" v-model="form.station.grid" class="form-control form-control-sm" :class="{ bad: err('station.grid') }" placeholder="DN70 or DN70LQ">
            <small v-if="err('station.grid')" class="why">{{ err("station.grid") }}</small>
          </fieldset>

          <fieldset>
            <legend>Radio</legend>
            <div class="status" :class="statusOf('radio').state" data-testid="radio-status">
              <b>{{ STATES[statusOf("radio").state] }}</b><span v-if="statusOf('radio').detail">: {{ statusOf("radio").detail }}</span>
            </div>
            <label for="s-source">Audio from</label>
            <select id="s-source" v-model="form.radio.source" class="form-select form-select-sm">
              <option v-for="[v, t] in SOURCES" :key="v" :value="v">{{ t }}</option>
            </select>
            <template v-if="src === 'soundcard'">
              <label for="s-device">Sound card</label>
              <select id="s-device" v-model="form.radio.device" class="form-select form-select-sm">
                <option value="">The system default</option>
                <option v-for="d in inputs" :key="d.name" :value="d.name">{{ d.name }}{{ d.default ? " (default)" : "" }}</option>
                <option v-if="form.radio.device && !inputs.some((d) => d.name === form.radio.device)" :value="form.radio.device">{{ form.radio.device }} (not found)</option>
              </select>
              <label for="s-channel">Channel</label>
              <select id="s-channel" v-model="form.radio.channel" class="form-select form-select-sm">
                <option value="left">Left</option><option value="right">Right</option><option value="mono">Both (mono)</option>
              </select>
            </template>
            <template v-if="networked">
              <label for="s-host">{{ src === "icom" ? "Radio's address" : src === "websdr" ? "WebSDR address, or paste its page's URL" : "Receiver's address" }}</label>
              <input id="s-host" v-model="form.radio.host" class="form-control form-control-sm" :class="{ bad: err('radio.host') }"
                :placeholder="src === 'websdr' ? 'http://websdr.example.org:8901/' : '192.168.1.50'" autocapitalize="off" inputmode="url">
              <small v-if="err('radio.host')" class="why">{{ err("radio.host") }}</small>
              <label for="s-port">Port</label>
              <input id="s-port" v-model.number="form.radio.port" type="number" min="0" max="65535" class="form-control form-control-sm"
                :placeholder="PORTS[src] ?? '0: 8073'">
            </template>
            <template v-if="src === 'icom'">
              <label for="s-user">Network user (set on the radio)</label>
              <input id="s-user" v-model="form.radio.user" class="form-control form-control-sm" :class="{ bad: err('radio.user') }" autocapitalize="off" autocomplete="off">
              <small v-if="err('radio.user')" class="why">{{ err("radio.user") }}</small>
              <label for="s-rpw">Network password</label>
              <div v-if="radioPassword === null" class="line">
                <span class="muted">{{ form.radio.password_set ? "Set" : "Not set" }}</span>
                <button type="button" class="btn btn-sm btn-outline-secondary" @click="radioPassword = ''">{{ form.radio.password_set ? "Change" : "Set" }}</button>
              </div>
              <input v-else id="s-rpw" v-model="radioPassword" type="password" class="form-control form-control-sm" autocomplete="off">
            </template>
            <template v-if="src === 'openwebrx' || src === 'kiwisdr' || src === 'websdr'">
              <label for="s-freq">Dial, kHz</label>
              <input id="s-freq" v-model.number="form.radio.freq" type="number" step="any" class="form-control form-control-sm" :class="{ bad: err('radio.freq') }">
              <small v-if="err('radio.freq')" class="why">{{ err("radio.freq") }}</small>
            </template>
            <template v-if="src === 'file'">
              <label for="s-file">WAV file on the server</label>
              <input id="s-file" v-model="form.radio.file" class="form-control form-control-sm" :class="{ bad: err('radio.file') }">
              <small v-if="err('radio.file')" class="why">{{ err("radio.file") }}</small>
            </template>
          </fieldset>

          <fieldset>
            <legend>Transmit</legend>
            <div class="status" :class="statusOf('transmit').state" data-testid="transmit-status">
              <b>{{ STATES[statusOf("transmit").state] }}</b><span v-if="statusOf('transmit').detail">: {{ statusOf("transmit").detail }}</span>
            </div>
            <label for="s-output">Transmit audio to</label>
            <select id="s-output" v-model="output" class="form-select form-select-sm">
              <option value="none">{{ src === "icom" ? "The radio (Icom)" : "Nowhere: receive only" }}</option>
              <option value="soundcard">A sound card</option>
              <option value="wav">WAV files (no radio)</option>
            </select>
            <template v-if="output === 'soundcard'">
              <label for="s-txdev">Sound card</label>
              <select id="s-txdev" v-model="form.transmit.device" class="form-select form-select-sm">
                <option value="default">The system default</option>
                <option v-for="d in outputs" :key="d.name" :value="d.name">{{ d.name }}{{ d.default ? " (default)" : "" }}</option>
                <option v-if="form.transmit.device !== 'default' && !outputs.some((d) => d.name === form.transmit.device)" :value="form.transmit.device">{{ form.transmit.device }} (not found)</option>
              </select>
            </template>
            <template v-if="output === 'wav'">
              <label for="s-wav">Folder on the server</label>
              <input id="s-wav" v-model="form.transmit.wav" class="form-control form-control-sm" :class="{ bad: err('transmit.wav') }">
              <small v-if="err('transmit.wav')" class="why">{{ err("transmit.wav") }}</small>
            </template>
            <label for="s-rig">Hamlib rigctld (PTT and dial)</label>
            <input id="s-rig" v-model="form.transmit.rigctld" class="form-control form-control-sm" :placeholder="src === 'icom' ? 'not needed for an Icom' : 'localhost, or empty for VOX'" autocapitalize="off">
            <label v-if="form.transmit.rigctld" class="check"><input v-model="form.transmit['data-ptt']" type="checkbox"> Data PTT (the radio takes USB audio)</label>
            <small v-if="err('transmit.data-ptt')" class="why">{{ err("transmit.data-ptt") }}</small>
            <label class="check"><input v-model="form.transmit['hold-tx']" type="checkbox"> Hold TX frequency</label>
          </fieldset>

          <fieldset>
            <legend>Decoding and clock</legend>
            <label for="s-depth">Decoding depth</label>
            <select id="s-depth" v-model.number="form.decode.depth" class="form-select form-select-sm">
              <option :value="1">1: fast</option><option :value="2">2</option><option :value="3">3: deepest</option>
            </select>
            <label class="check"><input v-model="form.decode.ft4" type="checkbox"> FT4 instead of FT8 (receive only)</label>
            <small v-if="err('decode.ft4')" class="why">{{ err("decode.ft4") }}</small>
            <label for="s-clock">Clock correction</label>
            <select id="s-clock" v-model="form.clock.mode" class="form-select form-select-sm">
              <option value="system">None: trust the system clock</option>
              <option value="decodes">From the stations decoded</option>
              <option value="audio">From the sync patterns in the audio</option>
            </select>
          </fieldset>

          <fieldset>
            <legend>PSKReporter</legend>
            <label class="check"><input v-model="form.pskreporter.query" type="checkbox"> Show who hears us</label>
            <label for="s-minutes">Looking back, minutes</label>
            <input id="s-minutes" v-model.number="form.pskreporter.minutes" type="number" min="1" max="1440" class="form-control form-control-sm" :class="{ bad: err('pskreporter.minutes') }">
            <small v-if="err('pskreporter.minutes')" class="why">{{ err("pskreporter.minutes") }}</small>
            <label class="check"><input v-model="form.pskreporter.send" type="checkbox"> Report the stations we hear</label>
          </fieldset>

          <fieldset>
            <legend>Web access</legend>
            <label for="s-listen">Serve the web UI on</label>
            <input id="s-listen" v-model="form.web.listen" class="form-control form-control-sm" :class="{ bad: err('web.listen') }">
            <small v-if="err('web.listen')" class="why">{{ err("web.listen") }}</small>
            <template v-if="logout">
              <form class="pw" @submit.prevent="setPassword">
                <span class="sub">Change the password</span>
                <input v-model="pw.current" type="password" class="form-control form-control-sm" placeholder="Current password" aria-label="Current password" autocomplete="current-password">
                <input v-model="pw.next" type="password" class="form-control form-control-sm" placeholder="New password" aria-label="New password" autocomplete="new-password">
                <input v-model="pw.again" type="password" class="form-control form-control-sm" placeholder="The same again" aria-label="New password again" autocomplete="new-password">
                <div v-if="pw.message" :class="pw.ok ? 'note' : 'why'" role="status">{{ pw.message }}</div>
                <button type="submit" class="btn btn-sm btn-outline-info">Change password</button>
              </form>
              <button type="button" class="btn btn-sm btn-outline-secondary" @click="logout()">Log out</button>
            </template>
          </fieldset>
        </template>

        <fieldset>
          <legend>Display (this device)</legend>
          <span class="sub">Waterfall</span>
          <WaterfallSettings :settings="display" />
          <span class="sub">Globe</span>
          <GlobeSettings :settings="display" />
        </fieldset>
      </div>

      <footer v-if="server && (dirty || saving)" class="bar">
        <span class="muted">{{ saving ? "Saving…" : "Unsaved changes" }}</span>
        <button type="button" class="btn btn-sm btn-outline-secondary" :disabled="saving" @click="discard">Discard</button>
        <button type="button" class="btn btn-sm btn-info" :disabled="saving" @click="save">Save</button>
      </footer>
    </section>
  </div>
</template>

<style scoped>
.backdrop { position: fixed; inset: 0; z-index: 50; background: rgba(0, 0, 0, 0.5); display: flex; justify-content: flex-end; }
.sheet { width: 100%; max-width: 520px; height: 100%; display: flex; flex-direction: column; background: var(--bs-body-bg);
  border-left: 1px solid var(--bs-border-color); padding-top: env(safe-area-inset-top); }
.top { display: flex; align-items: center; justify-content: space-between; padding: 10px 16px; border-bottom: 1px solid var(--bs-border-color); }
h2 { font-size: 17px; margin: 0; }
.body { flex: 1 1 auto; overflow-y: auto; padding: 8px 16px 24px; }
fieldset { display: flex; flex-direction: column; gap: 4px; padding: 12px 0; border-bottom: 1px solid var(--bs-border-color); }
legend { font-size: 14px; font-weight: 600; margin-bottom: 2px; }
label { font-size: 12px; color: var(--bs-secondary-color); margin: 4px 0 0; }
label.check { display: flex; gap: 8px; align-items: center; color: var(--bs-body-color); font-size: 13px; }
.sub { font-size: 12px; font-weight: 600; margin-top: 8px; color: var(--bs-secondary-color); }
.line { display: flex; align-items: center; gap: 10px; }
.muted { font-size: 12px; color: var(--bs-secondary-color); }
.why { font-size: 12px; color: var(--rf-tx); }
.bad { border-color: var(--rf-tx); }
.note { font-size: 12px; color: var(--rf-accent); }
.alert-line { font-size: 13px; color: var(--rf-tx); margin: 6px 0; }
.status { font-size: 12px; padding: 4px 8px; border-radius: 4px; background: var(--rf-panel); }
.status.ok b { color: var(--rf-accent); }
.status.error b { color: var(--rf-tx); }
.status.connecting b { color: #d9a441; }
.pw { display: flex; flex-direction: column; gap: 4px; margin: 6px 0; }
.pw .btn, fieldset > .btn { align-self: flex-start; margin-top: 4px; }
.bar { display: flex; align-items: center; gap: 8px; justify-content: flex-end; padding: 10px 16px calc(10px + env(safe-area-inset-bottom));
  border-top: 1px solid var(--bs-border-color); background: var(--rf-panel); }
.bar .muted { margin-right: auto; }
:deep(.sp) { padding: 6px 0; background: none; border: 0; }
</style>
