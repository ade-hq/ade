// Run a Windows test command beside a disposable disk sampler, then report
// observed timing overlaps without changing how the tests are judged.
import { fork, spawn } from "node:child_process";
import { once } from "node:events";
import { existsSync, readFileSync } from "node:fs";
import { appendFile, open } from "node:fs/promises";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { setTimeout as delay } from "node:timers/promises";
import { fileURLToPath, pathToFileURL } from "node:url";
import { linesOf } from "./windows-tests.mjs";

const script = fileURLToPath(import.meta.url);
const slowMs = 300;
const cycleMs = 1000;
const snapshotMs = 10_000;

// This child owns every clock write, including the diagnostic journal.
// Losing the parent's IPC handle also stops it on a Windows step cutoff.
export async function sampleDisk(stem, sync = (file) => file.sync()) {
  process.once("disconnect", () => process.kill(process.pid, "SIGKILL"));
  const append = (record) =>
    appendFile(`${stem}.disk.jsonl`, JSON.stringify(record) + "\n");
  try {
    const file = await open(
      join(tmpdir(), `ade-disk-clock-${process.pid}`),
      "wx",
    );
    const bytes = Buffer.alloc(4096);
    await append({ kind: "start", at: Date.now(), pid: process.pid });
    let lastSnapshot = 0;
    let count = 0;
    let max = 0;
    for (;;) {
      const at = Date.now();
      const started = performance.now();
      process.send({ kind: "write", at });
      let pending;
      const slow = setTimeout(() => {
        pending = append({ kind: "pending", at }).catch(() => {});
      }, slowMs);
      try {
        bytes[0] += 1;
        const { bytesWritten } = await file.write(bytes, 0, bytes.length, 0);
        if (bytesWritten !== bytes.length) throw new Error("short write");
        await sync(file);
      } finally {
        clearTimeout(slow);
      }
      const ms = Math.ceil(performance.now() - started);
      const until = Date.now();
      count += 1;
      max = Math.max(max, ms);
      process.send({ kind: "done", count, max });
      await pending;
      if (ms > slowMs) await append({ kind: "slow", at, ms });
      if (until - lastSnapshot >= snapshotMs || pending || ms > slowMs) {
        await append({ kind: "progress", until, count, max });
        lastSnapshot = until;
      }
      await delay(Math.max(0, cycleMs - (performance.now() - started)));
    }
  } catch {
    await append({ kind: "failed" }).catch(() => {});
    process.send({ kind: "failed" });
    process.disconnect();
  }
}

export async function runWithDiskClock(
  stem,
  command,
  args,
  samplerProgram = script,
) {
  let sampler;
  let broken = false;
  let pending;
  let count = 0;
  let max = 0;
  try {
    sampler = fork(samplerProgram, ["sample", stem], {
      stdio: ["ignore", "ignore", "ignore", "ipc"],
      windowsHide: true,
    });
    sampler.on("error", () => {
      broken = true;
    });
    sampler.on("exit", () => {
      broken = true;
    });
    sampler.on("message", (message) => {
      if (message.kind === "write") pending = message.at;
      if (message.kind === "done") {
        pending = undefined;
        ({ count, max } = message);
      }
      if (message.kind === "failed") broken = true;
    });
  } catch {
    broken = true;
  }

  try {
    const test = spawn(command, args, { stdio: "inherit", windowsHide: true });
    const [exit] = await once(test, "close");
    return exit ?? 1;
  } finally {
    const hung = pending !== undefined && Date.now() - pending >= slowMs;
    if (broken || hung || !count) {
      console.log(`${stem}: disk clock no data`);
    } else {
      console.log(
        `${stem}: disk clock sampled ${count} writes, longest ${max} ms`,
      );
    }
    // Terminate the child even if its filesystem request has not returned.
    // The ChildProcess handle stays referenced until the OS reports exit.
    if (sampler?.connected) sampler.disconnect();
    sampler?.kill("SIGKILL");
  }
}

const utc = (ms) => new Date(ms).toISOString();

function readJournal(stem) {
  const path = `${stem}.disk.jsonl`;
  if (!existsSync(path)) return [];
  return readFileSync(path, "utf8")
    .split("\n")
    .flatMap((line) => {
      try {
        return [JSON.parse(line)];
      } catch {
        // A killed sampler can leave a partial final record.
        return [];
      }
    });
}

function failureBlocks(log) {
  const blocks = [];
  let block;
  for (const line of linesOf(log)) {
    if (/^---- \S.* (stdout|stderr) ----$/.test(line)) {
      block = [line];
      blocks.push(block);
    } else if (/^(failures:|test result:)/.test(line)) {
      block = undefined;
    } else {
      block?.push(line);
    }
  }
  return blocks.filter((lines) =>
    lines.some((line) => line.includes("panicked at")),
  );
}

function caseTimes(block) {
  const text = block.join("\n");
  const stop = [...text.matchAll(/core_stopping_utc_ms=(\d{13})\b/g)].at(-1);
  const over = text.match(/\bover at (\d+) ms\b/);
  if (stop && over) {
    const from = Number(stop[1]);
    return [from, from + Number(over[1])];
  }
  const record = text.match(/\bat (\d{13}), episodes .* history ([^\r\n]*)/);
  if (!record) return undefined;
  const at = Number(record[1]);
  const history = [...record[2].matchAll(/@(\d{13})\b/g)].map((entry) =>
    Number(entry[1]),
  );
  return [Math.min(at, ...history), at];
}

function printIntervals(records, range) {
  const start = records.find((record) => record.kind === "start");
  const progress = records.findLast((record) => record.kind === "progress");
  const from = range ? range[0] - 30_000 : -Infinity;
  const until = range ? range[1] : Infinity;
  const slow = records.filter((record) => record.kind === "slow");
  const pending = records.findLast((record) => record.kind === "pending");
  let showed = false;
  for (const { at, ms } of slow) {
    if (at <= until && at + ms >= from) {
      console.log(`Slow write: ${utc(at)} to ${utc(at + ms)}, ${ms} ms`);
      showed = true;
    }
  }
  if (
    pending &&
    pending.at <= until &&
    (!progress || pending.at >= progress.until)
  ) {
    console.log(
      `Write still in flight from ${utc(pending.at)}, no data for its end`,
    );
    showed = true;
  }
  if (
    !start ||
    !progress ||
    records.some((record) => record.kind === "failed") ||
    (range && (start.at > range[0] || progress.until < range[1]))
  ) {
    console.log("Disk clock: no data for the full interval");
  } else if (!showed) {
    console.log("Disk clock: no slow sample in the recorded interval");
  }
}

function report(stem) {
  const exit = `${stem}.exit`;
  if (existsSync(exit) && readFileSync(exit, "utf8").trim() === "0") return;
  const records = readJournal(stem);
  const log = `${stem}.log`;
  const blocks = existsSync(log)
    ? failureBlocks(readFileSync(log, "utf8"))
    : [];
  console.log(`Windows disk clock for ${stem}`);
  if (!blocks.length) {
    console.log("Shard-level disk timeline");
    printIntervals(records);
  }
  for (const block of blocks) {
    console.log(block.join("\n").trimEnd());
    const range = caseTimes(block);
    console.log(
      range
        ? `Case steps: ${utc(range[0])} to ${utc(range[1])} UTC, with the preceding 30 seconds`
        : "Shard-level disk timeline, no case timestamps",
    );
    printIntervals(records, range);
  }
}

if (
  process.argv[1] &&
  import.meta.url === pathToFileURL(process.argv[1]).href
) {
  const [mode, stem, command, ...args] = process.argv.slice(2);
  if (mode === "sample") {
    await sampleDisk(stem);
  } else if (mode === "run") {
    process.exitCode = await runWithDiskClock(stem, command, args);
  } else if (mode === "report") {
    for (const part of process.argv.slice(3)) report(part);
  }
}
