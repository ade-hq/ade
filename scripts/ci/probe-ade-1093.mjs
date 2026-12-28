import assert from "node:assert/strict";
import { readFileSync, writeFileSync } from "node:fs";
import { join } from "node:path";
import { requireEachTestOnce } from "./rust-tests.mjs";
import { countsOf, linesOf, programsOf } from "./windows-tests.mjs";

function cargoNames(path, listing) {
  const programs = programsOf(linesOf(readFileSync(path, "utf8")));
  assert.ok(programs.length, `${path}: no Cargo test programs`);
  return programs.flatMap((lines) => {
    const heading = lines[0].trim().replaceAll("\\", "/");
    const running = /^Running (.+) \((.+)\)$/.exec(heading);
    const binary = running?.[2]
      .split("/")
      .at(-1)
      .replace(/-[0-9a-f]+\.exe$/, ".exe");
    const target = running ? `${running[1]} (${binary})` : heading;
    if (running?.[1] === "tests/windows/hook_command.rs") {
      // Cargo runs this custom harness as a single program, even for --list.
      return [`${target}: the whole program`];
    }

    const names = (
      listing
        ? lines
        : lines.slice(
            0,
            lines.indexOf("failures:") < 0
              ? undefined
              : lines.indexOf("failures:"),
          )
    ).flatMap((line) => {
      const match = listing
        ? /^(.+): (?:test|benchmark)$/.exec(line)
        : /^test (.+) \.\.\. (?:ok|FAILED|ignored|bench)(?:[, :].*)?$/.exec(
            line,
          );
      return match ? [`${target}: ${match[1]}`] : [];
    });
    // These two tests use the same binary as their child process with --exact and
    // --nocapture. Its named result is mixed in with the outer Cargo run's output.
    if (!listing && running?.[1] === "tests/windows/ipc_lifetime.rs") {
      for (const child of [
        "windows_core_outlives_the_job_that_started_it",
        "windows_second_stop_waits_for_the_drain",
      ]) {
        const name = `${target}: ${child}`;
        if (names.indexOf(name) !== names.lastIndexOf(name))
          names.splice(names.indexOf(name), 1);
      }
    }
    const counts = countsOf(lines);
    const total = listing
      ? lines
          .findLast((line) => /^\d+ tests?, \d+ benchmarks?$/.test(line))
          ?.match(/\d+/g)
          .reduce((sum, count) => sum + Number(count), 0)
      : Number(counts.announced);
    assert.equal(
      names.length,
      total,
      `${path}: read ${names.length} names for ${target}, expected ${total}`,
    );
    if (!listing)
      assert.ok(counts.complete, `${path}: incomplete program ${target}`);
    return names;
  });
}

const [mode, folder, ...parts] = process.argv.slice(2);
const file = (part, suffix) => join(folder, `${part}.${suffix}`);
if (mode === "collect") {
  for (const part of parts) {
    const baseline = cargoNames(file(part, "list"), true);
    writeFileSync(file(part, "expected"), `${baseline.sort().join("\n")}\n`);
    if (part !== "whole-loopback") {
      const names = cargoNames(file(part, "log"), false);
      writeFileSync(file(part, "names"), `${names.sort().join("\n")}\n`);
    }
  }
} else {
  assert.equal(mode, "compare");
  const read = (part, suffix) =>
    readFileSync(file(part, suffix), "utf8").split("\n").filter(Boolean);
  for (const [baseline, ...shards] of [
    ["2-rust", "2-rust"],
    ["4-desktop", "4-desktop"],
    ["whole-loopback", "3-loopback", "5-loopback-standing"],
  ]) {
    const whole = read(baseline, "expected");
    const ran = Object.fromEntries(
      shards.map((part) => {
        const selected = read(part, "expected");
        const executed = read(part, "names");
        requireEachTestOnce(selected, { [part]: executed });
        return [part, executed];
      }),
    );
    requireEachTestOnce(whole, ran);
    console.log(
      `${baseline}: ${whole.length} names, ${Object.entries(ran)
        .map(([part, names]) => `${part}=${names.length}`)
        .join(", ")}`,
    );
  }
}
