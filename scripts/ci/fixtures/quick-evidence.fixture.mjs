import assert from "node:assert/strict";
import { spawnSync } from "node:child_process";
import { readFileSync } from "node:fs";
import test from "node:test";
import { parse } from "yaml";
import { findReusableQuickRun } from "../quick-evidence.mjs";
import { requireEachTestOnce, rustTestCommands } from "../rust-tests.mjs";

const repository = "ade-hq/ade";
const sha = "a".repeat(40);
const branch = "contributor/work";
const run = {
  id: 80,
  run_attempt: 1,
  head_sha: sha,
  head_branch: branch,
  head_repository: { full_name: repository },
  path: ".github/workflows/quick.yml",
  event: "push",
  status: "completed",
  conclusion: "success",
};
const jobs = Object.entries({
  "Plan and quick checks": ["Format, lint, types and the policy checks"],
  Check: [
    "Run the source checks, the web build and Clippy",
    "Check the built UI as a stand publication would",
  ],
  "Unit tests (core library)": [
    "Build web assets",
    "Run the core library's Rust tests",
  ],
  "Unit tests (core library control, rest)": [
    "Build web assets",
    "Run the core library's Rust tests of the rest of control",
  ],
  "Unit tests (core library control, open wait)": [
    "Build web assets",
    "Run the core library's Rust tests of the open wait modules",
  ],
  "Unit tests (core library control, account plan)": [
    "Build web assets",
    "Run the core library's Rust tests of the selected account plan modules",
  ],
  "Unit tests (core library standing)": [
    "Build web assets",
    "Run the core library's Rust tests of standing",
  ],
  "Unit tests (core library standing, stopped work)": [
    "Build web assets",
    "Run the core library's Rust tests of stopped work",
  ],
  "Unit tests": [
    "Run Vitest",
    "Build web assets",
    "Run the other Rust workspace tests",
    "Prove the local-test guard",
  ],
  "Unit tests (core library, loopback)": [
    "Build web assets",
    "Run the core library's Rust loopback tests",
  ],
  "Unit tests (core library tasks, loopback)": [
    "Build web assets",
    "Run the core library's Rust loopback tests of tasks",
  ],
  "Unit tests (core library open wait, loopback)": [
    "Build web assets",
    "Run the core library's Rust loopback tests of open wait",
  ],
  "Unit tests (core library account plan, loopback)": [
    "Build web assets",
    "Run the core library's Rust loopback tests of the selected account plan modules",
  ],
  "Unit tests (core library standing, loopback)": [
    "Build web assets",
    "Run the core library's Rust loopback tests of standing",
  ],
  "Unit tests (loopback and desktop)": [
    "Build web assets",
    "Run the other Rust loopback tests and the desktop tests",
  ],
  quick: ["Require the quick lane to pass"],
}).map(([name, steps]) => ({
  name,
  run_id: run.id,
  run_attempt: 1,
  head_sha: sha,
  status: "completed",
  conclusion: "success",
  steps: steps.map((name) => ({ name, conclusion: "success" })),
}));

function evidence(
  candidate = run,
  attemptJobs = jobs,
  total = attemptJobs.length,
) {
  return findReusableQuickRun(
    (path) => {
      if (path.includes("/workflows/quick.yml/runs?")) {
        assert.ok(path.includes(`head_sha=${sha}`));
        return { workflow_runs: [candidate] };
      }
      assert.match(path, /\/runs\/80\/attempts\/1\/jobs\?/);
      return { jobs: attemptJobs, total_count: total };
    },
    { repository, branch, sha },
  );
}

test("reuse the exact commit's successful quick checks", () => {
  assert.equal(evidence(), "80");
});

function jobsOf(name) {
  return parse(
    readFileSync(
      new URL(`../../../.github/workflows/${name}.yml`, import.meta.url),
      "utf8",
    ),
  ).jobs;
}

test("reused quick checks and full checks have the same commands and step limits", () => {
  const quick = jobsOf("quick");
  const gate = jobsOf("gate");
  for (const [job, names] of [
    [
      "unit",
      [
        "Run Vitest",
        "Build web assets",
        "Run the core library's Rust tests",
        "Run the core library's Rust tests of the rest of control",
        "Run the core library's Rust tests of the open wait modules",
        "Run the core library's Rust tests of the selected account plan modules",
        "Run the core library's Rust tests of standing",
        "Run the core library's Rust tests of stopped work",
        "Run the other Rust workspace tests",
        "Run the core library's Rust loopback tests",
        "Run the core library's Rust loopback tests of tasks",
        "Run the core library's Rust loopback tests of open wait",
        "Run the core library's Rust loopback tests of the selected account plan modules",
        "Run the core library's Rust loopback tests of standing",
        "Run the other Rust loopback tests and the desktop tests",
        "Prove the local-test guard",
      ],
    ],
    [
      "check",
      [
        "Run the source checks, the web build and Clippy",
        "Check the built UI as a stand publication would",
      ],
    ],
  ]) {
    for (const name of names) {
      const quickStep = quick[job].steps.find((step) => step.name === name);
      const gateStep = gate[job].steps.find((step) => step.name === name);
      assert.ok(quickStep?.run && gateStep?.run, name);
      assert.equal(quickStep.run, gateStep.run, name);
      assert.equal(
        quickStep["timeout-minutes"],
        gateStep["timeout-minutes"],
        name,
      );
    }
  }
});

test("require a successful push from the exact branch, commit and workflow", () => {
  for (const change of [
    { head_sha: "b".repeat(40) },
    { head_branch: "another/branch" },
    { head_repository: { full_name: "someone/ade" } },
    { path: ".github/workflows/gate.yml" },
    { event: "pull_request" },
    { status: "queued", conclusion: null },
    { conclusion: "cancelled" },
    { conclusion: "failure" },
  ])
    assert.equal(evidence({ ...run, ...change }), "");
});

test("a docs-only result, missing job, skipped step or partial listing cannot replace checks", () => {
  assert.equal(evidence(run, jobs, jobs.length + 1), "");
  const units = jobs.filter(({ name }) => name.startsWith("Unit tests"));
  assert.equal(units.length, 13);
  for (const unit of units) {
    assert.equal(
      evidence(
        run,
        jobs.filter((job) => job !== unit),
      ),
      "",
    );
    assert.equal(evidence(run, [...jobs, unit]), "");
    for (const change of [
      { conclusion: "skipped" },
      { conclusion: "failure" },
      { conclusion: "cancelled" },
      { run_attempt: 2 },
      { steps: unit.steps.map((step) => ({ ...step, conclusion: "skipped" })) },
    ])
      assert.equal(
        evidence(
          run,
          jobs.map((job) => (job === unit ? { ...job, ...change } : job)),
        ),
        "",
      );
  }
});

for (const share of [
  "Unit tests (core library standing)",
  "Unit tests (core library standing, stopped work)",
  "Unit tests (core library standing, loopback)",
]) {
  test(`refuse quick evidence without ${share}`, () => {
    const otherJobs = jobs.filter((job) => job.name !== share);
    assert.equal(otherJobs.length, jobs.length - 1);
    assert.equal(evidence(run, otherJobs), "");
  });
}

// `files` is the plan's word on changed browser files; only the quick lane asks for it.
function quickPasses(lane, check, unit, files, browser) {
  const [{ run: script }] = jobsOf("quick").quick.steps;
  return (
    spawnSync("bash", ["-e", "-c", script], {
      env: {
        ...process.env,
        LANE: lane,
        PLAN: "success",
        CHECK: check,
        UNIT: unit,
        BROWSER_FILES: files,
        BROWSER: browser,
      },
    }).status === 0
  );
}

test("the quick job is green only when every unit job passed or the lane has none", () => {
  assert.ok(quickPasses("quick", "success", "success", "false", "skipped"));
  assert.ok(quickPasses("docs", "skipped", "skipped", "", "skipped"));
  for (const unit of ["failure", "cancelled", "skipped", ""])
    assert.ok(!quickPasses("quick", "success", unit, "false", "skipped"), unit);
});

test("the quick job is green only when the browser job did what the plan said", () => {
  const results = ["success", "failure", "cancelled", "skipped", ""];
  for (const [files, green] of [
    ["true", "success"],
    ["false", "skipped"],
    ["", undefined],
  ])
    for (const browser of results)
      assert.equal(
        quickPasses("quick", "success", "success", files, browser),
        browser === green,
        `files "${files}", browser "${browser}"`,
      );
  for (const browser of results)
    assert.equal(
      quickPasses("docs", "skipped", "skipped", "", browser),
      browser === "skipped",
      `docs, browser "${browser}"`,
    );
});

test("the parts of the Rust tests cover each target once", () => {
  const target = (name, kind, more = {}) => ({
    name,
    kind: [kind],
    test: true,
    ...more,
  });
  const packages = [
    {
      name: "ade-core",
      targets: [
        target("ade_core", "lib"),
        target("ade-core", "bin"),
        target("ade-replay", "bin", { test: false }),
        target("search", "test"),
        target("replay", "test", { "required-features": ["sandbox"] }),
        target("create", "test", { "required-features": ["test-loopback"] }),
        target("build-script-build", "custom-build", { test: false }),
      ],
    },
    {
      name: "other",
      targets: [target("other", "rlib"), target("launcher", "test")],
    },
    { name: "app", targets: [target("app", "bin")] },
  ];
  const features = ["--features", "ade-core/sandbox"];
  const library = ["-p", "ade-core", "-p", "app", ...features, "--lib"];
  const loopback = ["-p", "ade-core", "--features", "test-loopback,sandbox"];
  const accountPlan = "ipc::control::tests::account_plan::";
  const moved = [
    "dispatch_wake",
    "extra_usage",
    "failed_answers",
    "mail_wake",
    "paid_sign_in",
    "standing::restart",
  ].map((path) => `${accountPlan}${path}::`);
  const openWait = [
    "adopted_codex_recovery",
    "answer_letters",
    "choice",
    "codex_task_hook_wait",
    "introduction",
    "kept_reserve",
    "open_wait",
    "room_wakes",
    "shared_codex_home",
    "standing::limit_move",
    "viewed_tab",
    "window_close",
  ].map((path) => `${accountPlan}${path}::`);
  const control = [
    ...library,
    "--",
    "ipc::control",
    "--skip",
    "ipc::control::tests::account_plan::standing::",
    "--skip",
    "ipc::control::tests::account_plan::dispatch_wake::",
    "--skip",
    "ipc::control::tests::account_plan::extra_usage::",
    "--skip",
    "ipc::control::tests::account_plan::failed_answers::",
    "--skip",
    "ipc::control::tests::account_plan::mail_wake::",
    "--skip",
    "ipc::control::tests::account_plan::paid_sign_in::",
  ];
  const controlOpenWait = openWait.filter(
    (path) => path !== `${accountPlan}standing::limit_move::`,
  );
  assert.deepEqual(rustTestCommands({ packages }), {
    library: [[...library, "--", "--skip", "ipc::control"]],
    "library-control": [control],
    "library-control-rest": [
      [...control, ...controlOpenWait.flatMap((path) => ["--skip", path])],
    ],
    "library-control-open-wait": [[...library, "--", ...controlOpenWait]],
    "library-control-account-plan": [
      [
        ...library,
        "--",
        "ipc::control::tests::account_plan::dispatch_wake::",
        "ipc::control::tests::account_plan::extra_usage::",
        "ipc::control::tests::account_plan::failed_answers::",
        "ipc::control::tests::account_plan::mail_wake::",
        "ipc::control::tests::account_plan::paid_sign_in::",
      ],
    ],
    "library-standing": [
      [
        ...library,
        "--",
        `${accountPlan}standing::`,
        "--skip",
        `${accountPlan}standing::stopped_work::`,
      ],
    ],
    "library-standing-stopped-work": [
      [...library, "--", `${accountPlan}standing::stopped_work::`],
    ],
    rest: [
      [
        "--workspace",
        ...features,
        "--bin=ade-core",
        "--test=search",
        "--test=replay",
        "--test=launcher",
        "--bin=app",
      ],
      ["--workspace", ...features, "--doc"],
      ["-p", "other", "--lib"],
    ],
    "loopback-library": [
      [
        ...loopback,
        "--lib",
        "--",
        "--skip",
        "tasks::",
        "--skip",
        "ipc::control",
      ],
    ],
    "loopback-tasks": [
      [
        ...loopback,
        "--lib",
        "--",
        "tasks::",
        "ipc::control",
        "--skip",
        `${accountPlan}standing::`,
        ...[...moved, ...openWait].flatMap((path) => ["--skip", path]),
      ],
    ],
    "loopback-account-plan": [[...loopback, "--lib", "--", ...moved]],
    "loopback-open-wait": [[...loopback, "--lib", "--", ...openWait]],
    "loopback-standing": [
      [
        ...loopback,
        "--lib",
        "--",
        `${accountPlan}standing::`,
        "--skip",
        `${accountPlan}standing::restart::`,
        "--skip",
        `${accountPlan}standing::limit_move::`,
      ],
    ],
    "loopback-rest": [
      [
        ...loopback,
        "--bin=ade-core",
        "--test=search",
        "--test=replay",
        "--test=create",
      ],
      [...loopback, "--doc"],
    ],
    "windows-loopback-other": [
      [
        ...loopback,
        "--bin=ade-core",
        "--test=search",
        "--test=replay",
        "--test=create",
        "--no-fail-fast",
      ],
    ],
    "windows-loopback-docs": [[...loopback, "--doc", "--no-fail-fast"]],
    "windows-core-library": [
      [
        ...library,
        "--no-fail-fast",
        "--",
        "--skip",
        `${accountPlan}standing::`,
        "--skip",
        `${accountPlan}paid_sign_in::`,
      ],
    ],
    "windows-core-accounts": [
      [
        ...library,
        "--no-fail-fast",
        "--",
        `${accountPlan}standing::`,
        `${accountPlan}paid_sign_in::`,
      ],
    ],
    "windows-workspace-targets": [
      [
        "--workspace",
        ...features,
        "--bin=ade-core",
        "--test=search",
        "--test=replay",
        "--test=launcher",
        "--bin=app",
        "--no-fail-fast",
      ],
    ],
    "windows-workspace-libraries": [
      ["-p", "other", "-p", "app", "--lib", "--no-fail-fast"],
    ],
    "windows-workspace-docs": [
      ["--workspace", ...features, "--doc", "--no-fail-fast"],
    ],
  });
});

test("Linux integration targets run once per build and a missing target is refused", () => {
  const target = (name) => ({ name, kind: ["test"], test: true });
  const flags = (commands) =>
    commands.flat().filter((arg) => /^--(test|bin)=/.test(arg));
  const partsOf = (core, other = []) =>
    rustTestCommands({
      packages: [
        { name: "ade-core", targets: core.map(target) },
        { name: "app", targets: other.map(target) },
      ],
    });
  const names = ["ade_cli", "claude_adapter", "search"];
  const parts = partsOf(names);
  assert.deepEqual(parts.library.slice(1), []);
  assert.deepEqual(flags(parts.rest), [
    "--test=ade_cli",
    "--test=claude_adapter",
    "--test=search",
  ]);
  assert.deepEqual(parts["loopback-library"].slice(1), [
    [
      "-p",
      "ade-core",
      "--features",
      "test-loopback,sandbox",
      "--test=claude_adapter",
    ],
  ]);
  assert.deepEqual(flags(parts["loopback-rest"]), [
    "--test=ade_cli",
    "--test=search",
  ]);
  for (const [rest, omitted, suites] of [
    [
      "rest",
      "--test=claude_adapter",
      [
        "library",
        "library-control",
        "library-control-rest",
        "library-control-open-wait",
        "library-control-account-plan",
        "library-standing",
        "library-standing-stopped-work",
      ],
    ],
    [
      "loopback-rest",
      "--test=ade_cli",
      [
        "loopback-library",
        "loopback-tasks",
        "loopback-open-wait",
        "loopback-account-plan",
        "loopback-standing",
      ],
    ],
  ]) {
    const check = (commands) =>
      requireEachTestOnce(
        names.map((name) => `--test=${name}`),
        {
          targets: [...suites, rest].flatMap((part) => flags(commands[part])),
        },
      );
    check(parts);
    const missing = parts[rest].map((args) =>
      args.filter((arg) => arg !== omitted),
    );
    assert.throws(() => check({ ...parts, [rest]: missing }), {
      message: `in neither part: ${omitted}`,
    });
  }

  // A renamed target and a target from another package stay in the workspace rest.
  const renamed = partsOf(["claude_adapters", "search"], ["claude_adapter"]);
  assert.equal(renamed.library.length, 1);
  assert.deepEqual(flags(renamed.rest), [
    "--test=claude_adapters",
    "--test=search",
    "--test=claude_adapter",
  ]);
  assert.deepEqual(
    [flags(renamed["loopback-library"]), flags(renamed["loopback-rest"])],
    [[], ["--test=claude_adapters", "--test=search"]],
  );
  assert.deepEqual(flags(partsOf(names, ["claude_adapter"]).rest), [
    "--test=ade_cli",
    "--test=claude_adapter",
    "--test=search",
  ]);
});

// What libtest does with the inclusion and skip filters after `--`.
function selected(whole, args) {
  const filters = args.slice(args.indexOf("--") + 1);
  const included = [];
  const skipped = [];
  for (let index = 0; index < filters.length; index++) {
    if (filters[index] === "--skip") skipped.push(filters[++index]);
    else included.push(filters[index]);
  }
  return whole.filter(
    (name) =>
      (!included.length || included.some((path) => name.includes(path))) &&
      !skipped.some((path) => name.includes(path)),
  );
}

test("the loopback library shares run each test of the whole list once", () => {
  const whole = [
    "cli::tasks::brief::tests::a_brief",
    "git::tests::a_worktree",
    "ipc::control::tests::a_call",
    "ipc::control::tests::account_plan::standing::a_turn",
    "tasks::tests::merge::a_merge",
    "tasks_of_a_later_module::tests::a_test",
    "ipc::control::tests::account_plan::paid_sign_in::a_paid_plan",
    "ipc::control::tests::account_plan::standing::restart::a_restarted_role",
    "ipc::control::tests::account_plan::standing::restart_later::a_later_case",
  ];
  const commands = rustTestCommands({
    packages: [{ name: "ade-core", targets: [] }],
  });
  const [library, tasks, standing, accountPlan] = [
    "loopback-library",
    "loopback-tasks",
    "loopback-standing",
    "loopback-account-plan",
  ].map((part) => {
    assert.equal(commands[part].length, 1);
    return selected(whole, commands[part][0]);
  });
  assert.deepEqual([library.length, tasks.length, standing.length], [2, 3, 2]);
  assert.deepEqual(standing, [whole[3], whole[8]]);
  assert.deepEqual(accountPlan, [whole[6], whole[7]]);
  const check = (list, first, second, third = standing, fourth = accountPlan) =>
    requireEachTestOnce(list, {
      "loopback-library": first,
      "loopback-tasks": second,
      "loopback-standing": third,
      "loopback-account-plan": fourth,
    });
  check(whole, library, tasks);
  assert.throws(() => check(whole, library, tasks, []), {
    message: `no test in loopback-standing\nin neither part: ${whole[3]}\nin neither part: ${whole[8]}`,
  });
  assert.throws(() => check(whole, library, tasks, standing, []), {
    message: `no test in loopback-account-plan\nin neither part: ${whole[6]}\nin neither part: ${whole[7]}`,
  });
  assert.throws(() => check(whole, library, tasks, [...standing, whole[7]]), {
    message: `in both parts: ${whole[7]}`,
  });

  assert.throws(() => check(whole, [...library, "a_surplus_test"], tasks), {
    message: "outside the whole list: a_surplus_test",
  });
  assert.throws(() => check([...whole, whole[0]], library, tasks), {
    message: "the whole list repeats a test",
  });

  // Each defect alone is refused by its name.
  for (const [list, first, second, message] of [
    [whole, library.slice(1), tasks, "in neither part: git::tests::a_worktree"],
    [
      whole,
      [...library, tasks[0]],
      tasks,
      "in both parts: cli::tasks::brief::tests::a_brief",
    ],
    [whole, [...library, ...tasks], [], "no test in loopback-tasks"],
    [whole, [], [...library, ...tasks], "no test in loopback-library"],
  ])
    assert.throws(() => check(list, first, second), { message });
  assert.throws(
    () => check([], [], [], []),
    /^Error: no test in the whole list\n/,
  );
});

test("the library shares run each test of the whole list once, and the rest takes a new module", () => {
  const whole = [
    "a_later_module::tests::a_test",
    "ipc::control::tests::a_call",
    "ipc::control::tests::account_plan::a_plan",
    "ipc::control::tests::account_plan::standing::a_turn",
    "ipc::dispatch::tests::a_call",
    "store::control::tests::a_row",
    "ipc::control::tests::account_plan::paid_sign_in::a_paid_plan",
    "ipc::control::tests::account_plan::standing::stopped_work::a_stop",
    "ipc::control::tests::account_plan::standing::stopped_work::after_close::a_stop",
    "ipc::control::tests::account_plan::standing::stopped_work_later::a_turn",
  ];
  const commands = rustTestCommands({
    packages: [{ name: "ade-core", targets: [] }],
  });
  const [rest, control, standing, controlAccountPlan, stoppedWork] = [
    "library",
    "library-control",
    "library-standing",
    "library-control-account-plan",
    "library-standing-stopped-work",
  ].map((part) => {
    assert.equal(commands[part].length, 1);
    return selected(whole, commands[part][0]);
  });
  assert.deepEqual(rest, [whole[0], whole[4], whole[5]]);
  assert.deepEqual(control, [whole[1], whole[2]]);
  assert.deepEqual(standing, [whole[3], whole[9]]);
  assert.deepEqual(controlAccountPlan, [whole[6]]);
  assert.deepEqual(stoppedWork, [whole[7], whole[8]]);
  const check = (
    first,
    second,
    third = controlAccountPlan,
    otherStanding = standing,
    stopped = stoppedWork,
  ) =>
    requireEachTestOnce(whole, {
      library: first,
      "library-control": second,
      "library-standing": otherStanding,
      "library-standing-stopped-work": stopped,
      "library-control-account-plan": third,
    });
  check(rest, control);
  assert.throws(() => check(rest.slice(1), control), {
    message: "in neither part: a_later_module::tests::a_test",
  });
  assert.throws(() => check([...rest, ...control], []), {
    message: "no test in library-control",
  });
  assert.throws(() => check(rest, [...control, ...controlAccountPlan]), {
    message: `in both parts: ${whole[6]}`,
  });
  assert.throws(() => check(rest, control, []), {
    message: `no test in library-control-account-plan\nin neither part: ${whole[6]}`,
  });
  assert.throws(() => check(rest, control, controlAccountPlan, standing, []), {
    message: `no test in library-standing-stopped-work\nin neither part: ${whole[7]}\nin neither part: ${whole[8]}`,
  });
  assert.throws(
    () =>
      check(rest, control, controlAccountPlan, [...standing, ...stoppedWork]),
    { message: `in both parts: ${whole[7]}\nin both parts: ${whole[8]}` },
  );
});
