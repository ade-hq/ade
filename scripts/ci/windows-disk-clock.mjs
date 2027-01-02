// Run a Windows test command beside a disposable disk sampler, then report
// observed timing overlaps without changing how the tests are judged.
import { fork, spawn } from "node:child_process";
import { once } from "node:events";
import { existsSync, readFileSync } from "node:fs";
import { appendFile, open } from "node:fs/promises";
import { tmpdir } from "node:os";
import { basename, dirname, join } from "node:path";
import { setTimeout as delay } from "node:timers/promises";
import { fileURLToPath, pathToFileURL } from "node:url";
import {
  LIST,
  linesOf,
  programsOf,
  readList,
  readPart,
  readProgram,
  splitParts,
} from "./windows-tests.mjs";

const script = fileURLToPath(import.meta.url);
const slowMs = 300;
const cycleMs = 1000;
const snapshotMs = 10_000;
const samplerStopMs = 10_000;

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
      process.send({ kind: "done", count });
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
  let samplerExited;
  let broken = false;
  let pending;
  let count = 0;
  try {
    sampler = fork(samplerProgram, ["sample", stem], {
      stdio: ["ignore", "ignore", "ignore", "ipc"],
      windowsHide: true,
    });
    sampler.on("error", () => {
      broken = true;
    });
    samplerExited = new Promise((resolve) => {
      sampler.once("exit", () => {
        broken = true;
        resolve(true);
      });
    });
    sampler.on("message", (message) => {
      if (message.kind === "write") pending = message.at;
      if (message.kind === "done") {
        pending = undefined;
        count = message.count;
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
    let noData = broken || hung || !count;
    let stillAlive;
    if (sampler?.pid !== undefined) {
      try {
        if (sampler.connected) sampler.disconnect();
        sampler.kill("SIGKILL");
      } catch {
        noData = true;
      }
      let timer;
      const stopped = await Promise.race([
        samplerExited,
        new Promise((resolve) => {
          timer = setTimeout(() => resolve(false), samplerStopMs);
        }),
      ]);
      clearTimeout(timer);
      if (!stopped) {
        stillAlive = sampler.pid;
        sampler.unref();
      }
    }
    if (stillAlive !== undefined) {
      console.log(
        `${stem}: disk clock no data, sampler PID ${stillAlive} did not exit within 10 s`,
      );
    } else if (noData) {
      console.log(`${stem}: disk clock no data`);
    }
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

function failureBlocks(lines) {
  const blocks = new Map();
  let block;
  for (const line of lines) {
    const header = line.match(/^---- (\S.*) (?:stdout|stderr) ----$/);
    if (header) {
      block = [line];
      const name = header[1];
      const previous = blocks.get(name) ?? [];
      previous.push(block);
      blocks.set(name, previous);
    } else if (/^(failures:|test result:)/.test(line)) {
      block = undefined;
    } else {
      block?.push(line);
    }
  }
  return blocks;
}

function caseTimes(block) {
  const text = block.join("\n");
  const stop = [
    ...text.matchAll(/\bover at (\d+) ms; core_stopping_utc_ms=(\d{13})\b/g),
  ].at(-1);
  if (stop) {
    const from = Number(stop[2]);
    return [from, from + Number(stop[1])];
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
  const recordedFrom = start && utc(start.at);
  const recordedUntil = progress && utc(progress.until);
  if (recordedFrom && recordedUntil) {
    console.log(`Disk clock recorded: ${recordedFrom} to ${recordedUntil} UTC`);
  }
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
  if (!recordedFrom || !recordedUntil) {
    console.log("Disk clock: no data for the full interval");
    return;
  }

  if (!range) {
    const slowFree = showed
      ? ""
      : `no slow write between ${recordedFrom} and ${recordedUntil} UTC; `;
    console.log(`Disk clock: ${slowFree}no data after ${recordedUntil} UTC`);
    return;
  }

  const missingStart = start.at > from;
  const missingEnd =
    progress.until < until ||
    records.some((record) => record.kind === "failed");
  if (missingStart)
    console.log(`Disk clock: no data before ${recordedFrom} UTC`);
  if (missingEnd) console.log(`Disk clock: no data after ${recordedUntil} UTC`);
  if (!showed && !missingStart && !missingEnd) {
    console.log("Disk clock: no slow write in the requested interval");
  }
}

function report(stem) {
  const part = splitParts.find(({ id }) => id === basename(stem));
  if (!part) throw new Error(`Unknown Windows test part: ${stem}`);
  const { failures, problems } = readPart(dirname(stem), part);
  const { known, flaky } = readList(readFileSync(LIST, "utf8"));
  const fresh = new Set(
    failures.filter((name) => !known.has(name) && !flaky.has(name)),
  );
  if (!fresh.size && !problems.length) return;

  const records = readJournal(stem);
  const log = `${stem}.log`;
  console.log(`Windows disk clock for ${stem}`);
  for (const problem of problems) console.log(`${part.script}: ${problem}`);
  if (
    !existsSync(`${stem}.exit`) ||
    problems.includes("it was cut off before its end")
  ) {
    console.log("Shard-level disk timeline");
    printIntervals(records);
  }
  if (!fresh.size || !existsSync(log)) return;
  for (const program of programsOf(linesOf(readFileSync(log, "utf8")))) {
    const { rerun, failures = [] } = readProgram(program);
    if (!rerun) continue;
    const blocks = failureBlocks(program);
    for (const failure of failures) {
      if (!fresh.delete(failure)) continue;
      console.log(failure);
      const name = failure.slice(rerun.length + 2);
      const block = blocks.get(name)?.flat() ?? [];
      if (block.length) console.log(block.join("\n").trimEnd());
      const range = caseTimes(block);
      if (range) {
        console.log(
          `Case steps: ${utc(range[0])} to ${utc(range[1])} UTC, with the preceding 30 seconds`,
        );
        printIntervals(records, range);
      } else {
        console.log("Disk clock: no case timestamps");
      }
    }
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
