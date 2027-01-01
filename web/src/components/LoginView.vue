<!-- SPDX-FileCopyrightText: 2026 John Rudolf Lewis (N0YPR) -->
<!-- SPDX-License-Identifier: GPL-3.0-or-later -->
<!-- The password screen: log in, or on a new server choose the password (twice). -->
<script setup>
import { computed, ref } from "vue";
import { logIn } from "../lib/auth.js";

const props = defineProps({ setup: Boolean });
const emit = defineEmits(["done"]);
const password = ref("");
const again = ref("");
const error = ref("");
const busy = ref(false);
const MIN = 8;
const short = computed(() => props.setup && password.value.length > 0 && password.value.length < MIN);

async function submit() {
  error.value = "";
  if (props.setup) {
    if (password.value.length < MIN) return (error.value = `At least ${MIN} characters.`);
    if (password.value !== again.value) return (error.value = "The two passwords differ.");
  }
  busy.value = true;
  const why = await logIn(password.value, props.setup);
  busy.value = false;
  if (why) {
    error.value = why.charAt(0).toUpperCase() + why.slice(1) + ".";
    password.value = props.setup ? password.value : "";
    return;
  }
  emit("done");
}
</script>

<template>
  <main class="login">
    <form class="card" @submit.prevent="submit">
      <h1>RustyFT8</h1>
      <p v-if="setup" class="lead">
        Choose a password for this station. Anyone on the network who opens this page needs it
        to see or use the radio.
      </p>
      <p v-else class="lead">This station needs its password.</p>
      <label for="login-password">{{ setup ? "New password" : "Password" }}</label>
      <input id="login-password" v-model="password" type="password" class="form-control"
        :autocomplete="setup ? 'new-password' : 'current-password'" autofocus required>
      <small v-if="short" class="hint">At least {{ MIN }} characters.</small>
      <template v-if="setup">
        <label for="login-again">The same again</label>
        <input id="login-again" v-model="again" type="password" class="form-control" autocomplete="new-password" required>
      </template>
      <div v-if="error" class="error" role="alert">{{ error }}</div>
      <button type="submit" class="btn btn-info" :disabled="busy">{{ setup ? "Set password" : "Log in" }}</button>
    </form>
  </main>
</template>

<style scoped>
.login { min-height: 100dvh; display: flex; align-items: center; justify-content: center; padding: 16px; }
.card { width: 100%; max-width: 360px; display: flex; flex-direction: column; gap: 8px; padding: 20px;
  background: var(--rf-panel); border: 1px solid var(--bs-border-color); border-radius: 8px; }
h1 { font-size: 20px; margin: 0 0 4px; }
.lead { font-size: 13px; color: var(--bs-secondary-color); margin: 0 0 4px; }
label { font-size: 12px; color: var(--bs-secondary-color); margin-top: 4px; }
.hint { font-size: 12px; color: var(--bs-secondary-color); }
.error { font-size: 13px; color: var(--rf-tx); }
.btn { margin-top: 8px; }
</style>
