import { fork, spawn } from "node:child_process";
import { once } from "node:events";
import { closeSync, fsyncSync, openSync, readFileSync, writeSync } from "node:fs";
import { mkdtemp, rm } from "node:fs/promises";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { fileURLToPath } from "node:url";

const testName =
  "ipc::control::tests::account_plan::standing::stopped_work::own_stops::an_agent_whose_client_keeps_failing_on_the_second_account_comes_back_after_the_reset";
const sampleBytes = 4096;
const slowMs = 300;
const cadenceMs = 1000;

if (
  process.platform !== "win32" ||
  process.env.GITHUB_ACTIONS !== "true" ||
  process.env.RUNNER_ENVIRONMENT !== "github-hosted" ||
  !/^D:\\/i.test(tmpdir())
) {
  throw new Error("The probe requires the hosted Windows test volume");
}

function sampleDisk(path) {
  const file = openSync(path, "wx");
  const data = Buffer.alloc(sampleBytes);
  let nextSample;
  process.on("message", (message) => {
    if (message !== "stop") return;
    clearTimeout(nextSample);
    closeSync(file);
    process.disconnect();
  });
  function sample() {
    const at = Date.now();
    const start = performance.now();
    process.send({ at, state: "writing" });
    data[0] += 1;
    if (writeSync(file, data, 0, data.length, 0) !== data.length) {
      throw new Error("The clock did not write a full sample");
    }
    fsyncSync(file);
    const ms = performance.now() - start;
    process.send({ at, state: "written", ms });
    nextSample = setTimeout(sample, Math.max(0, cadenceMs - ms));
  }
  sample();
}

async function measure(executable, enabled, round) {
  const begin = performance.now();
  const folder = enabled ? await mkdtemp(join(tmpdir(), "ade-disk-clock-")) : null;
  const clock = enabled
    ? fork(fileURLToPath(import.meta.url), ["sample", join(folder, "sample")], {
        stdio: ["ignore", "ignore", "inherit", "ipc"],
      })
    : null;
  let currentWrite;
  let completed = 0;
  let slowWrites = 0;
  let maxMs = 0;
  let clockError;
  clock?.on("error", (error) => {
    clockError = error.code ?? error.name;
  });
  const stopped = clock ? once(clock, "exit") : null;
  // Observe a rejected child launch even if it happens while the test still runs.
  stopped?.catch(() => {});
  clock?.on("message", ({ at, state, ms }) => {
    if (state === "writing") {
      currentWrite = at;
      return;
    }
    currentWrite = undefined;
    completed += 1;
    maxMs = Math.max(maxMs, ms);
    if (ms > slowMs) {
      slowWrites += 1;
      console.log(
        `Disk write round=${round} UTC=${new Date(at).toISOString()} ms=${ms.toFixed(1)}`,
      );
    }
  });

  const workloadStart = performance.now();
  const child = spawn(executable, ["--exact", testName], {
    stdio: ["ignore", "pipe", "inherit"],
    windowsHide: true,
  });
  let output = "";
  child.stdout.setEncoding("utf8");
  child.stdout.on("data", (chunk) => {
    output += chunk;
    process.stdout.write(chunk);
  });
  let exit;
  let workloadMs;
  try {
    [exit] = await once(child, "close");
    workloadMs = performance.now() - workloadStart;
  } finally {
    if (clock?.connected) clock.send("stop", () => {});
    if (clock) {
      const stopAt = setTimeout(() => clock.kill(), 750);
      try {
        const [code] = await stopped;
        if (code !== 0) clockError ??= "sampler did not stop cleanly";
      } catch (error) {
        clockError ??= error.code ?? error.name;
      } finally {
        clearTimeout(stopAt);
      }
      await rm(folder, { recursive: true, force: true });
    }
  }
  const total = performance.now() - begin;
  if (currentWrite !== undefined) {
    console.log(`Disk write still in flight UTC=${new Date(currentWrite).toISOString()}`);
  }
  const passed = exit === 0 && /test result: ok\. 1 passed; 0 failed;/.test(output);
  console.log(
    `Trial ${round}: clock=${enabled ? "on" : "off"} total_ms=${total.toFixed(1)} workload_ms=${workloadMs.toFixed(1)} writes=${completed} slow=${slowWrites} max_ms=${maxMs.toFixed(1)} passed=${passed}`,
  );
  if (!passed || (enabled && (clockError || completed === 0))) {
    throw new Error(clockError ?? "The trial did not exercise the case and the clock");
  }
  return total;
}

if (process.argv[2] === "sample") {
  sampleDisk(process.argv[3]);
} else {
  const binaries = readFileSync(process.argv[2], "utf8")
    .trim()
    .split(/\r?\n/)
    .map((line) => JSON.parse(line))
    .filter(
      (record) =>
        record.reason === "compiler-artifact" &&
        record.target.name === "ade_core" &&
        record.profile.test &&
        record.executable,
    );
  if (binaries.length !== 1) throw new Error("Expected one core-library test executable");
  console.log(`Measuring ${testName}`);
  const executable = binaries[0].executable;
  const firstOff = await measure(executable, false, 1);
  const firstOn = await measure(executable, true, 2);
  const secondOn = await measure(executable, true, 3);
  const secondOff = await measure(executable, false, 4);
  const firstDelta = firstOn - firstOff;
  const secondDelta = secondOn - secondOff;
  console.log(
    `Clock-on minus clock-off seconds: first=${(firstDelta / 1000).toFixed(3)} second=${(secondDelta / 1000).toFixed(3)} mean=${((firstDelta + secondDelta) / 2000).toFixed(3)}`,
  );
}
