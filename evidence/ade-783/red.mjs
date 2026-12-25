import { spawnSync } from "node:child_process";
import { mkdirSync, readFileSync, writeFileSync } from "node:fs";
import { join, resolve } from "node:path";

const mode = process.argv[2];
if (mode !== "rust" && mode !== "browser")
  throw Error("Choose rust or browser");
const product = resolve("product");
const patches = resolve("evidence/ade-783/patches");
const logs = resolve("receipts");
const summary = process.env.GITHUB_STEP_SUMMARY;
mkdirSync(logs, { recursive: true });

const store = "crates/ade-core/src/store/claude.rs";
const database = "crates/ade-core/src/store/database.rs";
const spend = "crates/ade-core/src/usage/spend/tests.rs";
const ui = "ui/e2e/usage.spec.ts";
const locate =
  "opencode_usage_locates_only_answers_on_the_model_named_by_the_launch";
const accountless =
  "an_opencode_local_launch_collects_usage_without_an_account";
const legacy =
  "a_populated_v36_store_keeps_usage_with_unknown_execution_location";
const totals =
  "confirmed_local_usage_stays_out_of_price_totals_and_the_account_matrix";
const localPage = "puts local usage beside the priced rows";
const paidPage = "keeps the existing priced view when there is no local usage";

// Each patch is applied once. The other patches in a round target independent
// cases. Each case runs in its own process and must fail at its named assertion.
const rust = [
  [
    [
      "legacy-null",
      legacy,
      database,
      'profile_rows(&store.connection, "SELECT local_engine FROM usage_buckets")',
      -1,
    ],
    [
      "unknown-location",
      locate,
      store,
      "assert_eq!(unknown.local_engine, None);",
    ],
    [
      "spend-total",
      totals,
      spend,
      "assert_eq!(spend.total.counted_tokens, 16);",
    ],
  ],
  [
    [
      "launch-evidence",
      locate,
      store,
      'assert_eq!(local.local_engine.as_deref(), Some("Ollama Fork"));',
    ],
    [
      "accountless",
      accountless,
      store,
      "store.generation_usage(TERMINAL, Some(1)).unwrap(),",
      -1,
    ],
    ["model-total", totals, spend, "assert_eq!(models.models.len(), 1);"],
  ],
  [
    ["changed-model", locate, store, "assert_eq!(changed.local_engine, None);"],
    ["matrix-total", totals, spend, "assert_eq!(matrix.columns.len(), 1);"],
  ],
  [
    [
      "open-engine",
      locate,
      store,
      'assert_eq!(local.local_engine.as_deref(), Some("Ollama Fork"));',
    ],
    [
      "price-field",
      totals,
      spend,
      'assert!(local_wire.get("equivalent").is_none());',
    ],
  ],
  [["account-charge", locate, store, "assert_eq!(local.account_id, None);"]],
];
const browser = [
  [
    [
      "local-page",
      localPage,
      ui,
      'await expect(local).toContainText("Ollama Fork");',
    ],
  ],
  [
    [
      "paid-page",
      paidPage,
      ui,
      'await expect(page.locator("[data-local-usage]")).toHaveCount(0);',
    ],
  ],
];
const rounds = mode === "rust" ? rust : browser;

function run(label, command, args) {
  const result = spawnSync(command, args, {
    cwd: product,
    encoding: "utf8",
    maxBuffer: 32 * 1024 * 1024,
    env: { ...process.env, CARGO_TERM_COLOR: "never", FORCE_COLOR: "0" },
  });
  if (result.error) throw result.error;
  const output = result.stdout + result.stderr;
  writeFileSync(join(logs, label + ".log"), output);
  return { status: result.status, output };
}

function requireStep(label, command, args) {
  const result = run(label, command, args);
  if (result.status !== 0) {
    console.error(result.output);
    throw Error(label + " stopped with exit " + result.status);
  }
}

function check(name, test, ...expected) {
  const args =
    mode === "rust"
      ? [
          "test",
          "--locked",
          "-p",
          "ade-core",
          "--features",
          "sandbox",
          "--lib",
          test,
          "--",
          "--nocapture",
        ]
      : [
          "run",
          "e2e:browser",
          "--project=chromium",
          "--workers=1",
          "--reporter=list",
          "--grep",
          test,
          ui,
        ];
  const { status, output } = run(name, mode === "rust" ? "cargo" : "bun", args);
  if (expected.length === 0) {
    if (status === 0 && /(?:1 passed|1 pass\b)/.test(output)) {
      console.log("BASELINE OK " + test);
      return true;
    }
    console.error(output);
    throw Error("Clean candidate did not pass " + test);
  }
  const [file, needle, offset = 0] = expected;
  const lines = readFileSync(join(product, file), "utf8").split("\n");
  const start = lines.findIndex((line) => line.includes(test));
  const at = lines.findIndex(
    (line, index) => index > start && line.includes(needle),
  );
  if (start < 0 || at < 0)
    throw Error("Cannot locate intended assertion for " + name);
  const anchor = file + ":" + String(at + offset + 1) + ":";
  const location = output.split("\n").find((line) => line.includes(anchor));
  const failed = mode === "rust" ? /1 failed\b/ : /1 failed/;
  if (status !== 0 && status !== null && failed.test(output) && location) {
    console.log("EXPECTED RED " + name + " " + test + " " + location.trim());
    return true;
  }
  console.error(
    "PROBE INCONCLUSIVE " + name + " expected " + anchor + "\n" + output,
  );
  return false;
}

const cases = new Set(rounds.flat().map(([, test]) => test));
if (mode === "browser") requireStep("baseline-build", "bun", ["run", "build"]);
for (const test of cases) check("baseline-" + test.replaceAll(" ", "-"), test);

const evidence = [];
for (const [index, round] of rounds.entries()) {
  const files = round.map(([name]) => join(patches, name + ".patch"));
  const label = String(index + 1);
  requireStep("apply-" + label, "git", ["apply", "--", ...files]);
  try {
    if (mode === "browser")
      requireStep("broken-build-" + label, "bun", ["run", "build"]);
    for (const [name, test, ...expected] of round) {
      evidence.push([name, check(name, test, ...expected)]);
    }
  } finally {
    requireStep("restore-" + label, "git", [
      "apply",
      "--reverse",
      "--",
      ...files,
    ]);
  }
}
const report = evidence
  .map(
    ([name, red]) =>
      "- " +
      name +
      " " +
      (red ? "reached its expected failing assertion" : "inconclusive"),
  )
  .join("\n");
if (summary)
  writeFileSync(summary, "## ADE-783 deliberate breaks\n\n" + report + "\n", {
    flag: "a",
  });
if (evidence.some(([, red]) => !red))
  throw Error("One or more breaks missed the intended assertion");
console.error(
  "All " +
    evidence.length +
    " deliberate breaks reached their intended failing assertions.",
);
process.exitCode = 1;
