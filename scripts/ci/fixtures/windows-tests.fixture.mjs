import assert from "node:assert/strict";
import test from "node:test";
import { spawnSync } from "node:child_process";
import {
  mkdirSync,
  mkdtempSync,
  readFileSync,
  readdirSync,
  renameSync,
  rmSync,
  writeFileSync,
} from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { fileURLToPath } from "node:url";
import { parse } from "yaml";
import { outcomesOf } from "../windows-report.mjs";
import {
  LIST,
  NEW_FAILURES,
  parts,
  readList,
  windowsTests,
} from "../windows-tests.mjs";

const root = new URL("../../../", import.meta.url);
const script = fileURLToPath(new URL("../windows-tests.mjs", import.meta.url));
const scratch = mkdtempSync(join(tmpdir(), "ade-windows-tests-"));
test.after(() => rmSync(scratch, { recursive: true }));

const list = `# A comment
core --lib: paths::slash
core --test adapter: roles::second_start

[comes and goes]
core --lib: reboot::timeout
`;

// What Cargo and libtest print for one test program. A test in `restarts` ran the program again
// for itself alone, and its output holds that run.
function program(
  target,
  failed = [],
  { passed = 3, ignored = [], restarts } = {},
) {
  const [name, flag, file] = target.split(" ");
  const source =
    flag === "--lib" ? "unittests src\\lib.rs" : `tests\\${file}.rs`;
  const total = passed + failed.length + ignored.length;
  return [
    `     Running ${source} (target\\debug\\build\\${name}/0a1b\\out\\x-0a1b.exe)`,
    "",
    `running ${total} tests`,
    "test paths::works ... ok",
    ...ignored.map((test) => `test ${test} ... ignored`),
    ...failed.map((test) => `test ${test} ... FAILED`),
    ...(failed.length ? ["", "failures:", ""] : []),
    ...failed.flatMap((test) => [
      `---- ${test} stdout ----`,
      ...(test === restarts
        ? [
            "running 1 test",
            `test ${test} ... FAILED`,
            "",
            "failures:",
            "",
            "failures:",
            `    ${test}`,
            "",
            `test result: FAILED. 0 passed; 1 failed; 0 ignored; 0 measured; ${total - 1} filtered out; finished in 0.01s`,
          ]
        : [`thread '${test}' panicked at src\\lib.rs:1:1:`]),
      "",
    ]),
    ...(failed.length
      ? ["", "failures:", ...failed.map((test) => `    ${test}`)]
      : []),
    "",
    `test result: ${failed.length ? "FAILED" : "ok"}. ${passed} passed; ${failed.length} failed; ${ignored.length} ignored; 0 measured; 0 filtered out; finished in 0.01s`,
    "",
    ...(failed.length
      ? [`error: test failed, to rerun pass \`-p ${target}\``]
      : []),
  ];
}

function cargo(...programs) {
  const targets = programs
    .flat()
    .flatMap((line) => line.match(/to rerun pass (`.+`)$/)?.[1] ?? []);
  return {
    exit: targets.length ? 101 : 0,
    log: [
      "$ cargo test --locked --no-fail-fast",
      "   Compiling core v0.1.0",
      ...programs.flat(),
      ...(targets.length
        ? [
            `error: ${targets.length} target${targets.length === 1 ? "" : "s"} failed:`,
            ...targets.map((target) => `    ${target}`),
          ]
        : []),
      "",
    ].join("\n"),
  };
}

function vitest(
  failed = [],
  status = failed.length ? "failed" : "passed",
  other = [],
) {
  return {
    exit: status === "failed" ? 1 : 0,
    log: "Test Files  1\n",
    json: JSON.stringify({
      numPassedTests: 5,
      numFailedTests: failed.length,
      testResults: [
        {
          name: "D:/a/ade/ade/ui/src/shell/menu.test.ts",
          status,
          assertionResults: [
            { ancestorTitles: ["", "menu"], title: "opens", status: "passed" },
            ...failed.map((title) => ({
              ancestorTitles: ["", "menu"],
              title,
              status: "failed",
            })),
            ...other.map((status) => ({
              title: `has status ${status}`,
              status,
            })),
          ],
        },
      ],
    }),
  };
}

const slash = "paths::slash";
const second = "roles::second_start";
const known = () => ({
  "1-ui": vitest(),
  "2-rust": cargo(
    program("core --lib", [slash]),
    program("core --test adapter", [second]),
    program("core --test quiet"),
  ),
  "3-loopback": cargo(
    program("core --lib", [slash]),
    program("core --test adapter", [second], { restarts: second }),
  ),
  "4-desktop": cargo(program("desktop --test window")),
});

let folders = 0;
function folder(change = {}) {
  const path = join(scratch, String(folders++));
  mkdirSync(path);
  for (const [id, part] of Object.entries({ ...known(), ...change }))
    for (const [suffix, text] of Object.entries(part ?? {}))
      writeFileSync(join(path, `${id}.${suffix}`), String(text));
  return path;
}
const compare = (change) => windowsTests(folder(change), list);
const title = ({ annotation }) => annotation.title;

test("the known failures alone are green, in both passes and as one name each", () => {
  const result = compare();
  assert.equal(result.code, 0);
  assert.equal(result.annotation.level, "notice");
  assert.equal(title(result), "Windows unit tests: nothing new, 0 gone");
  assert.deepEqual(result.failures, [
    "core --lib: paths::slash",
    "core --test adapter: roles::second_start",
  ]);
  assert.match(result.text, /^2 tests fail on Windows, 0 of them known /m);
});

test("a new name is red, whichever pass has it", () => {
  for (const id of ["2-rust", "3-loopback"]) {
    const result = compare({
      [id]: cargo(
        program("core --lib", [slash, "paths::fresh"]),
        program("core --test adapter", [second]),
      ),
    });
    assert.equal(result.code, NEW_FAILURES);
    assert.equal(result.annotation.level, "error");
    assert.equal(title(result), "Windows unit tests: 1 new, 0 gone");
    assert.match(result.annotation.message, /New:\ncore --lib: paths::fresh$/);
    assert.match(result.text, /## New\n\n```text\ncore --lib: paths::fresh\n/);
  }
});

test("a gone name is named and stays green, once no pass has it", () => {
  const lib = cargo(program("core --lib", [slash]));
  assert.equal(
    title(compare({ "2-rust": lib })),
    "Windows unit tests: nothing new, 0 gone",
  );
  const result = compare({ "2-rust": lib, "3-loopback": lib });
  assert.equal(result.code, 0);
  assert.equal(result.annotation.level, "warning");
  assert.equal(title(result), "Windows unit tests: nothing new, 1 gone");
  assert.match(
    result.annotation.message,
    /Gone:\ncore --test adapter: roles::second_start$/,
  );
});

test("each part names its counts, and a skipped known failure stays known", () => {
  const adapter = program("core --test adapter");
  adapter.splice(
    adapter.indexOf("test paths::works ... ok") + 1,
    0,
    "left out, 1 so far: roles::second_start: needs the qualified client",
    "test roles::second_start ... ok",
  );
  const result = compare({
    "1-ui": vitest([], "passed", ["skipped", "todo", "pending"]),
    "2-rust": cargo(program("core --lib", [slash]), adapter),
    "3-loopback": cargo(program("core --lib", [slash]), adapter),
    "4-desktop": cargo(
      program("desktop --test window", [], { ignored: ["later"] }),
    ),
  });
  assert.equal(result.code, 0);
  assert.equal(title(result), "Windows unit tests: nothing new, 0 gone");
  assert.match(result.text, /2 did nothing here/);
  assert.match(result.text, /roles::second_start: needs the qualified client/);
  assert.match(
    result.text,
    /^\| test:ui \| 5 \| 5 \| 0 \| - \| 2 \| 0 \| yes \|$/m,
  );
  assert.match(
    result.text,
    /^\| test:rust \| 6 \| 5 \| 1 \| 0 \| - \| 1 \| yes \|$/m,
  );
  assert.match(
    result.text,
    /^\| test:rust:loopback \| 6 \| 5 \| 1 \| 0 \| - \| 1 \| yes \|$/m,
  );
  assert.match(
    result.text,
    /^\| test:rust:desktop-e2e \| 3 \| 3 \| 0 \| 1 \| - \| 0 \| yes \|$/m,
  );
});

test("a child success keeps the parent native ignore", () => {
  const child = "run_creation_fixture_service";
  const target = "core --test project_create_native";
  const native = program(target, [], { passed: 1, ignored: [child] });
  const at = native.indexOf(`test ${child} ... ignored`);
  native.splice(
    at,
    1,
    `test ${child} ... ignored, run by the native creation test as the core process`,
    "",
    "running 1 test",
    `test ${child} ... ok`,
    "",
    "test result: ok. 1 passed; 0 failed; 0 ignored; 0 measured; 8 filtered out; finished in 1.92s",
  );
  const result = windowsTests(
    folder({ "2-rust": cargo(native) }),
    `${target}: ${child}\n${list}`,
  );
  assert.equal(result.code, 0);
  assert.equal(title(result), "Windows unit tests: nothing new, 0 gone");
  assert.match(
    result.text,
    /^\| test:rust \| 1 \| 1 \| 0 \| 1 \| - \| 0 \| yes \|$/m,
  );
});

test("a should-panic failure and a foreign record do not count as skips", () => {
  const failed = program("core --lib", [`${slash} - should panic`], {
    passed: 1,
  });
  const at = failed.indexOf("test paths::works ... ok");
  failed.splice(
    at,
    0,
    `left out, 1 so far: ${slash}: the case returned without panicking`,
    "left out, 2 so far: child::unused: a reason from another harness",
  );
  const result = compare({ "2-rust": cargo(failed) });
  assert.equal(title(result), "Windows unit tests: nothing new, 0 gone");
  assert.match(
    result.text,
    /^\| test:rust \| 2 \| 1 \| 0 \| 0 \| - \| 1 \| yes \|$/m,
  );
  assert.doesNotMatch(
    result.text,
    /child::unused|the case returned without panicking/,
  );
});

test("a nested skip does not replace a parent pass with the same name", () => {
  const parent = program("core --lib", [], { passed: 1 });
  const at = parent.indexOf("test paths::works ... ok");
  parent.splice(
    at,
    1,
    "left out, 1 so far: paths::works: the parent needs a native fixture",
    "test paths::works ... ",
    "nested harness left out, 1 so far: paths::works: the child uses a different containment mode",
    "ok",
  );
  assert.equal(outcomesOf(parent).results.get("paths::works"), "ok");
  const result = compare({ "2-rust": cargo(parent) });
  assert.match(
    result.text,
    /^\| test:rust \| 0 \| 0 \| 1 \| 0 \| - \| 0 \| yes \|$/m,
  );
  assert.match(result.text, /paths::works: the parent needs a native fixture/);
  assert.doesNotMatch(
    result.text,
    /the child uses a different containment mode/,
  );
});

test("unreliable skip records leave the Windows counts unknown", () => {
  for (const [reason, events] of [
    [
      "skip records cannot be assigned to the parent harness",
      [
        "left out, 1 so far: paths::works: the parent needs a native fixture",
        "test paths::works ... ok",
        "left out, 2 so far: child::works: the unmarked child returned early",
        "test child::works ... ok",
      ],
    ],
    [
      "a skip record has no matching result and a pass line is missing",
      [
        "left out, 1 so far: paths::works: the parent needs a native fixture",
        "test paths::works ... unrelated stderr",
        "ok",
      ],
    ],
    [
      "a skip record has no test name",
      [
        "left out, 1 so far: <unnamed>: the serial run did not expose a name",
        "test paths::works ... ok",
      ],
    ],
  ]) {
    const parent = program("core --lib", [], { passed: 1 });
    const at = parent.indexOf("test paths::works ... ok");
    parent.splice(at, 1, ...events);
    const result = compare({ "2-rust": cargo(parent) });
    assert.equal(result.code, 1);
    assert.match(
      result.text,
      /Rust cases: ran and did nothing counts are unknown/,
    );
    assert.match(
      result.text,
      /^\| test:rust \| unknown \| unknown \| unknown \| 0 \| - \| 0 \| no \|$/m,
    );
    assert.ok(result.text.includes(reason));
  }
});

test("a name that comes and goes is no news either way", () => {
  const result = compare({
    "2-rust": cargo(
      program("core --lib", [slash, "reboot::timeout"]),
      program("core --test adapter", [second]),
    ),
  });
  assert.equal(result.code, 0);
  assert.equal(title(result), "Windows unit tests: nothing new, 0 gone");
  assert.match(result.text, /^3 tests fail on Windows, 1 of them known /m);
});

test("the same name in another program is another failure", () => {
  const result = compare({
    "2-rust": cargo(
      program("core --lib", [slash]),
      program("core --test adapter", [second, slash]),
    ),
  });
  assert.equal(result.code, NEW_FAILURES);
  assert.match(
    result.annotation.message,
    /New:\ncore --test adapter: paths::slash$/,
  );
});

test("a run that is not complete is red and never says nothing new", () => {
  const both = [
    program("core --lib", [slash]),
    program("core --test adapter", [second], { restarts: second }),
  ];
  const whole = cargo(...both);
  const at = (text) => {
    const end = whole.log.indexOf(text);
    assert.notEqual(end, -1);
    return whole.log.slice(0, end);
  };
  // Cut inside the last program, after the result of the run that a test started for itself.
  const inside = whole.log.slice(
    0,
    whole.log.lastIndexOf("\nfailures:\n    roles::second_start"),
  );
  assert.match(inside, /1 failed; .* filtered out/);
  const broken = "error: could not compile `core` (lib test) due to 1 error\n";
  const crashed = cargo(both[0], [
    ...program("core --test adapter").slice(0, 4),
    "error: test failed, to rerun pass `-p core --test adapter`",
  ]);
  for (const [name, part, reason] of [
    ["a missing part", undefined, "it did not run"],
    ["an empty log", { log: "" }, "it was cut off before its end"],
    ["a cut log", { log: inside }, "it was cut off before its end"],
    [
      "a cut log with an exit code",
      { log: inside, exit: 130 },
      "Running tests\\adapter.rs ended without its result",
    ],
    [
      "a cut between two programs",
      { log: at("     Running tests"), exit: 130 },
      "Cargo did not reach its end (exit code 130)",
    ],
    [
      "a build that does not compile",
      { log: broken, exit: 101 },
      "could not compile `core` (lib test) due to 1 error",
    ],
    ["no program", { log: "", exit: 0 }, "no test program started"],
    [
      "a program that crashes",
      crashed,
      "core --test adapter ended without its result",
    ],
  ]) {
    const result = compare({ "3-loopback": part });
    assert.equal(result.code, 1, name);
    assert.equal(result.annotation.level, "error", name);
    assert.equal(
      title(result),
      "Windows unit tests: The run is not complete, gone names not judged",
      name,
    );
    assert.ok(
      result.annotation.message.includes(`test:rust:loopback: ${reason}`),
      `${name}: ${result.annotation.message}`,
    );
    assert.doesNotMatch(result.text, /nothing new/, name);
  }
});

test("a run that is not complete still names what is new in the rest", () => {
  const result = compare({
    "2-rust": cargo(program("core --lib", [slash, "paths::fresh"])),
    "4-desktop": undefined,
  });
  assert.equal(
    title(result),
    "Windows unit tests: The run is not complete, 1 new, gone names not judged",
  );
  assert.match(result.annotation.message, /New:\ncore --lib: paths::fresh$/);
});

test("failed drive D setup leaves all parts missing and the comparison red", () => {
  const result = compare(
    Object.fromEntries(parts.map(({ id }) => [id, undefined])),
  );
  assert.equal(result.code, 1);
  assert.equal(result.annotation.level, "error");
  assert.equal(
    title(result),
    "Windows unit tests: The run is not complete, gone names not judged",
  );
  const lines = result.text.split("\n");
  for (const { script: name } of parts) {
    assert.ok(lines.includes(`- ${name}: it did not run`), name);
    assert.ok(lines.includes(`| ${name} | - | 0 | - | - | - | 0 | no |`), name);
  }
});

test("a program without a test harness passes or fails as one", () => {
  const lines = [
    "     Running tests\\hook.rs (target\\debug\\build\\core/0a1b\\out\\hook-0a1b.exe)",
    "one observation",
  ];
  assert.equal(compare({ "4-desktop": cargo(lines) }).code, 0);
  const red = "error: test failed, to rerun pass `-p core --test hook`";
  assert.match(
    compare({ "4-desktop": cargo([...lines, red]) }).annotation.message,
    /New:\ncore --test hook: the whole program$/,
  );
});

test("a program that crashes after its last test passed is a failure", () => {
  const result = compare({
    "4-desktop": cargo([
      ...program("desktop --test window"),
      "error: test failed, to rerun pass `-p desktop --test window`",
    ]),
  });
  assert.equal(result.code, NEW_FAILURES);
  assert.equal(title(result), "Windows unit tests: 1 new, 0 gone");
  assert.match(
    result.annotation.message,
    /New:\ndesktop --test window: the whole program$/,
  );
});

test("a Vitest report that cannot be read leaves the Rust parts compared", () => {
  const { json, ...part } = vitest();
  const cut = { ...part, json: json.slice(0, -20) };
  const result = compare({
    "1-ui": cut,
    "2-rust": cargo(program("core --lib", [slash, "paths::fresh"])),
  });
  assert.equal(result.code, 1);
  assert.equal(
    title(result),
    "Windows unit tests: The run is not complete, 1 new, gone names not judged",
  );
  assert.match(
    result.annotation.message,
    /test:ui: Vitest's report cannot be read\nNew:\ncore --lib: paths::fresh$/,
  );
});

test("Vitest names its failures, and its report must be there", () => {
  const fresh = compare({ "1-ui": vitest(["closes"]) });
  assert.equal(fresh.code, NEW_FAILURES);
  assert.equal(fresh.annotation.level, "error");
  assert.match(
    fresh.annotation.message,
    /New:\nvitest src\/shell\/menu\.test\.ts: menu > closes$/,
  );
  assert.match(
    compare({ "1-ui": vitest([], "failed") }).annotation.message,
    /New:\nvitest src\/shell\/menu\.test\.ts: the whole file$/,
  );
  const { json, ...unreported } = vitest();
  assert.match(
    compare({ "1-ui": unreported }).annotation.message,
    /test:ui: Vitest wrote no report$/,
  );
  assert.match(
    compare({ "1-ui": { ...unreported, json, exit: 1 } }).annotation.message,
    /test:ui: Vitest ended with exit code 1 and names 0 failed tests$/,
  );
});

test("the command writes the summary, one annotation and the names of the run", () => {
  const path = folder({
    "2-rust": cargo(program("core --lib", [slash, "paths::fresh"])),
  });
  const summary = join(path, "summary.md");
  const lists = join(path, "list.txt");
  writeFileSync(lists, list);
  const { status, stdout } = spawnSync(
    process.execPath,
    [script, path, lists],
    {
      encoding: "utf8",
      env: {
        ...process.env,
        GITHUB_ACTIONS: "true",
        GITHUB_STEP_SUMMARY: summary,
      },
    },
  );
  assert.equal(status, NEW_FAILURES);
  assert.deepEqual(
    stdout.split("\n").filter((line) => line.startsWith("::")),
    [
      "::error title=Windows unit tests%3A 1 new%2C 0 gone::3 tests fail on Windows, 0 of them known to come and go.%0ANew:%0Acore --lib: paths::fresh",
    ],
  );
  assert.match(readFileSync(summary, "utf8"), /^# Windows unit tests: 1 new/);
  assert.equal(
    readFileSync(join(path, "failures.txt"), "utf8"),
    "core --lib: paths::fresh\ncore --lib: paths::slash\ncore --test adapter: roles::second_start\n",
  );
});

test("the disk report reads a cut standing test's timeline", () => {
  const at = 1_700_000_000_000;
  const records = [
    { kind: "start", at },
    { kind: "slow", at, ms: 451 },
    { kind: "progress", until: at + 451 },
  ];
  const path = folder({
    "5-loopback-standing": {
      log: cargo(program("core --lib")).log,
      "disk.jsonl": records.map((record) => JSON.stringify(record)).join("\n"),
    },
  });
  const { status, stdout, stderr } = spawnSync(
    process.execPath,
    [
      fileURLToPath(new URL("../windows-disk-clock.mjs", import.meta.url)),
      "report",
      join(path, "5-loopback-standing"),
    ],
    { encoding: "utf8" },
  );
  assert.equal(status, 0, stderr);
  assert.match(stdout, /Shard-level disk timeline/);
  assert.match(stdout, /Slow write: .*451 ms/);
});

test("the split gate rejects a new name or an incomplete run", () => {
  const { jobs } = parse(
    readFileSync(new URL(".github/workflows/gate.yml", root), "utf8"),
  );
  const job = jobs["windows-unit-tests"];
  const { run } = job.steps.find(({ run }) =>
    run?.includes("scripts/ci/windows-tests.mjs"),
  );
  const custom = [
    "     Running tests\\windows\\hook_command.rs (target\\debug\\windows_hook_command.exe)",
    "Windows hook scenarios passed",
  ];
  const workspace = cargo(program("core --test adapter", [second]), custom);
  const core = cargo(program("core --lib", [slash]));
  const libraries = cargo(program("other --lib"));
  const docs = cargo([
    "   Doc-tests core",
    "running 0 tests",
    "test result: ok. 0 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.00s",
  ]);
  const standing = cargo(program("core --lib"));
  const fresh = cargo(program("core --lib", ["standing::fresh"]));
  for (const [change, status, verdict] of [
    [standing, 0, /Windows unit test judgement is green/],
    [fresh, NEW_FAILURES, /## New\n\n```text\ncore --lib: standing::fresh\n/],
    [{ log: standing.log }, 1, /cut off before its end/],
    [
      { log: "error: could not compile `core`\n", exit: 101 },
      1,
      /could not compile/,
    ],
    [undefined, 1, /did not run/],
  ]) {
    const temp = folder({
      "2-rust": workspace,
      "5-loopback-standing": change,
      "6-core-library": core,
      "7-rust-libraries": libraries,
      "8-rust-docs": docs,
      "9-core-accounts": core,
      "10-loopback-other": workspace,
      "11-loopback-docs": docs,
    });
    const logDir = join(temp, "windows-unit-tests");
    mkdirSync(logDir);
    for (const file of readdirSync(temp).filter(
      (file) => file !== "windows-unit-tests",
    ))
      renameSync(join(temp, file), join(logDir, file));
    const summary = join(temp, "summary.md");
    const lists = join(temp, "known.txt");
    writeFileSync(lists, list);
    const output = spawnSync(
      "bash",
      [
        "-eu",
        "-c",
        run.replace(
          '--split "$RUNNER_TEMP/windows-unit-tests"',
          '--split "$RUNNER_TEMP/windows-unit-tests" "$LIST"',
        ),
      ],
      {
        cwd: root,
        encoding: "utf8",
        env: {
          ...process.env,
          ...job.env,
          LIST: lists,
          RUNNER_TEMP: temp,
          GITHUB_STEP_SUMMARY: summary,
        },
      },
    );
    assert.equal(output.status, status, output.stdout + output.stderr);
    assert.doesNotMatch(output.stderr, /Unknown Windows test part/);
    assert.match(output.stdout + readFileSync(summary, "utf8"), verdict);
  }
});

test("every new Windows receipt must have its own log and exit code", () => {
  const part = cargo(program("core --lib"));
  const additional = {
    "5-loopback-standing": part,
    "6-core-library": part,
    "7-rust-libraries": part,
    "8-rust-docs": part,
    "9-core-accounts": part,
    "10-loopback-other": part,
    "11-loopback-docs": part,
  };
  for (const [id, name] of [
    ["6-core-library", "core library"],
    ["7-rust-libraries", "other libraries"],
    ["8-rust-docs", "doctests"],
    ["9-core-accounts", "standing and paid sign-in"],
  ]) {
    for (const [change, reason] of [
      [undefined, "it did not run"],
      [{ log: part.log }, "it was cut off before its end"],
    ]) {
      const result = windowsTests(
        folder({ ...additional, [id]: change }),
        list,
        { split: true },
      );
      assert.equal(result.code, 1);
      assert.ok(result.text.includes(`test:rust (${name}): ${reason}`));
      assert.match(result.text, /gone names not judged/);
    }
  }
});

test("both full-gate loopback receipts reject missing, cut, unbuilt and newly failing programs", () => {
  const part = cargo(program("core --lib"));
  const docs = (failures = []) =>
    cargo(["   Doc-tests core", ...program("core --doc", failures).slice(1)]);
  const complete = {
    "5-loopback-standing": part,
    "6-core-library": part,
    "7-rust-libraries": part,
    "8-rust-docs": docs(),
    "9-core-accounts": part,
    "10-loopback-other": cargo(program("core --test adapter", [second])),
    "11-loopback-docs": docs(),
  };
  const judge = (pieces) => windowsTests(folder(pieces), list, { split: true });
  assert.equal(judge(complete).code, 0);
  for (const [id, target, fresh] of [
    [
      "10-loopback-other",
      "core --test adapter",
      cargo(program("core --test adapter", ["new_failure"])),
    ],
    ["11-loopback-docs", "core --doc", docs(["new_failure"])],
  ]) {
    for (const [change, reason] of [
      [undefined, "it did not run"],
      [{ log: complete[id].log }, "it was cut off before its end"],
      [
        { log: "error: could not compile `core`\n", exit: 101 },
        "could not compile",
      ],
    ]) {
      const result = judge({ ...complete, [id]: change });
      assert.equal(result.code, 1);
      assert.ok(result.text.includes(reason), result.text);
      assert.match(result.text, /gone names not judged/);
    }
    const result = judge({ ...complete, [id]: fresh });
    assert.equal(result.code, NEW_FAILURES);
    assert.ok(result.text.includes(target + ": new_failure"), result.text);
  }
});

test("the list is sorted and has no name twice", () => {
  const { known, flaky } = readList(readFileSync(LIST, "utf8"));
  assert.ok(known.size);
  for (const names of [[...known], [...flaky]])
    assert.deepEqual(names, names.toSorted());
  assert.throws(() => readList("core --lib: a\ncore --lib: a\n"), /repeated/);
  assert.throws(() => readList("a_name_without_its_program\n"), /wrong/);
});

test("the comparison covers every test script in `bun run test`", () => {
  const { scripts } = JSON.parse(
    readFileSync(new URL("package.json", root), "utf8"),
  );
  assert.deepEqual(
    scripts.test.split(" && ").filter((command) => command !== "bun run build"),
    parts.map((part) => `bun run ${part.script}`),
  );
});
