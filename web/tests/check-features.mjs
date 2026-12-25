#!/usr/bin/env node
// SPDX-FileCopyrightText: 2026 John Rudolf Lewis (N0YPR)
// SPDX-License-Identifier: GPL-3.0-or-later
//
// Keeps FEATURES.md honest: every link `[test title](tests/file.spec.js#L12)` must point at a
// test with that title on that line, and every test must be linked from somewhere.
//
//   npm run features          # check (CI runs this)
//   npm run features -- --fix # rewrite the line numbers after tests have moved

import { readFileSync, readdirSync, writeFileSync } from "node:fs";
import { dirname, join } from "node:path";
import { fileURLToPath } from "node:url";

const web = join(dirname(fileURLToPath(import.meta.url)), "..");
const doc = join(web, "FEATURES.md");
const fix = process.argv.includes("--fix");

// Every test, by file and title: its line.
const tests = new Map();
for (const f of readdirSync(join(web, "tests")).filter((f) => f.endsWith(".spec.js"))) {
  readFileSync(join(web, "tests", f), "utf8").split("\n").forEach((line, i) => {
    const m = line.match(/^\s*test\(\s*"((?:[^"\\]|\\.)*)"/);
    if (m) tests.set(`tests/${f}|${m[1]}`, i + 1);
  });
}

const problems = [];
const linked = new Set();
const text = readFileSync(doc, "utf8").replace(/\[([^\]]+)\]\((tests\/[^)#]+\.spec\.js)(?:#L(\d+))?\)/g, (all, title, file, line) => {
  const key = `${file}|${title}`;
  const at = tests.get(key);
  if (!at) {
    problems.push(`FEATURES.md links "${title}" in ${file}, but there is no such test`);
    return all;
  }
  linked.add(key);
  if (String(at) !== line) {
    if (!fix) problems.push(`FEATURES.md: "${title}" is at ${file}:${at}, not line ${line ?? "(none)"}`);
    return `[${title}](${file}#L${at})`;
  }
  return all;
});
for (const [key, line] of tests) {
  if (!linked.has(key)) {
    const [file, title] = key.split("|");
    problems.push(`${file}:${line} "${title}" is not linked from FEATURES.md`);
  }
}

if (fix) writeFileSync(doc, text);
const left = problems.filter((p) => !fix || !p.includes("not line"));
if (left.length) {
  console.error(left.join("\n"));
  console.error(fix ? "" : "\n(line numbers only? run: npm run features -- --fix)");
  process.exit(1);
}
console.log(`FEATURES.md: ${linked.size} tests linked${fix ? ", line numbers updated" : ""}`);
