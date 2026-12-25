<!-- SPDX-FileCopyrightText: 2026 John Rudolf Lewis (N0YPR) -->
<!-- SPDX-License-Identifier: GPL-3.0-or-later -->
<!-- The QSO: status, Tx1..Tx6, free text, and the transmit controls. Everything shown comes from
     the server's `state`; every button sends a command and waits for the next `state`. -->
<script setup>
import { computed, ref } from "vue";

const props = defineProps({ conn: Object });
const emit = defineEmits(["identity"]);
const st = computed(() => props.conn.state.station);
const qso = computed(() => st.value?.qso);
const can = computed(() => !!st.value?.can_transmit);
const send = (type, fields) => props.conn.send(type, fields);
const free = ref("");

const PROGRESS = {
  calling: "", replying: "sent my grid", report: "sent a report", roger_report: "sent R + report",
  rogers: "sent RR73", signoff: "sent 73",
};
const status = computed(() => {
  const q = qso.value;
  if (!st.value) return "Waiting for the server…";
  if (!q) return "This server has no station.";
  if (q.raw) return `Free text queued: ${q.raw}`;
  if (q.partner) return `Working ${q.partner}${PROGRESS[q.progress] ? " · " + PROGRESS[q.progress] : ""}`;
  if (st.value.tx_enable && q.calling_cq) return `Calling CQ (${q.parity} slots)`;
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
    <div class="qso-top">
      <div class="qso-status">
        <span>{{ status }}</span>
        <span v-if="st?.transmitting" class="tx-now">TX {{ st.tone ? "tone" : st.tx_msg }}</span>
        <span v-else-if="st?.atu_tuning" class="tx-now">ATU tuning…</span>
      </div>
      <div v-if="qso" class="qso-meta">{{ st.tx }} Hz · {{ qso.parity }}</div>
    </div>
    <p v-if="why" class="qso-why">
      {{ why }}
      <button v-if="!qso?.my_call" type="button" class="btn btn-link btn-sm p-0 align-baseline" @click="emit('identity')">Set it</button>
    </p>

    <div class="tx-msgs">
      <button v-for="(m, i) in qso?.messages ?? []" :key="i" type="button" class="btn btn-sm tx-msg"
        :class="{ queued: qso.tx_number === i + 1 && !qso.raw }" :disabled="!m || !can"
        :title="`Queue Tx${i + 1}`" @click="send('set_tx_msg', { n: i + 1 })">
        <span class="tx-n">{{ i + 1 }}</span>{{ m || "—" }}
      </button>
    </div>

    <form class="free" @submit.prevent="sendFree">
      <input v-model="free" class="form-control form-control-sm" maxlength="13" placeholder="free text (13 chars)"
        autocapitalize="characters" :disabled="!can">
      <button type="submit" class="btn btn-sm btn-outline-info" :disabled="!can || !free.trim()">Send</button>
    </form>

    <div class="ctl">
      <button type="button" class="btn btn-sm btn-outline-info" :disabled="!can" @click="send('call_cq', { slot: 'next' })">Call CQ</button>
      <button type="button" class="btn btn-sm" :class="st?.tx_enable ? 'btn-warning' : 'btn-outline-warning'" :disabled="!can && !st?.tx_enable"
        :aria-pressed="!!st?.tx_enable" @click="send('enable_tx', { on: !st?.tx_enable })">Enable TX</button>
      <button type="button" class="btn btn-sm btn-danger" @click="send('halt')">Halt</button>
      <button type="button" class="btn btn-sm btn-outline-secondary" :disabled="!qso" @click="send('abort')">Stop QSO</button>
    </div>
    <div class="ctl">
      <button type="button" class="btn btn-sm" :class="st?.hold_tx ? 'btn-secondary' : 'btn-outline-secondary'" :disabled="!qso"
        :aria-pressed="!!st?.hold_tx" @click="send('set_hold_tx', { on: !st?.hold_tx })">Hold TX</button>
      <button type="button" class="btn btn-sm" :class="st?.tone ? 'btn-danger' : 'btn-outline-secondary'" :disabled="!can && !st?.tone"
        :aria-pressed="!!st?.tone" @click="send('tone', { on: !st?.tone })">Tone</button>
      <button v-if="st?.rig_control" type="button" class="btn btn-sm btn-outline-secondary" :disabled="!can || st?.atu_tuning"
        @click="send('atu_tune')">ATU Tune</button>
    </div>
  </section>
</template>

<style scoped>
.qso { padding: 8px 10px 10px; background: var(--rf-panel); display: flex; flex-direction: column; gap: 6px; }
.qso-top { display: flex; justify-content: space-between; gap: 8px; align-items: baseline; }
.qso-status { font-size: 13px; display: flex; gap: 8px; flex-wrap: wrap; align-items: baseline; }
.qso-meta { font-size: 11px; color: var(--bs-secondary-color); white-space: nowrap; }
.tx-now { background: var(--rf-tx); color: #1d0405; font-weight: 700; font-size: 11px; padding: 1px 7px; border-radius: 999px; }
.qso-why { margin: 0; font-size: 12px; color: var(--rf-accent); }
.tx-msgs { display: grid; grid-template-columns: 1fr 1fr; gap: 4px; }
.tx-msg { text-align: left; font: 11.5px/1.3 var(--bs-font-monospace); padding: 3px 6px; border: 1px solid var(--bs-border-color);
  color: var(--bs-body-color); background: var(--bs-body-bg); white-space: nowrap; overflow: hidden; text-overflow: ellipsis; }
.tx-msg.queued { border-color: var(--rf-tx); box-shadow: inset 3px 0 0 var(--rf-tx); }
.tx-n { color: var(--bs-secondary-color); margin-right: 6px; }
.free { display: flex; gap: 6px; }
.free input { font-family: var(--bs-font-monospace); text-transform: uppercase; }
.ctl { display: flex; flex-wrap: wrap; gap: 6px; }
.ctl .btn { flex: 1 1 0; min-width: 72px; }
@media (min-width: 1200px) { .tx-msgs { grid-template-columns: 1fr; } }
</style>
