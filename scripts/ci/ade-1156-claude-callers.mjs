import { spawn } from "node:child_process";
import { closeSync, mkdirSync, openSync, readFileSync, writeFileSync } from "node:fs";

const allowedFeatures = ["sandbox", "test-loopback,sandbox"];
const features = process.argv[2];
if (!allowedFeatures.includes(features)) {
  throw new Error("Expected sandbox or test-loopback,sandbox");
}

const group = "ipc::control::tests::account_plan::standing::goes_on::";
const datedCases = [
  "a_passed_reset_needs_a_new_limits_answer_when_room_predates_the_stop",
  "room_read_after_a_dated_reset_does_not_need_another_limits_answer",
];
const rounds = 40;
const output = "probe-logs";
mkdirSync(output, { recursive: true });
const summaryPath = output + "/summary.json";
const results = [];

function readCase(log, name) {
  const fullName = group + name;
  const lines = log.split(/\r?\n/);
  const testLine = lines.find((line) => line.startsWith("test " + fullName + " ... "));
  const body = [];
  let inCase = false;
  let section;
  let listedVerdict;
  for (const line of lines) {
    if (line.startsWith("---- ")) {
      inCase = line === "---- " + fullName + " stdout ----";
      section = undefined;
      continue;
    }
    if (line === "successes:" || line === "failures:") {
      section = line;
      inCase = false;
      continue;
    }
    if (line === "    " + fullName && section) {
      listedVerdict = section === "successes:" ? "ok" : "FAILED";
    }
    if (inCase) body.push(line);
  }
  const status = listedVerdict ?? testLine?.match(/\b(ok|FAILED|ignored)\s*$/)?.[1] ?? "missing";
  const attempts = new Set();
  const frames = new Set();
  for (const line of body) {
    for (const match of line.matchAll(/"(probe_launch_attempt|probe_frame_sent)", "(\d+\/[^"]+)"/g)) {
      (match[1] === "probe_launch_attempt" ? attempts : frames).add(match[2]);
    }
  }
  return {
    name,
    status,
    launchAttempts: attempts.size,
    framesSent: frames.size,
    attempts: [...attempts],
    frames: [...frames],
    counts: body.filter((line) => line.startsWith("Stays ")),
  };
}

function runRound(fd) {
  return new Promise((resolve) => {
    const child = spawn(
      "cargo",
      [
        "test",
        "--locked",
        "-p",
        "ade-core",
        "--lib",
        "--features",
        features,
        "--",
        group,
        "--show-output",
        "--color",
        "never",
      ],
      { detached: true, stdio: ["ignore", fd, fd] },
    );
    let timedOut = false;
    let error;
    const deadline = setTimeout(() => {
      timedOut = true;
      // On these Unix runners the test binary and Cargo share a process group.
      if (child.pid !== undefined && child.exitCode === null && child.signalCode === null) {
        try {
          process.kill(-child.pid, "SIGKILL");
        } catch (failure) {
          if (failure.code !== "ESRCH") error = failure.message;
        }
      }
    }, 120_000);
    child.on("error", (failure) => {
      error = failure.message;
    });
    child.on("close", (status, signal) => {
      clearTimeout(deadline);
      resolve({ status, signal, timedOut, error });
    });
  });
}

let failed = false;
for (let round = 1; round <= rounds; round++) {
  const start = Date.now();
  const logPath = output + "/round-" + String(round).padStart(2, "0") + ".log";
  const fd = openSync(logPath, "w");
  let cargo;
  try {
    cargo = await runRound(fd);
  } finally {
    closeSync(fd);
  }

  const log = readFileSync(logPath, "utf8");
  const cases = datedCases.map((name) => readCase(log, name));
  const record = {
    round,
    elapsedMs: Date.now() - start,
    status: cargo.status,
    signal: cargo.signal,
    timedOut: cargo.timedOut,
    error: cargo.error,
    groupResult: log.split(/\r?\n/).findLast((line) => line.startsWith("test result: ")),
    cases,
  };
  console.log(JSON.stringify(record));
  results.push(record);
  writeFileSync(summaryPath, JSON.stringify(results, null, 2) + "\n");
  failed ||=
    cargo.status !== 0 ||
    cases.some(({ status, counts }) => status !== "ok" || counts.length < 2);
}
process.exitCode = failed ? 1 : 0;
