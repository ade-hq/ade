#!/usr/bin/env bash
set -euo pipefail

if [[ $1 == generic ]]; then
  node --input-type=module <<'JS'
import { readFileSync, writeFileSync } from "node:fs";
const path = "crates/ade-core/src/pty/lifecycle/roles/recovery.rs";
const original = readFileSync(path, "utf8").replaceAll("\r\n", "\n");
const branch = "let charges = if billing_refused && free.is_none() {";
if (original.split(branch).length !== 2) throw Error("Expected exactly one charge refusal branch");
writeFileSync(path, original.replace(branch, "let charges = if false {"));
JS
fi

case_name=ipc::control::tests::account_plan::adopted_codex_recovery::a_refused_adopted_resume_tells_why_its_metered_successor_cannot_start
cargo test --locked -p ade-core --features "$FEATURES" --lib "$case_name" -- --exact --nocapture
