import assert from "node:assert/strict";
import test from "node:test";
import {
  existsSync,
  mkdirSync,
  mkdtempSync,
  readFileSync,
  rmSync,
  writeFileSync,
} from "node:fs";
import { spawnSync } from "node:child_process";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { parse } from "yaml";
import { chooseLane, diagnosticJobs, gateJobPlan } from "../lane.mjs";
import {
  browserShards,
  receiptName,
  shardNumbers,
} from "../browser-shards.mjs";
import { requireGateResults } from "../gate-results.mjs";

const workflow = parse(
  readFileSync(
    new URL("../../../.github/workflows/gate.yml", import.meta.url),
    "utf8",
  ),
);
const fullRef = "refs/heads/full/queue-1/worker/task";
const browser = ["browser-webkit", "browser-chromium"];
const desktop = ["desktop-smoke", "desktop-core", "desktop-macos"];
const full = diagnosticJobs.filter((job) => job !== "cross");
const core = ["crates/ade-core/src/lib.rs"];
const ui = ["ui/e2e/projects.spec.ts"];
const docs = ["docs/product.md"];
const without = (jobs, ...removed) =>
  jobs.filter((job) => !removed.includes(job));

function planFor(paths, ref = fullRef, event = "push", green = "") {
  const context = { ref, event };
  const lane = chooseLane(context, {
    greenRun: () => green,
    mainChanges: () => paths,
    workChanges: () => paths,
    labels: () => [],
  });
  return { ...lane, plan: gateJobPlan(context, lane) };
}

function resultsFor({ plan }) {
  return {
    plan: "success",
    ...Object.fromEntries(
      diagnosticJobs.map((job) => [
        job,
        plan.skipped[job] ? "skipped" : "success",
      ]),
    ),
  };
}

for (const [description, paths, expected, ref, event] of [
  ["standalone UI specs", ui, without(full, ...desktop, "phone")],
  ["shared UI source", ["ui/src/main.tsx"], full],
  ["core-only", core, without(full, ...browser)],
  [
    "core fixtures used in a browser",
    ["crates/ade-core/tests/fixtures/reply.json"],
    full,
  ],
  ["docs-only", docs, ["history-and-dependencies"]],
  ["control contract used by Rust tests", ["docs/contracts/control.md"], full],
  ["tasks contract used by Rust tests", ["docs/contracts/tasks.md"], full],
  ["workflow-only", [".github/workflows/gate.yml"], full],
  ["unknown path", ["new-area/unknown.txt", ...ui], full],
  ["unavailable or empty diff", [], full],
  ["UI and core combined", [...ui, ...core], full],
  ["main product push", core, full, "refs/heads/main"],
  ["integration ref", core, full, "refs/heads/full/queue-2/worker/int-ade-b16"],
  ["nightly", [], full, "refs/heads/main", "schedule"],
]) {
  test(description, () => {
    const plan = planFor(paths, ref, event);
    const results = resultsFor(plan);
    assert.deepEqual(
      diagnosticJobs.filter((job) => results[job] === "success"),
      expected,
    );
    requireGateResults({ ...plan, combinedCross: "success" }, results);
  });
}

test("a planned job must pass and the combined cross checks must run", () => {
  const plan = { ...planFor(core), combinedCross: "success" };
  const results = resultsFor(plan);
  for (const job of ["phone", "unit"])
    for (const result of [undefined, "skipped", "failure", "cancelled"])
      assert.throws(() =>
        requireGateResults(plan, { ...results, [job]: result }),
      );
  assert.throws(() =>
    requireGateResults({ ...plan, plan: undefined }, results),
  );
  assert.throws(() =>
    requireGateResults({ ...plan, combinedCross: "skipped" }, results),
  );
});

// The real aggregate on a full plan in which every job passed: only the result
// of desktop-macos changes. It is set by name here, not read from
// diagnosticJobs, so the aggregate must know the job for these to pass.
const fullPlan = {
  ...planFor(["ui/src/main.tsx"]),
  combinedCross: "success",
};
const otherResults = resultsFor(fullPlan);
delete otherResults["desktop-macos"];

for (const [description, changed, got] of [
  ["failed", { "desktop-macos": "failure" }, "failure"],
  ["was skipped", { "desktop-macos": "skipped" }, "skipped"],
  ["was cancelled", { "desktop-macos": "cancelled" }, "cancelled"],
  ["has no result", {}, "missing"],
]) {
  test(`a planned desktop-macos that ${description} fails the gate`, () => {
    assert.throws(
      () => requireGateResults(fullPlan, { ...otherResults, ...changed }),
      { message: `desktop-macos: expected success, got ${got}` },
    );
  });
}

test("a planned desktop-macos that passed leaves the gate green", () => {
  requireGateResults(fullPlan, {
    ...otherResults,
    "desktop-macos": "success",
  });
});

test("a desktop-macos skipped with the desktop jobs leaves the gate green", () => {
  const plan = { ...planFor(ui), combinedCross: "success" };
  for (const job of desktop) assert.ok(plan.plan.skipped[job]);
  requireGateResults(plan, {
    ...resultsFor(plan),
    "desktop-macos": "skipped",
  });
});

// Set by name, like desktop-macos above.
for (const job of [
  "native",
  "native-macos",
  "native-macos-control",
  "native-macos-loopback",
  "native-macos-loopback-rest",
  "native-windows-core-library",
  "native-windows-core-accounts",
  "native-windows-loopback",
  "native-windows-loopback-standing",
  "native-windows-loopback-other",
  "native-macos-loopback-targets",
  "windows-unit-tests",
]) {
  for (const got of ["failure", "skipped", "cancelled", "missing"]) {
    test(`a full gate with ${job} ${got} is red`, () => {
      const results = resultsFor(fullPlan);
      if (got === "missing") delete results[job];
      else results[job] = got;
      assert.throws(() => requireGateResults(fullPlan, results), {
        message: `${job}: expected success, got ${got}`,
      });
    });
  }

  test(`no full plan skips ${job}, with a reused quick run either`, () => {
    for (const paths of [ui, core, ["ui/src/main.tsx"], []])
      for (const quickRun of ["", "123"]) {
        const { skipped } = gateJobPlan(
          { event: "push", ref: fullRef },
          { lane: "full", paths, quickRun },
        );
        assert.equal(Boolean(skipped.unit), quickRun !== "");
        assert.equal(skipped[job], undefined);
      }
  });
}

test("no prerequisites can be omitted from the aggregate", () => {
  assert.deepEqual(workflow.jobs.gate.needs, ["plan", ...diagnosticJobs]);
});

// The aggregate sees both browsers as one result, and a row that is gone would
// leave that result green.
test("the phone suite has two distinct parts per browser", () => {
  const { strategy, steps } = workflow.jobs.phone;
  assert.equal(strategy["fail-fast"], false);
  assert.deepEqual(
    strategy.matrix.include.map(({ engine, part }) => [engine, part]),
    [
      ["chromium", 1],
      ["chromium", 2],
      ["webkit", 1],
      ["webkit", 2],
    ],
  );
  const suite = steps.find(({ run }) => run?.includes("bun run e2e:phone"));
  assert.equal(suite.env.PHONE_ENGINE, "${{ matrix.engine }}");
  assert.equal(suite.env.PHONE_PART, "${{ matrix.part }}");
  assert.match(
    suite.run,
    /^bun run e2e:phone "\$PHONE_ENGINE" "\$PHONE_PART"$/m,
  );
});

test("branch gates use four queues and main has a separate group", () => {
  assert.equal(workflow.concurrency.queue, "max");
  assert.equal(workflow.concurrency["cancel-in-progress"], undefined);
  for (const queue of [1, 2, 3]) {
    assert.ok(
      workflow.concurrency.group.includes(
        `startsWith(github.ref, 'refs/heads/full/queue-${queue}/') && 'ade-full-gates-${queue}'`,
      ),
    );
  }
  // The night run, by schedule or by hand, and only group runs in queue 0.
  assert.match(
    workflow.concurrency.group,
    /^\$\{\{ \(github\.event_name == 'schedule' \|\| inputs\.night\) && 'ade-night' \|\|[^]*\|\|\s+github\.event_name == 'push' && startsWith\(github\.ref, 'refs\/heads\/full\/'\) && 'ade-full-gates-0' \|\|/,
  );
  assert.ok(
    workflow.concurrency.group.includes(
      "format('ade-gate-{0}-{1}-{2}', github.event_name, github.ref",
    ),
  );
});

test("the aggregate requires the run ID when Linux unit checks were reused", () => {
  const selected = planFor(core);
  const plan = gateJobPlan(
    { event: "push", ref: fullRef },
    { ...selected, quickRun: "80" },
  );
  const results = resultsFor({ plan });
  requireGateResults({ ...selected, plan, combinedCross: "success" }, results);
  assert.throws(() =>
    requireGateResults(
      {
        ...selected,
        plan: { ...plan, quickRun: "" },
        combinedCross: "success",
      },
      results,
    ),
  );
});

test("a prior exact-head run is evidenced by its run ID", () => {
  const green = planFor(core, "refs/heads/main", "push", "123");
  const results = resultsFor(green);
  requireGateResults({ ...green, greenRun: green.green }, results);
  assert.throws(() => requireGateResults(green, results));
});

test("a grant contract is product input on work and main pushes", () => {
  const paths = ["docs/contracts/control.md", ...docs];
  assert.equal(planFor(paths, "refs/heads/worker/task").lane, "quick");
  assert.equal(planFor(paths, "refs/heads/main").lane, "full");
});

test("a browser suite that was planned fails on missing selections", () => {
  const verifier = new URL("../browser-shards.mjs", import.meta.url);
  for (const [paths, status] of [
    [core, 0],
    [ui, 1],
  ]) {
    const { plan } = planFor(paths);
    const result = spawnSync(
      process.execPath,
      [verifier.pathname, "missing-browser-selections"],
      { env: { ...process.env, GATE_JOB_PLAN: JSON.stringify(plan) } },
    );
    assert.equal(result.status, status);
  }
});

// The receipts of a full run: every runner found the same twelve tests, and
// each took its share of them in order.
const testIds = "abcdefghijkl".split("");
function fullReceipts() {
  return Object.fromEntries(
    Object.entries(browserShards).flatMap(([engine, total]) =>
      Array.from({ length: total }, (_, index) => [
        receiptName(engine, index + 1),
        {
          baseline: testIds,
          selected: testIds.filter((_, at) => at % total === index),
        },
      ]),
    ),
  );
}

function verifyReceipts(receipts, paths = ui) {
  const directory = mkdtempSync(join(tmpdir(), "ade-receipts-"));
  try {
    for (const [name, receipt] of Object.entries(receipts)) {
      mkdirSync(join(directory, name));
      writeFileSync(
        join(directory, name, "browser-selection.json"),
        JSON.stringify(receipt),
      );
    }
    const { plan } = planFor(paths);
    return spawnSync(
      process.execPath,
      [new URL("../browser-shards.mjs", import.meta.url).pathname, directory],
      {
        encoding: "utf8",
        env: { ...process.env, GATE_JOB_PLAN: JSON.stringify(plan) },
      },
    );
  } finally {
    rmSync(directory, { recursive: true });
  }
}

test("eight WebKit and seven Chromium receipts with every test once pass", () => {
  assert.equal(browserShards.webkit, 8);
  assert.equal(browserShards.chromium, 7);
  assert.deepEqual(Object.keys(fullReceipts()), [
    ...shardNumbers("webkit").map(
      (shard) =>
        `ade-shard-selection-webkit-${shard}-of-${browserShards.webkit}`,
    ),
    ...shardNumbers("chromium").map(
      (shard) =>
        `ade-shard-selection-chromium-${shard}-of-${browserShards.chromium}`,
    ),
  ]);
  const { status, stdout, stderr } = verifyReceipts(fullReceipts());
  assert.equal(status, 0, stderr);
  assert.equal(
    stdout,
    `webkit: 12 test IDs across ${browserShards.webkit} shards\nchromium: 12 test IDs across ${browserShards.chromium} shards\n`,
  );
});

const firstWebkit = receiptName("webkit", 1);
const lastWebkit = receiptName("webkit", browserShards.webkit);
const firstChromium = receiptName("chromium", 1);
const lastChromium = receiptName("chromium", browserShards.chromium);
const extraChromium = receiptName("chromium", browserShards.chromium + 1);
for (const [description, change, message] of [
  [
    "a missing last WebKit receipt",
    (receipts) => delete receipts[lastWebkit],
    `Missing browser receipts: ${lastWebkit}`,
  ],
  [
    // Its tests are all in the other shards, so only the count is wrong.
    "a missing last WebKit receipt whose tests ran elsewhere",
    (receipts) => {
      const third = receipts[receiptName("webkit", 3)];
      const { selected } = receipts[lastWebkit];
      third.selected = [...third.selected, ...selected].sort();
      delete receipts[lastWebkit];
    },
    `Missing browser receipts: ${lastWebkit}`,
  ],
  [
    "a missing last Chromium receipt",
    (receipts) => delete receipts[lastChromium],
    `Missing browser receipts: ${lastChromium}`,
  ],
  [
    "a missing last Chromium receipt whose tests ran elsewhere",
    (receipts) => {
      const first = receipts[firstChromium];
      const { selected } = receipts[lastChromium];
      first.selected = [...first.selected, ...selected].sort();
      delete receipts[lastChromium];
    },
    `Missing browser receipts: ${lastChromium}`,
  ],
  [
    "a test in no Chromium shard",
    (receipts) => {
      const first = receipts[firstChromium];
      first.selected = first.selected.filter((id) => id !== "a");
    },
    "Missing test IDs: a",
  ],
  [
    "an extra Chromium receipt",
    (receipts) => {
      receipts[extraChromium] = receipts[firstChromium];
    },
    `Unexpected browser receipts: ${extraChromium}`,
  ],
  [
    "a receipt with the wrong total",
    (receipts) => {
      receipts[
        `ade-shard-selection-webkit-${browserShards.webkit}-of-${browserShards.webkit - 1}`
      ] = receipts[lastWebkit];
      delete receipts[lastWebkit];
    },
    `Missing browser receipts: ${lastWebkit}`,
  ],
  [
    "a test in two WebKit shards",
    (receipts) => {
      receipts[lastWebkit].selected = ["c", ...receipts[lastWebkit].selected];
    },
    "Duplicate test ID c",
  ],
  [
    "a test in no WebKit shard",
    (receipts) => {
      receipts[firstWebkit].selected = receipts[firstWebkit].selected.filter(
        (id) => id !== "a",
      );
    },
    "Missing test IDs: a",
  ],
  [
    "an empty last WebKit shard",
    (receipts) => {
      receipts[lastWebkit].selected = [];
    },
    "Empty browser shard",
  ],
  [
    "a last WebKit runner that found another list",
    (receipts) => {
      receipts[lastWebkit].baseline = testIds.toReversed();
    },
    "The runners discovered different unsharded test lists",
  ],
  [
    "a WebKit shard in another order",
    (receipts) => {
      receipts[firstWebkit].selected.reverse();
    },
    "Browser shard changed test order",
  ],
]) {
  test(`${description} fails the gate`, () => {
    const receipts = fullReceipts();
    change(receipts);
    const { status, stderr } = verifyReceipts(receipts);
    assert.equal(status, 1);
    assert.ok(stderr.includes(`Error: ${message}\n`), stderr);
  });
}

// lane.mjs as the plan job runs it for a manual run.
function manualRun(job, shard) {
  const { status, stdout, stderr } = spawnSync(
    process.execPath,
    [new URL("../lane.mjs", import.meta.url).pathname],
    {
      encoding: "utf8",
      env: {
        ...process.env,
        EVENT: "workflow_dispatch",
        GITHUB_REF: "refs/heads/worker/task",
        DIAGNOSTIC_JOB: job,
        DIAGNOSTIC_SHARD: shard,
      },
    },
  );
  const outputs = Object.fromEntries(
    stdout
      .split("\n")
      .filter(Boolean)
      .map((line) => [
        line.slice(0, line.indexOf("=")),
        line.slice(line.indexOf("=") + 1),
      ]),
  );
  return { status, outputs, stderr };
}

test("a manual run refuses a shard that its job does not have", () => {
  for (const [job, shard, message] of [
    [
      "phone",
      "2",
      "Shard 2 does not fit job phone: only browser-webkit and browser-chromium have shards",
    ],
    [
      "browser-chromium",
      String(browserShards.chromium + 1),
      `Shard ${browserShards.chromium + 1} does not fit job browser-chromium: it has shards 1 to ${browserShards.chromium}`,
    ],
    [
      "browser-webkit",
      String(browserShards.webkit + 1),
      `Shard ${browserShards.webkit + 1} does not fit job browser-webkit: it has shards 1 to ${browserShards.webkit}`,
    ],
  ]) {
    const { status, outputs, stderr } = manualRun(job, shard);
    assert.equal(status, 1, `${job} ${shard}`);
    assert.deepEqual(outputs, {});
    assert.ok(stderr.includes(`Error: ${message}\n`), stderr);
  }
});

test("a manual run of any job without a shard choice runs as a whole", () => {
  for (const job of diagnosticJobs) {
    const { status, outputs } = manualRun(job, "all");
    assert.equal(status, 0, job);
    assert.equal(outputs.lane, "dispatch");
    assert.equal(outputs.job, job);
    assert.equal(outputs.shards, '["all"]');
  }
});

// The run step itself, with a stub in place of bun: it prints its arguments.
function runnerArguments(engine, shard) {
  const { env, steps } = workflow.jobs[`browser-${engine}`];
  const step = steps.find(({ name }) => name === "Run browser e2e");
  assert.equal(step.env.ADE_BROWSER_SHARD, "${{ matrix.shard }}");
  const { status, stdout, stderr } = spawnSync(
    "bash",
    ["-euo", "pipefail", "-c", `bun() { printf '%s\\n' "$@"; }\n${step.run}`],
    {
      encoding: "utf8",
      env: {
        ...process.env,
        ...env,
        LANE: "dispatch",
        ADE_BROWSER_SHARD: shard,
      },
    },
  );
  assert.equal(status, 0, stderr);
  return stdout.split("\n");
}

test("Chromium's full and manual job has seven shards", () => {
  const job = workflow.jobs["browser-chromium"];
  assert.equal(browserShards.chromium, 7);
  assert.match(job.name, /format\(' shard \{0\}\/7', matrix\.shard\)/);
  assert.ok(
    job.strategy.matrix.shard.includes(
      `'${JSON.stringify(shardNumbers("chromium"))}'`,
    ),
  );
});

test("the chosen shard reaches the browser runner and its receipt", () => {
  const { plan } = workflow.jobs;
  assert.deepEqual(workflow.on.workflow_dispatch.inputs.shard.options, [
    "all",
    ...shardNumbers("webkit"),
  ]);
  const choose = plan.steps.find(({ id }) => id === "lane");
  assert.equal(choose.env.DIAGNOSTIC_SHARD, "${{ inputs.shard }}");
  assert.equal(plan.outputs.shards, "${{ steps.lane.outputs.shards }}");

  for (const [engine, total] of Object.entries(browserShards)) {
    const { strategy, env, steps } = workflow.jobs[`browser-${engine}`];
    assert.match(
      strategy.matrix.shard,
      /\|\| needs\.plan\.outputs\.shards\) \}\}$/,
    );
    const upload = steps.find(
      ({ name }) => name === "Upload browser test selection",
    );
    assert.equal(upload.if, "matrix.shard != 'all'");
    for (let shard = 1; shard <= total; shard++) {
      const { status, outputs } = manualRun(`browser-${engine}`, `${shard}`);
      assert.equal(status, 0);
      const [chosen, ...others] = JSON.parse(outputs.shards);
      assert.deepEqual(others, []);
      const args = runnerArguments(engine, chosen);
      assert.ok(args.includes(`--project=${engine}`));
      assert.ok(args.includes(`--shard=${shard}/${total}`), args.join(" "));
      assert.equal(
        upload.with.name
          .replace("${{ env.PLAYWRIGHT_PROJECT }}", env.PLAYWRIGHT_PROJECT)
          .replace("${{ matrix.shard }}", chosen)
          .replace(
            "${{ env.ADE_BROWSER_SHARD_TOTAL }}",
            env.ADE_BROWSER_SHARD_TOTAL,
          ),
        receiptName(engine, shard),
      );
    }
    assert.ok(
      !runnerArguments(engine, "all").some((arg) => arg.startsWith("--shard")),
    );
  }
});

test("a browser part that takes 80% of its limit says so and keeps its result", () => {
  for (const [engine, minutes] of [
    ["webkit", 15],
    ["chromium", 9],
  ]) {
    const { env, steps } = workflow.jobs[`browser-${engine}`];
    const step = steps.find(({ name }) => name === "Run browser e2e");
    assert.equal(env.ADE_BROWSER_MINUTES, `${minutes}`);
    assert.equal(
      step["timeout-minutes"],
      "${{ fromJSON(env.ADE_BROWSER_MINUTES) }}",
    );
    for (const [percent, result, warns] of [
      [70, 0, false],
      [80, 0, true],
      [80, 1, true],
    ]) {
      // The stub sets the shell's own clock, which the step reads.
      const spent = (minutes * 60 * percent) / 100;
      const { status, stdout } = spawnSync(
        "bash",
        [
          "-euo",
          "pipefail",
          "-c",
          `bun() { SECONDS=${spent}; return ${result}; }\n${step.run}`,
        ],
        {
          encoding: "utf8",
          env: {
            ...process.env,
            ...env,
            LANE: "full",
            ADE_BROWSER_SHARD: "2",
          },
        },
      );
      const label = `${engine} at ${percent}% with exit ${result}`;
      assert.equal(status, result, label);
      assert.equal(
        new RegExp(
          `^::warning title=[^:]+::${engine} part 2 of ${browserShards[engine]} took \\d+ s of its ${minutes * 60} s$`,
          "m",
        ).test(stdout),
        warns,
        `${label}: ${stdout}`,
      );
      if (!warns) assert.ok(!stdout.includes("::warning"), label);
    }
  }
});

test("two manual shards of one engine do not wait for each other", () => {
  assert.ok(
    workflow.concurrency.group.endsWith(
      "}}${{ inputs.shard && inputs.shard != 'all' && format('-shard-{0}', inputs.shard) || '' }}",
    ),
    workflow.concurrency.group,
  );
});

// lane.mjs as the plan job runs it for a manual run with the input `night`.
function nightByHand({ ref = "refs/heads/main", shard = "all" } = {}) {
  return spawnSync(
    process.execPath,
    [new URL("../lane.mjs", import.meta.url).pathname],
    {
      encoding: "utf8",
      env: {
        ...process.env,
        EVENT: "workflow_dispatch",
        GITHUB_REF: ref,
        DIAGNOSTIC_JOB: "",
        DIAGNOSTIC_SHARD: shard,
        NIGHT: "true",
      },
    },
  );
}

test("a night run by hand has the jobs of the scheduled one", () => {
  const scheduled = planFor([], "refs/heads/main", "schedule");
  assert.equal(scheduled.plan.night, true);
  const { status, stdout, stderr } = nightByHand();
  assert.equal(status, 0, stderr);
  const lines = stdout.split("\n");
  for (const line of ["lane=full", "night=true", "job="])
    assert.ok(lines.includes(line), stdout);
  assert.ok(
    lines.includes(`job-plan=${JSON.stringify(scheduled.plan)}`),
    stdout,
  );
});

test("a night run by hand takes main and every shard only", () => {
  for (const [input, message] of [
    [{ ref: fullRef }, `The night run takes main only, not ${fullRef}`],
    [{ shard: "2" }, "The night run takes every shard, not shard 2"],
  ]) {
    const { status, stdout, stderr } = nightByHand(input);
    assert.equal(status, 1);
    assert.equal(stdout, "");
    assert.ok(stderr.includes(`Error: ${message}\n`), stderr);
  }
});

test("no other run is the night's", () => {
  for (const ref of [fullRef, "refs/heads/main"])
    assert.equal(planFor(ui, ref).plan.night, false);
  const { status, outputs } = manualRun("browser-webkit", "all");
  assert.equal(status, 0);
  assert.equal(outputs.night, "false");
});

test("the browser runner and the check of its receipts get one answer", () => {
  const { plan, gate, ...jobs } = workflow.jobs;
  const choose = plan.steps.find(({ id }) => id === "lane");
  assert.equal(choose.env.NIGHT, "${{ inputs.night }}");
  assert.equal(plan.outputs.night, "${{ steps.lane.outputs.night }}");
  for (const job of browser)
    assert.equal(
      jobs[job].steps.find(({ name }) => name === "Run browser e2e").env
        .ADE_BROWSER_NIGHT,
      "${{ needs.plan.outputs.night }}",
    );
  assert.equal(
    gate.steps.find(({ run }) => run?.includes("browser-shards.mjs")).env
      .GATE_JOB_PLAN,
    "${{ needs.plan.outputs.job-plan }}",
  );
  assert.ok(gate.if.includes("needs.plan.outputs.night == 'true'"));
});

// The night-only IDs share their shards with ordinary tests.
const nightOnly = ["c", "d"];
function receiptsWithNight(webkitRanThem) {
  const receipts = fullReceipts();
  for (const [name, receipt] of Object.entries(receipts)) {
    const webkit = name.includes("-webkit-");
    receipt.nightOnly = webkit ? nightOnly : [];
    if (webkit && !webkitRanThem)
      receipt.selected = receipt.selected.filter(
        (id) => !nightOnly.includes(id),
      );
  }
  return receipts;
}

function verifyFor(event, receipts) {
  const directory = mkdtempSync(join(tmpdir(), "ade-night-"));
  try {
    for (const [name, receipt] of Object.entries(receipts)) {
      mkdirSync(join(directory, name));
      writeFileSync(
        join(directory, name, "browser-selection.json"),
        JSON.stringify(receipt),
      );
    }
    const { plan } =
      event === "schedule"
        ? planFor([], "refs/heads/main", "schedule")
        : planFor(ui);
    return spawnSync(
      process.execPath,
      [new URL("../browser-shards.mjs", import.meta.url).pathname, directory],
      {
        encoding: "utf8",
        env: { ...process.env, GATE_JOB_PLAN: JSON.stringify(plan) },
      },
    );
  } finally {
    rmSync(directory, { recursive: true });
  }
}

for (const [description, event, ran, webkit] of [
  [
    "the night run has every test in WebKit",
    "schedule",
    true,
    `12 test IDs across ${browserShards.webkit} shards, 2 of them only at night`,
  ],
  [
    "a branch leaves the night's tests out of WebKit alone",
    "push",
    false,
    `10 test IDs across ${browserShards.webkit} shards, 2 left to the night run`,
  ],
])
  test(description, () => {
    const result = verifyFor(event, receiptsWithNight(ran));
    assert.equal(result.status, 0, result.stderr);
    assert.equal(
      result.stdout,
      `webkit: ${webkit}\nchromium: 12 test IDs across ${browserShards.chromium} shards\n`,
    );
  });

for (const [description, event, ran, change, message] of [
  [
    "a night run without the night's tests",
    "schedule",
    false,
    () => {},
    "Missing test IDs: c, d",
  ],
  [
    "a branch run with the night's tests",
    "push",
    true,
    () => {},
    "Unexpected test ID c",
  ],
  [
    "Chromium that leaves tests to the night run",
    "push",
    false,
    (receipts) => {
      receipts[lastChromium].nightOnly = nightOnly;
    },
    "Chromium leaves no test to the night run",
  ],
  [
    "a WebKit runner that leaves other tests to the night run",
    "push",
    false,
    (receipts) => {
      receipts[lastWebkit].nightOnly = ["c"];
    },
    "The runners left different tests to the night run",
  ],
])
  test(`${description} fails the gate`, () => {
    const receipts = receiptsWithNight(ran);
    change(receipts);
    const { status, stderr } = verifyFor(event, receipts);
    assert.equal(status, 1);
    assert.ok(stderr.includes(`Error: ${message}\n`), stderr);
  });

// lane.mjs as the plan job runs it for a push to main, with stubs in place of
// gh and sleep: gh gives these answers in order, and sleep only notes the pause.
const noAnswerInTime = "killed";
function pushToMain(...answers) {
  const directory = mkdtempSync(join(tmpdir(), "ade-lane-"));
  const lines = (name) => {
    const file = join(directory, name);
    return existsSync(file)
      ? readFileSync(file, "utf8").trimEnd().split("\n")
      : [];
  };
  try {
    for (const [index, answer] of answers.entries())
      writeFileSync(
        join(directory, `answer-${index + 1}`),
        typeof answer === "string" ? answer : JSON.stringify(answer),
      );
    for (const [name, script] of [
      [
        "gh",
        `echo "$2" >> asked
answer="answer-$(wc -l < asked | tr -d ' ')"
case "$(cat "$answer")" in
  ${noAnswerInTime}) kill -TERM $$ ;;
  "{"*) cat "$answer" ;;
  *) cat "$answer" >&2; exit 1 ;;
esac`,
      ],
      ["sleep", 'echo "$1" >> pauses'],
    ])
      writeFileSync(
        join(directory, name),
        `#!/usr/bin/env bash\ncd "$(dirname "$0")"\n${script}\n`,
        { mode: 0o755 },
      );
    const { status, stdout, stderr } = spawnSync(
      process.execPath,
      [new URL("../lane.mjs", import.meta.url).pathname],
      {
        encoding: "utf8",
        env: {
          ...process.env,
          PATH: `${directory}:${process.env.PATH}`,
          EVENT: "push",
          GITHUB_REF: "refs/heads/main",
          GITHUB_REPOSITORY: "ade-hq/ade",
          GITHUB_SHA: "a".repeat(40),
          GITHUB_RUN_ID: "124",
          BEFORE: "",
        },
      },
    );
    assert.equal(status, 0, stderr);
    const [lane, green] = stdout.split("\n");
    return {
      lane,
      green,
      asked: lines("asked").map((endpoint) => endpoint.split("?")[0]),
      pauses: lines("pauses"),
    };
  } finally {
    rmSync(directory, { recursive: true });
  }
}

const runsAsked = "repos/ade-hq/ade/actions/workflows/gate.yml/runs";
const jobsAsked = "repos/ade-hq/ade/actions/runs/123/jobs";
const greenRuns = {
  workflow_runs: [
    {
      id: 123,
      head_sha: "a".repeat(40),
      head_branch: "full/queue-1/worker/task",
      head_repository: { full_name: "ade-hq/ade" },
      path: ".github/workflows/gate.yml",
      event: "push",
      conclusion: "success",
    },
  ],
};
const greenJobs = { jobs: [{ name: "gate", conclusion: "success" }] };

for (const [description, failure] of [
  ["no answer in time", noAnswerInTime],
  ["no connection", "error connecting to api.github.com"],
  ["a 502", "gh: HTTP 502"],
]) {
  test(`main after ${description} asks again and finds the full gate`, () => {
    const found = { lane: "lane=green", green: "green-run=123" };
    assert.deepEqual(pushToMain(failure, greenRuns, greenJobs), {
      ...found,
      asked: [runsAsked, runsAsked, jobsAsked],
      pauses: ["2"],
    });
    assert.deepEqual(pushToMain(greenRuns, failure, greenJobs), {
      ...found,
      asked: [runsAsked, jobsAsked, jobsAsked],
      pauses: ["2"],
    });
  });

  test(`main after ${description} three times runs the full lane`, () => {
    assert.deepEqual(pushToMain(failure, failure, failure), {
      lane: "lane=full",
      green: "green-run=",
      asked: [runsAsked, runsAsked, runsAsked],
      pauses: ["2", "2"],
    });
  });
}

for (const [description, answer] of [
  ["no green run", { workflow_runs: [] }],
  ["a 404", "gh: Not Found (HTTP 404)"],
])
  test(`main takes ${description} for an answer and asks once`, () => {
    assert.deepEqual(pushToMain(answer), {
      lane: "lane=full",
      green: "green-run=",
      asked: [runsAsked],
      pauses: [],
    });
  });
