<!-- SPDX-FileCopyrightText: 2026 John Rudolf Lewis (N0YPR) -->
<!-- SPDX-License-Identifier: GPL-3.0-or-later -->
<!-- What the globe shows, remembered per device. The legend's buttons switch the same settings. -->
<script setup>
import { KINDS } from "../lib/globe.js";

defineProps({ settings: Object });
const SHOW = [
  { key: "globeQso", kind: "qso", hint: "worked this session" },
  { key: "globeRx", kind: "rx", hint: "we decoded them" },
  { key: "globeTx", kind: "tx", hint: "PSKReporter: they decoded us" },
  { key: "globeBoth", kind: "both", hint: "both ways" },
];
</script>

<template>
  <div class="gs" role="group" aria-label="globe settings">
    <label v-for="s in SHOW" :key="s.key" class="form-check-label">
      <input v-model="settings[s.key]" type="checkbox" class="form-check-input">
      <i :style="{ background: `rgb(${KINDS[s.kind].rgb})` }"></i>{{ KINDS[s.kind].label }}
      <span class="hint">{{ s.hint }}</span>
    </label>
    <select v-model="settings.globeHeard" class="form-select form-select-sm" aria-label="stations we hear">
      <option value="all">All decodes</option>
      <option value="cq">Only CQs</option>
    </select>
  </div>
</template>

<style scoped>
.gs { display: flex; flex-wrap: wrap; align-items: center; gap: 6px 16px; padding: 10px 12px; background: var(--rf-panel);
  border-bottom: 1px solid var(--bs-border-color); font-size: 13px; }
label { display: flex; align-items: center; gap: 6px; cursor: pointer; }
input { margin: 0; }
i { display: inline-block; width: 9px; height: 9px; border-radius: 50%; }
.hint { color: var(--bs-secondary-color); font-size: 11.5px; }
select { width: auto; }
@media (max-width: 479.98px) { .hint { display: none; } }
</style>
