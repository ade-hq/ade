import { spawnSync } from "node:child_process";
import { readFileSync, writeFileSync } from "node:fs";

const core = "crates/ade-core/src";
const fixtures = "ipc/control/tests/account_plan/standing/limit_move/cut_turn";
const testModule = fixtures.replaceAll("/", "::");
const payer = "a_key_or_unverified_codex_payer_cannot_take_a_cut_turn";

const edits = [
  [
    "accounts/moves.rs",
    "self.route_stands(row, cwd, env, whose, codex)?;",
    `self.route_stands(row, cwd, env, whose, codex)?;
        #[cfg(test)]
        if row.account.client == AccountClient::Codex
            && std::env::var_os("ADE_744_SKIP_LIVE_CODEX_PAYER").is_some()
        {
            return Ok(());
        }`,
  ],
  [
    `${fixtures}.rs`,
    'for payer in ["apiKey", ANOTHER_PROVIDER] {',
    `for payer in ["apiKey", ANOTHER_PROVIDER] {
        if std::env::var("ADE_744_SKIP_LIVE_CODEX_PAYER")
            .is_ok_and(|chosen| chosen != payer) {
            continue;
        }`,
  ],
].map(([file, before, after]) => {
  const path = `${core}/${file}`;
  const original = readFileSync(path, "utf8");
  if (original.split(before).length !== 2)
    throw new Error(`Expected one comparison anchor in ${file}`);
  return { path, original, changed: original.replace(before, after) };
});

const failures = [];
function run(round, test, env = {}, expected) {
  const name = `${testModule}::${test}`;
  const result = spawnSync(
    "cargo",
    [
      "test",
      "--locked",
      "-p",
      "ade-core",
      "--features",
      "sandbox",
      "--lib",
      name,
      "--",
      "--exact",
      "--nocapture",
    ],
    {
      encoding: "utf8",
      maxBuffer: 16 * 1024 * 1024,
      env: { ...process.env, ...env },
    },
  );
  const output = (result.stdout ?? "") + (result.stderr ?? "");
  const verified = expected
    ? result.status === 101 &&
      output.includes(`test ${name}`) &&
      output.includes("1 failed") &&
      output.includes(expected)
    : result.status === 0 && output.includes(`test ${name} ... ok`);
  const label = `Round ${round}: ${test} (${expected ? "control" : "product"})`;
  if (result.error || !verified) {
    console.error(output);
    failures.push(new Error(label, { cause: result.error }));
    return;
  }
  console.log(`${label}: ${expected ?? "passed"}`);
  if (expected) console.log(output);
}

if (process.argv.includes("--check-anchors")) {
  console.log(`Found all ${edits.length} comparison anchors.`);
} else {
  if (process.env.GITHUB_ACTIONS !== "true")
    throw new Error("These fixture runs belong on hosted CI.");
  for (let round = 1; round <= 3; round += 1) run(round, payer);
  try {
    for (const { path, changed } of edits) writeFileSync(path, changed);
    for (let round = 1; round <= 3; round += 1) {
      for (const answer of ["apiKey", "another provider"]) {
        run(
          round,
          payer,
          { ADE_744_SKIP_LIVE_CODEX_PAYER: answer },
          `Codex started without a verified subscription: ${answer}`,
        );
      }
    }
  } finally {
    for (const { path, original } of edits) writeFileSync(path, original);
  }
  if (failures.length)
    throw new AggregateError(failures, "Fixture comparisons failed");
}
