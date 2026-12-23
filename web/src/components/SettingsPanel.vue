<!-- SPDX-FileCopyrightText: 2026 John Rudolf Lewis (N0YPR) -->
<!-- SPDX-License-Identifier: GPL-3.0-or-later -->
<!-- Display settings for the waterfall, remembered per device. -->
<script setup>
defineProps({ settings: Object });
</script>

<template>
  <div class="sp">
    <label for="sp-range">Range</label>
    <input id="sp-range" v-model.number="settings.range" type="range" class="form-range" min="10" max="60" step="1">
    <output>{{ settings.range }} dB</output>
    <label for="sp-zero">Zero</label>
    <input id="sp-zero" v-model.number="settings.zero" type="range" class="form-range" min="-10" max="30" step="1">
    <output>{{ settings.zero > 0 ? "+" : "" }}{{ settings.zero }} dB</output>
    <div class="sp-row">
      <select v-model="settings.palette" class="form-select form-select-sm" aria-label="palette">
        <option value="classic">Classic</option>
        <option value="fire">Fire</option>
        <option value="gray">Gray</option>
      </select>
      <select v-model="settings.smooth" class="form-select form-select-sm" aria-label="smoothing">
        <option :value="true">Smooth</option>
        <option :value="false">Raw</option>
      </select>
      <select v-model="settings.labels" class="form-select form-select-sm" aria-label="callsign labels on the waterfall">
        <option value="none">No labels</option>
        <option value="cq">CQ labels</option>
        <option value="all">All labels</option>
      </select>
      <select v-model="settings.mode" class="form-select form-select-sm" aria-label="slot length for the waterfall">
        <option value="FT8">FT8 (15 s)</option>
        <option value="FT4">FT4 (7.5 s)</option>
      </select>
    </div>
  </div>
</template>

<style scoped>
.sp { display: grid; grid-template-columns: auto minmax(0, 1fr) auto; gap: 4px 10px; align-items: center;
  padding: 10px 12px; background: var(--rf-panel); border-bottom: 1px solid var(--bs-border-color); }
label { font-size: 12px; color: var(--bs-secondary-color); }
output { font-size: 12px; min-width: 3.5em; text-align: right; font-variant-numeric: tabular-nums; }
.sp-row { grid-column: 1 / -1; display: grid; grid-template-columns: repeat(auto-fit, minmax(110px, 1fr)); gap: 8px; }
</style>
