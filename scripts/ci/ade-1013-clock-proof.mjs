import assert from "node:assert/strict";
import { spawnSync } from "node:child_process";
import {
  copyFileSync,
  existsSync,
  mkdirSync,
  readFileSync,
  rmSync,
  writeFileSync,
} from "node:fs";
import { dirname, resolve } from "node:path";
import { setTimeout as delay } from "node:timers/promises";
import { fileURLToPath } from "node:url";
import { runWithDiskClock, sampleDisk } from "./windows-disk-clock.mjs";
import { LIST, windowsTests } from "./windows-tests.mjs";

const own = fileURLToPath(import.meta.url);
const diskClock = fileURLToPath(
  new URL("./windows-disk-clock.mjs", import.meta.url),
);
const [mode, scene] = process.argv.slice(2);
const stem = (name) => `out/${name}/2-rust`;
const knownCase =
  "ipc::websocket::tests::websocket_hello_checks_origin_token_and_version";
const redCase = "ipc::websocket::tests::controlled_red";
const list = readFileSync(LIST, "utf8");

const runCase = (name, filter) => [
  "-c",
  'set +e\ncargo test --offline --manifest-path out/clock-fixture/Cargo.toml --workspace --lib --no-fail-fast -- "$1" 2>&1 | tee -i "$0.log"\n' +
    'result=${PIPESTATUS[0]}\nprintf "%s\\n" "$result" > "$0.exit"\nexit "$result"',
  stem(name),
  filter,
];

function run(command, args) {
  const result = spawnSync(command, args, { encoding: "utf8" });
  if (result.error) throw result.error;
  return result;
}

function diagnostic(name) {
  const report = run(process.execPath, [diskClock, "report", stem(name)]);
  assert.equal(report.status, 0, report.stderr);
  process.stdout.write(report.stdout);
  return report.stdout;
}

function prepareComparison(name) {
  const folder = dirname(stem(name));
  for (const part of ["3-loopback", "4-desktop"]) {
    copyFileSync(`${stem("green")}.log`, `${folder}/${part}.log`);
    writeFileSync(`${folder}/${part}.exit`, "0\n");
  }
  writeFileSync(`${folder}/1-ui.log`, "");
  writeFileSync(`${folder}/1-ui.exit`, "0\n");
  writeFileSync(
    `${folder}/1-ui.json`,
    JSON.stringify({
      numPassedTests: 1,
      testResults: [
        { name: "fixture", status: "passed", assertionResults: [] },
      ],
    }),
  );
  return folder;
}

if (mode === "sample") {
  let writes = 0;
  await sampleDisk(scene, async (file) => {
    const label = process.env.ADE_CLOCK_PROBE_SCENE;
    writes += 1;
    if (label === "breaks" && writes === 2)
      throw new Error("controlled flush failure");
    if (label === "hangs" || label === "cutoff") await new Promise(() => {});
    if (label === "slow-red") await delay(420);
    await file.sync();
  });
} else if (mode === "scene") {
  mkdirSync(dirname(stem(scene)), { recursive: true });
  const filters = {
    "slow-red": redCase,
    "no-evidence": redCase,
    breaks: redCase,
    "known-only": knownCase,
    "known-and-new": "ipc::websocket::tests::",
    cutoff: "waiting_for_cutoff",
  };
  const args = runCase(scene, filters[scene] ?? "controlled_green");
  process.env.ADE_CLOCK_PROBE_SCENE = scene;
  if (scene === "cutoff") {
    process.env.ADE_CLOCK_CAPTURE = resolve(
      "scripts/ci/ade-1013-clock-processes.ps1",
    );
    process.env.ADE_CLOCK_PROCESS_SNAPSHOT = resolve(
      "out/cutoff/processes.json",
    );
  }
  process.exitCode =
    scene === "no-evidence"
      ? spawnSync("bash", args, { stdio: "inherit" }).status
      : await runWithDiskClock(
          stem(scene),
          "bash",
          args,
          scene === "no-start" ? `${own}.absent` : own,
        );
} else if (mode === "bash-path") {
  mkdirSync("out/bash-path", { recursive: true });
  const result = run(process.execPath, [
    diskClock,
    "run",
    "out/bash-path/2-rust",
    "bash",
    "-c",
    'exe="$BASH"; [[ "$exe" == *.exe ]] || exe="$exe.exe"; test -f "$exe" && printf "Node spawned bash from: " && cygpath -aw -- "$exe"',
  ]);
  process.stdout.write(result.stdout);
  assert.equal(result.status, 0, result.stderr);
  assert.match(
    result.stdout,
    /Node spawned bash from: [^\r\n]+[\\/]Git[\\/](?:usr[\\/])?bin[\\/]bash\.exe/i,
  );
} else if (mode === "cases") {
  const scenes = [
    ["slow-red", 101, false, /Slow write: .*?, (\d+) ms/],
    ["no-evidence", 101, false, /Disk clock: no data/],
    ["no-start", 0, true, null],
    ["breaks", 101, true, /Disk clock: no data/],
    ["hangs", 0, true, null],
    ["green", 0, false, null],
    ["known-only", 101, false, null],
    ["known-and-new", 101, false, /Case steps: /],
  ];
  for (const [name, exit, noData, detail] of scenes) {
    const result = run(process.execPath, [own, "scene", name]);
    process.stdout.write(result.stdout);
    process.stderr.write(result.stderr);
    assert.equal(result.status, exit, `${name}: test command's exit`);
    assert.equal(
      readFileSync(`${stem(name)}.exit`, "utf8").trim(),
      String(exit),
    );
    const clockMessage = /disk clock no data/;
    if (noData) assert.match(result.stdout, clockMessage, name);
    else assert.doesNotMatch(result.stdout, clockMessage, name);
    const original = readFileSync(`${stem(name)}.log`, "utf8");
    assert.doesNotMatch(original, clockMessage);

    const report = diagnostic(name);
    if (detail) {
      assert.match(original, /deliberate assertion/);
      assert.match(report, /deliberate assertion/);
      assert.match(report, /Case steps: /);
      assert.doesNotMatch(report, /Shard-level disk timeline/);
      assert.match(report, detail, name);
      if (name === "slow-red") {
        assert.ok(Number(report.match(detail)[1]) >= 420);
        const stops = [
          ...original.matchAll(
            /over at (\d+) ms; core_stopping_utc_ms=(\d{13})/g,
          ),
        ];
        assert.equal(stops.length, 2);
        const [, duration, began] = stops[1];
        const from = new Date(Number(began)).toISOString();
        const until = new Date(Number(began) + Number(duration)).toISOString();
        assert.ok(
          report.includes(`Case steps: ${from} to ${until} UTC`),
          `wrong range for the second stop report: ${report}`,
        );
        console.log(
          "two stop reports: range uses the paired time and duration of the second",
        );
      }
    } else {
      assert.equal(report, "", name);
    }
    if (name === "known-only" || name === "known-and-new") {
      assert.ok(original.includes(knownCase), name);
      assert.ok(!report.includes(knownCase), name);
      assert.doesNotMatch(report, /known assertion/);
      const assessment = windowsTests(prepareComparison(name), list);
      assert.equal(
        assessment.code,
        name === "known-only" ? 0 : 1,
        assessment.text,
      );
      assert.ok(assessment.failures.includes(`ade-core --lib: ${knownCase}`));
    }
    console.log(`${name}: test exit=${exit}, diagnostic verified`);
  }

  const name = "missing-wrapper";
  mkdirSync(dirname(stem(name)), { recursive: true });
  const comparison = prepareComparison(name);
  copyFileSync(`${stem("green")}.log`, `${stem(name)}.log`);
  copyFileSync(`${stem("green")}.exit`, `${stem(name)}.exit`);
  assert.equal(windowsTests(comparison, list).code, 0);

  rmSync(`${stem(name)}.log`);
  rmSync(`${stem(name)}.exit`);
  const absent = run(process.execPath, [
    `${diskClock}.absent`,
    "run",
    stem(name),
    "bash",
    ...runCase(name, "controlled_green"),
  ]);
  assert.notEqual(absent.status, 0);
  assert.match(absent.stderr, /MODULE_NOT_FOUND/);
  assert.equal(existsSync(`${stem(name)}.exit`), false);
  assert.equal(existsSync(`${stem(name)}.log`), false);
  const rejected = windowsTests(comparison, list);
  assert.equal(rejected.code, 1);
  assert.match(rejected.text, /test:rust: it did not run/);
  assert.match(diagnostic(name), /Shard-level disk timeline/);
  console.log("missing-wrapper: comparison rejects the absent test result");
} else if (mode === "cutoff-report") {
  assert.equal(existsSync(`${stem("cutoff")}.exit`), false);
  const report = diagnostic("cutoff");
  assert.match(report, /test:rust: it was cut off before its end/);
  assert.match(report, /Shard-level disk timeline/);
  assert.match(report, /Write still in flight from .*no data for its end/);
} else if (mode === "policy") {
  const path = ".github/workflows/gate.yml";
  const before = readFileSync(path, "utf8");
  const keep = 'echo "${PIPESTATUS[0]}" > out/2-rust.exit';
  const lost = 'echo "$?" > out/2-rust.exit';
  assert.equal(before.split(keep).length, 2);
  const check = () =>
    run(process.execPath, ["scripts/check-policy.mjs", "workflows"]);
  const current = check();
  assert.equal(current.status, 0, current.stderr);
  console.log("Policy passes with the test command's exit code");
  try {
    writeFileSync(path, before.replace(keep, lost));
    const control = check();
    assert.notEqual(control.status, 0);
    process.stderr.write(control.stderr);
    assert.match(
      control.stderr,
      /native must run each of its Windows suites once and keep its log and exit code/,
    );
    console.log(
      "Policy rejects the wrapper that records tee's exit instead of the test exit",
    );
  } finally {
    writeFileSync(path, before);
  }
}
