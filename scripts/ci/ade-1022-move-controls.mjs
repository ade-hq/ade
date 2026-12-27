import { readFileSync, writeFileSync } from "node:fs";

const billing = "crates/ade-core/src/accounts/billing_route.rs";
const moves = "crates/ade-core/src/accounts/moves.rs";
const plan = "crates/ade-core/src/pty/lifecycle/managed_plan.rs";

function replace(path, from, to) {
  const source = readFileSync(path, "utf8");
  if (source.split(from).length !== 2) {
    throw new Error(`Expected a single control site in ${path}: ${from}`);
  }
  if (!process.argv.includes("--check")) {
    writeFileSync(path, source.replace(from, to));
  }
}

if (process.argv[2] === "handover") {
  replace(
    plan,
    `request.purpose == pick::Purpose::Start
                || (client == AccountClient::Codex
                    && matches!(&request.intent, pick::Intent::Successor(_)))`,
    "request.purpose == pick::Purpose::Start",
  );
} else if (process.argv[2] === "move") {
  replace(
    moves,
    `&& (self.codex_sqlite(row)?.is_none()
                || !super::billing_route::codex_uses_shared_store(self, row.canonical.as_path()))`,
    "&& self.codex_sqlite(row)?.is_none()",
  );
  replace(
    billing,
    `&mut names,
        !matches!(codex, CodexBilling::Move { .. }),`,
    "&mut names, true,",
  );
} else {
  throw new Error("Unknown Codex review control");
}
