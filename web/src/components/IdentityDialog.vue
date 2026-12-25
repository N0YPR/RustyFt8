<!-- SPDX-FileCopyrightText: 2026 John Rudolf Lewis (N0YPR) -->
<!-- SPDX-License-Identifier: GPL-3.0-or-later -->
<!-- Own callsign and grid, set on the server (which checks and saves them). -->
<script setup>
import { onMounted, ref } from "vue";

const props = defineProps({ conn: Object });
const emit = defineEmits(["close"]);
const call = ref(""), grid = ref("");
onMounted(() => {
  const q = props.conn.state.station?.qso;
  call.value = q?.my_call ?? "";
  grid.value = q?.my_grid ?? "";
});
function save() {
  props.conn.send("set_identity", { call: call.value.trim(), grid: grid.value.trim() });
  emit("close");
}
</script>

<template>
  <div class="backdrop" @click.self="emit('close')">
    <form class="dlg" @submit.prevent="save">
      <h2>My station</h2>
      <label for="id-call">Callsign</label>
      <input id="id-call" v-model="call" class="form-control" autocapitalize="characters" autocomplete="off" placeholder="N0YPR">
      <label for="id-grid">Grid square</label>
      <input id="id-grid" v-model="grid" class="form-control" autocapitalize="characters" autocomplete="off" placeholder="DN70 or DN70lq">
      <p class="hint">Saved on the server. Not changeable mid-QSO.</p>
      <div class="row-btns">
        <button type="button" class="btn btn-outline-secondary" @click="emit('close')">Cancel</button>
        <button type="submit" class="btn btn-info">Save</button>
      </div>
    </form>
  </div>
</template>

<style scoped>
.backdrop { position: fixed; inset: 0; background: rgba(0, 0, 0, 0.55); display: grid; place-items: center; z-index: 20; padding: 16px; }
.dlg { width: min(360px, 100%); background: var(--rf-panel); border: 1px solid var(--bs-border-color); border-radius: 10px;
  padding: 16px; display: flex; flex-direction: column; gap: 6px; }
h2 { font-size: 16px; margin: 0 0 6px; }
label { font-size: 12px; color: var(--bs-secondary-color); }
input { text-transform: uppercase; font-family: var(--bs-font-monospace); }
.hint { font-size: 12px; color: var(--bs-secondary-color); margin: 4px 0 6px; }
.row-btns { display: flex; gap: 8px; justify-content: flex-end; }
</style>
