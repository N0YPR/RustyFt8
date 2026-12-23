<!-- SPDX-FileCopyrightText: 2026 John Rudolf Lewis (N0YPR) -->
<!-- SPDX-License-Identifier: GPL-3.0-or-later -->
<!-- Space reserved for the QSO: the station being worked, the six messages, Enable Tx / Halt.
     Filled in once the QSO engine is connected to the websocket. -->
<template>
  <section class="qso">
    <h2>QSO</h2>
    <div class="qso-empty">
      No QSO in progress. The QSO engine will show the station you are working and the messages to send here.
    </div>
  </section>
</template>

<style scoped>
.qso { padding: 8px 10px 10px; background: var(--rf-panel); }
h2 { margin: 0 0 6px; font-size: 11px; font-weight: 600; color: var(--bs-secondary-color); }
.qso-empty { border: 1px dashed var(--bs-border-color); border-radius: 8px; padding: 12px; font-size: 12.5px;
  text-align: center; color: var(--bs-secondary-color); }
</style>
