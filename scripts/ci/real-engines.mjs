#!/usr/bin/env node
// Runs the #[ignore] tests that install a pinned model engine and start it, for
// real-engines.yml:
//   node scripts/ci/real-engines.mjs plan             chooses the systems to run
//   node scripts/ci/real-engines.mjs run <system>     runs the tests of one system
import { execFileSync, spawn } from "node:child_process";
import { appendFileSync } from "node:fs";
import { pathToFileURL } from "node:url";

// A new real test needs a line here; the fixture refuses a `real_` test under
// crates/ade-core/src/local_models without one.
export const tests = [
  {
    engine: "Ollama",
    name: "local_models::managed::tests::real_pinned_install_and_serve",
    systems: ["linux"],
  },
  {
    engine: "Ollama",
    name: "local_models::managed::tests::real_pinned_install_and_serve_on_macos_and_windows",
    systems: ["macos", "windows"],
  },
  {
    engine: "llama.cpp",
    name: "local_models::llama::tests::real_small_pinned_gguf_streams_an_answer_on_the_cpu",
    systems: ["linux", "macos", "windows"],
  },
];
export const systems = { linux: "Linux", macos: "macOS", windows: "Windows" };

// The engines' pinned versions are constants in the first folder.
export const paths = [
  "crates/ade-core/src/local_models",
  ".github/workflows/real-engines.yml",
  "scripts/ci/real-engines.mjs",
];

export const testsOf = (system) =>
  tests.filter((test) => test.systems.includes(system));

/** Whether each system runs. Only a push of a full/ ref asks what changed. */
export function plan(event, changed) {
  const wanted = event !== "push" || changed.length > 0;
  return Object.fromEntries(
    Object.keys(systems).map((system) => [
      system,
      wanted && testsOf(system).length > 0,
    ]),
  );
}

/**
 * Why a test is red, from its output and how cargo ended (an exit code or a
 * signal); nothing when one test passed and cargo ended with 0. The first panic
 * decides: its message holds the engine's own failure or the assertion.
 */
export function verdict(output, exit) {
  if (/^test result: ok\. 1 passed/m.test(output))
    return exit === 0
      ? ""
      : `The test reported a pass, but cargo ended with ${exit}`;
  const panic = /panicked at [^\n]*\n([^\n]*)/.exec(output)?.[1];
  if (panic === undefined)
    return "The test did not run: it did not compile, its name is not known, or it was stopped";
  const failure = /\bSome\((\w+)/.exec(panic)?.[1];
  if (["Download", "DigestMismatch"].includes(failure))
    return `Download failed: ${panic}`;
  // The deadline covers the download, the unpacking and the installation.
  if (/install finished: Elapsed/.test(panic))
    return `The installation timed out: ${panic}`;
  if (
    ["Process", "Readiness"].includes(failure) ||
    /started: Elapsed/.test(panic)
  )
    return `The engine did not start: ${panic}`;
  if (failure) return `The package could not be installed: ${panic}`;
  return `Wrong answer, or a wrong state after it: ${panic}`;
}

function runTest(name) {
  return new Promise((resolve) => {
    const child = spawn(
      "cargo",
      [
        ..."test --locked -p ade-core --lib --".split(" "),
        ..."--ignored --exact --nocapture".split(" "),
        name,
      ],
      { stdio: ["ignore", "pipe", "pipe"] },
    );
    let output = "";
    for (const [from, to] of [
      [child.stdout, process.stdout],
      [child.stderr, process.stderr],
    ])
      from.setEncoding("utf8").on("data", (text) => {
        output += text;
        to.write(text);
      });
    child.on("error", (error) => resolve([String(error), "no start"]));
    child.on("close", (code, signal) => resolve([output, code ?? signal]));
  });
}

function summarize(line) {
  console.log(line);
  if (process.env.GITHUB_STEP_SUMMARY)
    appendFileSync(process.env.GITHUB_STEP_SUMMARY, `${line}\n\n`);
}

if (
  process.argv[1] &&
  import.meta.url === pathToFileURL(process.argv[1]).href
) {
  const [command, system] = process.argv.slice(2);
  if (command === "plan") {
    const event = process.env.GITHUB_EVENT_NAME;
    // The whole branch against its merge base with main, as in strata-packages.yml.
    const changed =
      event === "push"
        ? execFileSync(
            "git",
            ["diff", "--name-only", "origin/main...HEAD", "--", ...paths],
            { encoding: "utf8" },
          )
            .split("\n")
            .filter(Boolean)
        : [];
    const chosen = plan(event, changed);
    for (const [id, title] of Object.entries(systems)) {
      const count = testsOf(id).length;
      summarize(
        `${title}: ${chosen[id] ? `runs ${count} real test(s)` : count ? "not run, the local models did not change" : "not run, there is no real test for it yet"}`,
      );
      appendFileSync(process.env.GITHUB_OUTPUT, `${id}=${chosen[id]}\n`);
    }
  } else if (command === "run" && testsOf(system).length) {
    // Each test runs whatever the one before it did.
    for (const { engine, name } of testsOf(system)) {
      const reason = verdict(...(await runTest(name)));
      if (reason) {
        console.log(
          `::error title=${engine} on ${systems[system]}::${reason} (${name})`,
        );
        process.exitCode = 1;
      }
      summarize(
        `**${engine} on ${systems[system]}**: ${reason || "installed, started and answered"} (\`${name}\`)`,
      );
    }
  } else {
    console.error(
      `usage: real-engines.mjs plan | run <system with a real test>`,
    );
    process.exit(64);
  }
}
