<!-- SPDX-FileCopyrightText: 2026 John Rudolf Lewis (N0YPR) -->
<!-- SPDX-License-Identifier: GPL-3.0-or-later -->
<!-- The password screen until this browser is logged in, then the station. When the session
     ends (logged out, or the password changed elsewhere) the connection notices, and the
     password screen comes back. -->
<script setup>
import { onMounted, onUnmounted, ref } from "vue";
import App from "./App.vue";
import LoginView from "./components/LoginView.vue";
import { authState, logOut } from "./lib/auth.js";

const state = ref("checking");
const check = async () => { state.value = await authState(); };
const lost = () => check();
onMounted(() => {
  check();
  window.addEventListener("rustyft8-auth", lost);
});
onUnmounted(() => window.removeEventListener("rustyft8-auth", lost));

async function logout() {
  await logOut();
  state.value = "login";
}
</script>

<template>
  <App v-if="state === 'ok' || state === 'open'" :logout="state === 'ok' ? logout : null" />
  <LoginView v-else-if="state === 'login' || state === 'setup'" :key="state" :setup="state === 'setup'" @done="check" />
</template>
