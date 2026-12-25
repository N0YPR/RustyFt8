<!-- SPDX-FileCopyrightText: 2026 John Rudolf Lewis (N0YPR) -->
<!-- SPDX-License-Identifier: GPL-3.0-or-later -->
<!-- Brief notices: errors from the server, and QSOs logged. -->
<script setup>
defineProps({ notices: Array });
</script>

<template>
  <div class="notices" aria-live="polite">
    <div v-for="n in notices" :key="n.id" class="notice" :class="n.kind">{{ n.text }}</div>
  </div>
</template>

<style scoped>
.notices { position: fixed; left: 50%; bottom: calc(70px + env(safe-area-inset-bottom)); transform: translateX(-50%);
  display: flex; flex-direction: column; gap: 6px; z-index: 30; width: min(92vw, 460px); pointer-events: none; }
.notice { padding: 8px 12px; border-radius: 8px; font-size: 13px; box-shadow: 0 2px 10px rgba(0, 0, 0, 0.5); }
.notice.error { background: #3a1214; border: 1px solid var(--rf-tx); color: #ffd6d7; }
.notice.logged { background: #0f2e1b; border: 1px solid var(--rf-rx); color: #c9f5d8; }
</style>
