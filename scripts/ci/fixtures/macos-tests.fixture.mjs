import assert from "node:assert/strict";
import test from "node:test";
import { spawnSync } from "node:child_process";
import {
  mkdirSync,
  mkdtempSync,
  readFileSync,
  rmSync,
  writeFileSync,
} from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { fileURLToPath } from "node:url";
import { macOSParts } from "../native-jobs.mjs";
import {
  macOSListName,
  macOSLoopbackTargetCommands,
  macOSTests,
  requireEachTestOnce,
  requireEveryMacOSTest,
} from "../rust-tests.mjs";

const target = (name, kind, more) => ({
  name,
  kind: [kind],
  test: true,
  ...more,
});
const metadata = {
  packages: [
    {
      name: "ade-core",
      targets: [
        target("ade_core", "lib"),
        target("ade-core", "bin"),
        target("ade-replay", "bin", { test: false }),
        target("scan-homes", "example", { test: false }),
        target("claude_adapter", "test"),
        target("ade_cli", "test"),
        target("search", "test"),
        target("create", "test", { "required-features": ["test-loopback"] }),
      ],
    },
    {
      name: "other",
      targets: [target("other", "lib"), target("launcher", "test")],
    },
  ],
};
const tests = macOSTests(metadata);

test("each macOS job builds what its suite in package.json builds, and runs all but the libraries whole", () => {
  assert.deepEqual(macOSParts, [
    "workspace",
    "control",
    "loopback",
    "loopback-rest",
  ]);
  assert.deepEqual(Object.keys(tests), macOSParts);
  const { scripts } = JSON.parse(
    readFileSync(new URL("../../../package.json", import.meta.url), "utf8"),
  );
  for (const [part, suite] of [
    ["workspace", "test:rust"],
    ["control", "test:rust"],
    ["loopback", "test:rust:loopback"],
    ["loopback-rest", "test:rust:loopback"],
  ]) {
    const { build, rest } = tests[part];
    assert.equal(`cargo test --locked ${build.join(" ")}`, scripts[suite]);
    for (const args of rest) {
      assert.deepEqual(args.slice(0, build.length), build);
      assert.ok(!args.includes("--"), "only the libraries' tests are shared");
    }
  }
  const targets = (part) =>
    tests[part].rest.map((args) => args.slice(tests[part].build.length));
  assert.deepEqual(targets("workspace"), [
    [
      "--bin=ade-core",
      "--test=claude_adapter",
      "--test=ade_cli",
      "--test=search",
      "--test=launcher",
    ],
    ["--doc"],
  ]);
  assert.deepEqual(targets("control"), []);
  assert.deepEqual(targets("loopback"), []);
  assert.deepEqual(targets("loopback-rest"), []);
});

test("the macOS loopback targets job runs the nonlibrary tests and builds the example", () => {
  const args = [
    "--locked",
    "-p",
    "ade-core",
    "--features",
    "test-loopback,sandbox",
  ];
  assert.deepEqual(macOSLoopbackTargetCommands(metadata), [
    [
      "test",
      ...args,
      "--bin=ade-core",
      "--test=claude_adapter",
      "--test=ade_cli",
      "--test=search",
      "--test=create",
      "--no-fail-fast",
    ],
    ["build", ...args, "--profile", "test", "--example", "scan-homes"],
    ["test", ...args, "--doc", "--no-fail-fast"],
  ]);
  const next = structuredClone(metadata);
  next.packages[0].targets.push(target("another_integration", "test"));
  const [targets] = macOSLoopbackTargetCommands(next);
  assert.ok(targets.includes("--test=another_integration"));
});

// What libtest does with a filter: the tests with one of the paths, or with `--skip` the others.
function selected(whole, filter) {
  const paths = [];
  const excluded = [];
  for (let i = 0; i < filter.length; i++) {
    if (filter[i] === "--skip") excluded.push(filter[++i]);
    else paths.push(filter[i]);
  }
  return whole.filter(
    (name) =>
      (!paths.length || paths.some((path) => name.includes(path))) &&
      !excluded.some((path) => name.includes(path)),
  );
}

const plan = "ade_core::ipc::control::tests::account_plan::";
const ordinary = `${plan}standing::stopped_work::a_letter`;
const paid = `${plan}paid_sign_in::a_sign_in`;
const move = `${plan}standing::limit_move::a_move`;
const restart = `${plan}standing::restart::a_restart`;
const both = [
  "ade_core::a_later_module::tests::a_test",
  "ade_core::git::tests::a_worktree",
  "ade_core::git::tests::cleanup::a_plan",
  "ade_core::git::tests::cleanup::removal::a_folder",
  "ade_core::ipc::control::tests::a_call",
  ordinary,
  paid,
  move,
  restart,
];
const loopbackOnly = "ade_core::ipc::websocket::tests::a_hello";
const built = {
  workspace: [...both, "other::tests::a_test"],
  control: [...both, "other::tests::a_test"],
  loopback: [...both, loopbackOnly],
  "loopback-rest": [...both, loopbackOnly],
};
const listsOf = (builds) =>
  Object.fromEntries(
    macOSParts.map((part) => [
      part,
      { whole: builds[part], run: selected(builds[part], tests[part].filter) },
    ]),
  );

test("the four macOS jobs share the library tests, and a new module runs without the loopback", () => {
  const lists = listsOf(built);
  assert.deepEqual(lists.loopback.run, [ordinary, move, restart]);
  assert.deepEqual(lists["loopback-rest"].run, [
    both[2],
    both[3],
    paid,
    loopbackOnly,
  ]);
  assert.deepEqual(lists.control.run, [both[4]]);
  assert.deepEqual(lists.workspace.run, [
    both[0],
    both[1],
    "other::tests::a_test",
  ]);
  for (const part of macOSParts)
    requireEachTestOnce(
      built[part],
      Object.fromEntries(
        macOSParts.map((name) => [
          name,
          selected(built[part], tests[name].filter),
        ]),
      ),
    );
  assert.equal(requireEveryMacOSTest(lists), 11);
});

test("the gate rejects an overlap even if the union covers every name", () => {
  const lists = listsOf(built);
  lists["loopback-rest"].run.push(ordinary);
  assert.throws(() => requireEveryMacOSTest(lists), {
    message: `run twice on macOS: ${ordinary}`,
  });
});

test("a library test that no macOS job runs is refused by its name", () => {
  // The loopback job leaves these to the other job, whose build does not have them.
  const later = "ade_core::search::tests::a_test_of_the_loopback_alone";
  assert.throws(
    () =>
      requireEveryMacOSTest(
        listsOf({ ...built, loopback: [...built.loopback, later] }),
      ),
    { message: `built in the loopback job, run in no macOS job: ${later}` },
  );
  const cleanup = "ade_core::git::tests::cleanup::without_the_loopback";
  assert.throws(
    () =>
      requireEveryMacOSTest(
        listsOf({ ...built, workspace: [...built.workspace, cleanup] }),
      ),
    { message: `built in the workspace job, run in no macOS job: ${cleanup}` },
  );
  const lists = listsOf(built);
  lists.loopback.run = [];
  assert.throws(
    () => requireEveryMacOSTest(lists),
    /no test in the list of the loopback job\n/,
  );
});

// The step of `gate`, with the lists as download-artifact leaves them.
function compare(lists) {
  const directory = mkdtempSync(join(tmpdir(), "ade-macos-lists-"));
  try {
    for (const [part, list] of Object.entries(lists)) {
      mkdirSync(join(directory, macOSListName(part)));
      writeFileSync(
        join(directory, macOSListName(part), "macos-tests.json"),
        JSON.stringify(list),
      );
    }
    const script = fileURLToPath(new URL("../rust-tests.mjs", import.meta.url));
    return spawnSync(process.execPath, [script, "macos-lists", directory], {
      encoding: "utf8",
    });
  } finally {
    rmSync(directory, { recursive: true });
  }
}

test("gate compares all four macOS lists and refuses a missing one", () => {
  const lists = listsOf(built);
  const whole = compare(lists);
  assert.equal(whole.status, 0, whole.stderr);
  assert.equal(
    whole.stdout,
    "11 library tests run in the macOS jobs, none is left out\n",
  );
  for (const part of macOSParts) {
    const { [part]: _, ...others } = lists;
    const { status, stderr } = compare(others);
    assert.equal(status, 1);
    assert.match(
      stderr,
      new RegExp(`Error: Missing macOS test lists: ade-macos-tests-${part}\n`),
    );
  }
  const none = compare({});
  assert.equal(none.status, 1);
  assert.match(
    none.stderr,
    /Missing macOS test lists: ade-macos-tests-workspace, ade-macos-tests-control, ade-macos-tests-loopback, ade-macos-tests-loopback-rest\n/,
  );
  const lost = structuredClone(lists);
  lost["loopback-rest"].run.pop();
  const left = compare(lost);
  assert.equal(left.status, 1);
  assert.match(left.stderr, new RegExp(`run in no macOS job: ${loopbackOnly}`));
});
