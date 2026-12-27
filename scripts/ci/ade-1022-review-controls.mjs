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

if (process.argv[2] === "review") {
  replace(
    plan,
    `request.purpose == pick::Purpose::Start
                || (client == AccountClient::Codex
                    && matches!(&request.intent, pick::Intent::Successor(_)))`,
    "request.purpose == pick::Purpose::Start",
  );
  replace(
    moves,
    `let client = row.account.client;
            Some(self.platform.paths.home().join(client.plain_home()))`,
    'Some(self.platform.paths.home().join(".claude"))',
  );
  replace(
    billing,
    `.is_some_and(|config| config.contains_key("sqlite_home"))
        {
            // This file may choose a different database from the account's settings.
            return Err(NoPlan::Unproven);
        }`,
    `.is_some_and(|_| false) {
            return Err(NoPlan::Unproven);
        }`,
  );
  replace(
    moves,
    `let Ok(store) = self.codex_resume_store(row, true) else {
            return Some(PaidElsewhere::unnamed());
        };`,
    "let store = self.codex_resume_store(row, true).ok()?;",
  );
  replace(
    billing,
    '.any(|key| config.contains_key(*key))\n        || config\n            .get("sqlite_home")',
    `.any(|key| config.contains_key(*key) && (*key != "profile" || !config.contains_key("sqlite_home")))
        || config
            .get("sqlite_home")`,
  );
  replace(
    billing,
    "(resume_codex_provider(service, home, cwd, env, (id, store))? == Some(true))",
    "resume_codex_provider(service, home, cwd, env, (id, store))?.is_some()",
  );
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
} else if (process.argv[2] === "unreadable") {
  replace(
    billing,
    `config
        .map(Some)
        .ok_or_else(|| in_file(Kind::Unreadable, &path))`,
    `if file == ".codex/config.toml" && config.is_none() {
        return Ok(None);
    }
    config
        .map(Some)
        .ok_or_else(|| in_file(Kind::Unreadable, &path))`,
  );
} else {
  throw new Error("Unknown Codex review control");
}
