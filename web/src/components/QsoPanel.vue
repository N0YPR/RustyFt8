<!-- SPDX-FileCopyrightText: 2026 John Rudolf Lewis (N0YPR) -->
<!-- SPDX-License-Identifier: GPL-3.0-or-later -->
<!-- The QSO: status, Tx1..Tx6, free text, and the transmit controls. Everything shown comes from
     the server's `state`; every button sends a command and waits for the next `state`. -->
<script setup>
import { computed, ref, watch } from "vue";
import DriveControl from "./DriveControl.vue";

const props = defineProps({ conn: Object });
const emit = defineEmits(["identity"]);
const st = computed(() => props.conn.state.station);
const qso = computed(() => st.value?.qso);
const can = computed(() => !!st.value?.can_transmit);
const send = (type, fields) => props.conn.send(type, fields);
const free = ref("");
// Short names for Tx1..Tx6, as on the compact QSO bar: tapping one jumps the QSO to that step.
const LABELS = ["GRID", "RPT", "R+RPT", "RR73", "73", "CQ"];
const next = computed(() => {
  const q = qso.value;
  if (!q) return "";
  return q.raw || q.messages[(q.tx_number || 6) - 1] || "";
});

// What each of Tx1..Tx6 is, for the status line.
const STEP = { 1: "my grid", 2: "a report", 3: "R + report", 4: "RR73", 5: "73", 6: "CQ" };
// The last message that actually went out, so the status can tell "sent" from "about to
// send". The server's `progress` cannot: like WSJT-X's, it moves as soon as a message is
// queued. (A phone that connects mid-QSO has not seen the last transmission, so it says
// "goes out next" until the next one.)
const sent = ref(null);
watch(() => [st.value?.transmitting, st.value?.tx_msg], ([on, msg]) => { if (on && msg) sent.value = msg; });
watch(() => qso.value?.partner, () => { sent.value = null; });
const stepOf = (msg) => {
  const i = qso.value?.messages.indexOf(msg) ?? -1;
  return i >= 0 ? STEP[i + 1] : msg;
};
const status = computed(() => {
  const s = st.value, q = qso.value;
  if (!s) return "Waiting for the server…";
  if (!q) return "This server has no station.";
  if (s.auto_drive?.running) return "Setting the drive from the radio's meters…";
  const going = s.transmitting && !s.tone ? s.tx_msg : null;
  if (q.partner) {
    const p = q.partner, what = STEP[q.tx_number];
    if (going) return `Working ${p} · sending ${stepOf(going)}`;
    if (q.raw) return `Free text queued: ${q.raw}`;
    if (!s.tx_enable) return `Working ${p} · ${what} is next (Enable TX is off)`;
    if (sent.value === next.value) return `Working ${p} · sent ${what}, waiting for a reply`;
    return `Working ${p} · ${what} goes out next`;
  }
  if (q.raw) return `Free text queued: ${q.raw}`;
  if (s.tx_enable && q.calling_cq) return `Calling CQ (${q.parity} slots)`;
  if (going) return `Sending ${going}`; // the last 73 of a QSO, already logged
  return "Idle: reply to a decode, or Call CQ";
});
const why = computed(() => {
  if (!st.value || can.value) return "";
  if (!qso.value?.my_call) return "Set your callsign to transmit.";
  return "No transmitter: start the server with --tx-device (or --tx-wav).";
});

function sendFree() {
  const text = free.value.trim();
  if (!text) return;
  send("transmit", { msg: text, slot: "next" });
  send("enable_tx", { on: true });
  free.value = "";
}
</script>

<template>
  <section class="qso">
    <div class="line">
      <span class="status">{{ status }}</span>
      <span v-if="st?.transmitting" class="tx-now">TX {{ st.tone ? "tone" : st.tx_msg }}</span>
      <span v-else-if="st?.atu_tuning" class="tx-now">ATU tuning…</span>
      <span v-else-if="next && st?.tx_enable" class="next">next: {{ next }}</span>
      <span v-if="why" class="why">{{ why }}
        <button v-if="!qso?.my_call" type="button" class="linkish" @click="emit('identity')">Set it</button></span>
      <span v-if="qso" class="meta">{{ st.tx }} Hz · {{ qso.parity }}</span>
    </div>

    <div class="line">
      <div class="steps" role="group" aria-label="Jump to a QSO step">
        <button v-for="(m, i) in qso?.messages ?? []" :key="i" type="button" class="step"
          :class="{ queued: qso.tx_number === i + 1 && !qso.raw }" :disabled="!m || !can"
          :title="m ? `Tx${i + 1}: ${m}` : `Tx${i + 1}`" :aria-pressed="qso.tx_number === i + 1 && !qso.raw"
          @click="send('set_tx_msg', { n: i + 1 })">{{ LABELS[i] }}</button>
      </div>
      <form class="free" @submit.prevent="sendFree">
        <input v-model="free" class="form-control form-control-sm" maxlength="13" placeholder="free text (13)"
          autocapitalize="characters" :disabled="!can" aria-label="free text, 13 characters">
        <button type="submit" class="btn btn-sm btn-outline-info" :disabled="!can || !free.trim()">Send</button>
      </form>
    </div>

    <div class="line ctl">
      <button type="button" class="btn btn-sm btn-outline-info" :disabled="!can" aria-label="Call CQ" @click="send('call_cq', { slot: 'next' })">CQ</button>
      <button type="button" class="btn btn-sm" :class="st?.tx_enable ? 'btn-warning' : 'btn-outline-warning'" :disabled="!can && !st?.tx_enable"
        :aria-pressed="!!st?.tx_enable" @click="send('enable_tx', { on: !st?.tx_enable })">Enable</button>
      <button type="button" class="btn btn-sm btn-danger" @click="send('halt')">Halt</button>
      <button type="button" class="btn btn-sm btn-outline-secondary" :disabled="!qso" @click="send('abort')">Stop QSO</button>
      <button type="button" class="btn btn-sm" :class="st?.hold_tx ? 'btn-secondary' : 'btn-outline-secondary'" :disabled="!qso"
        :aria-pressed="!!st?.hold_tx" title="Hold TX frequency" @click="send('set_hold_tx', { on: !st?.hold_tx })">Hold</button>
      <button type="button" class="btn btn-sm" :class="st?.tone ? 'btn-danger' : 'btn-outline-secondary'" :disabled="!can && !st?.tone"
        :aria-pressed="!!st?.tone" title="Steady tone for setting drive" @click="send('tone', { on: !st?.tone })">Tone</button>
      <button v-if="st?.rig_control" type="button" class="btn btn-sm btn-outline-secondary" :disabled="!can || st?.atu_tuning"
        title="Run the radio's antenna tuner" @click="send('atu_tune')">ATU</button>
    </div>
    <DriveControl :conn="conn" />
  </section>
</template>

<style scoped>
.qso { padding: 5px 8px 6px; background: var(--rf-panel); display: flex; flex-direction: column; gap: 4px; }
.line { display: flex; align-items: center; gap: 6px; min-width: 0; flex-wrap: wrap; }
.status { font-size: 12.5px; white-space: nowrap; overflow: hidden; text-overflow: ellipsis; min-width: 0; }
.next { font: 11.5px var(--bs-font-monospace); color: var(--bs-secondary-color); white-space: nowrap; overflow: hidden;
  text-overflow: ellipsis; min-width: 0; }
.meta { margin-left: auto; font-size: 11px; color: var(--bs-secondary-color); white-space: nowrap; }
.why { font-size: 11.5px; color: var(--rf-accent); }
.linkish { border: 0; background: none; padding: 0; color: var(--rf-accent); text-decoration: underline; font-size: inherit; }
.tx-now { background: var(--rf-tx); color: #1d0405; font: 700 11px var(--bs-font-monospace); padding: 1px 7px; border-radius: 999px;
  white-space: nowrap; overflow: hidden; text-overflow: ellipsis; max-width: 60%; }
.steps { display: flex; gap: 3px; flex: 1 1 auto; min-width: 0; }
.step { flex: 1 1 0; min-width: 0; padding: 2px 4px; font: 600 11px var(--bs-font-monospace); color: var(--bs-body-color);
  background: var(--bs-body-bg); border: 1px solid var(--bs-border-color); border-radius: 5px; white-space: nowrap; }
.step.queued { border-color: var(--rf-tx); background: color-mix(in srgb, var(--rf-tx) 22%, var(--bs-body-bg)); color: #ffd6d7; }
.step:disabled { opacity: .45; }
.free { display: flex; gap: 4px; flex: 1 1 200px; min-width: 0; }
.free input { font-family: var(--bs-font-monospace); text-transform: uppercase; min-width: 0; height: 26px; padding: 0 6px; font-size: 12px; }
.free .btn, .ctl .btn { --bs-btn-padding-y: 1px; --bs-btn-padding-x: 8px; --bs-btn-font-size: 12px; }
.ctl .btn { flex: 1 1 auto; }
/* Phone: the TX frequency is in the bar below, so drop it here and keep the status to one line. */
@media (max-width: 479.98px) { .meta { display: none; } }
</style>
