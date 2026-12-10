import { readFileSync } from "node:fs";
import { join } from "node:path";

const [kind, directory, mode] = process.argv.slice(2);
const load = (file) => readFileSync(join(directory, file), "utf8").trim();
const numbers = (values) => {
  values.sort((a, b) => a - b);
  const p = (q) => values[Math.max(0, Math.ceil(values.length * q) - 1)];
  return [values.length, p(0.5), p(0.95), p(1)];
};

switch (kind) {
  case "ipc":
    console.log("mode\top\tcore_elapsed_ms\tok");
    for (const line of load("core-trace.ndjson").split("\n")) {
      const frame = JSON.parse(line);
      if (frame.marker !== "request.finished") continue;
      const { op, elapsed_ms, error } = JSON.parse(frame.tag);
      console.log([mode, op, elapsed_ms, !error].join("\t"));
    }
    break;
  case "io": {
    const from = Number(load("quiet-start"));
    const middle = Number(load("active-start"));
    const end = Number(load("active-end"));
    console.log("phase\tphase_seconds\tfrom_phase_ms\tsyscall\tfile\tbytes\twall_us");
    const calls = new Map();
    for (const line of load("sqlite.strace").split("\n")) {
      const call = line.match(/^(\d+)\s+(\d+\.\d+) (pread64|pwrite64|fdatasync|fsync)\(\d+<[^>]*\/(ade\.sqlite3(?:-wal|-shm)?)>/);
      const resumed = line.match(/^(\d+)\s+\d+\.\d+ <\.\.\. (pread64|pwrite64|fdatasync|fsync) resumed>/);
      if (call && line.endsWith("<unfinished ...>")) {
        calls.set(call[1], call);
        continue;
      }
      const request = call ?? (resumed && calls.get(resumed[1]));
      if (resumed) calls.delete(resumed[1]);
      const result = line.match(/\)\s+= (\d+) <(\d+\.\d+)>$/);
      if (!request || !result) continue;
      const [, , time, syscall, file] = request;
      const [, bytes, duration] = result;
      if (+time < from || +time >= end) continue;
      const quiet = +time < middle;
      const start = quiet ? from : middle;
      console.log([quiet ? "quiet" : "active", quiet ? middle - from : end - middle,
        Math.round((+time - start) * 1000), syscall, file, +bytes, Math.round(+duration * 1e6)].join("\t"));
    }
    break;
  }
  case "screens": {
    const rows = load(mode).split("\n").map(JSON.parse).filter((row) => row.kind === "transition");
    console.log("screen\tn\tfirst_frame_p50_ms\tfirst_frame_max_ms\tsettled_frame_p50_ms\tsettled_frame_max_ms");
    for (const screen of new Set(rows.map((row) => row.screen))) {
      const visits = rows.filter((row) => row.screen === screen);
      const [n, firstP50, , firstMax] = numbers(visits.map((row) => row.firstFrame));
      const [, settledP50, , settledMax] = numbers(visits.map((row) => row.settledFrame));
      console.log([screen, n, firstP50, firstMax, settledP50, settledMax].map((v) => typeof v === "number" ? +v.toFixed(2) : v).join("\t"));
    }
    break;
  }
  case "storage": {
    const groups = new Map();
    for (const line of load(mode).split("\n").slice(1)) {
      const [engine, , , op, , , , ns] = line.split("\t");
      const group = `${engine}\t${op}`;
      if (!groups.has(group)) groups.set(group, []);
      groups.get(group).push(Number(ns) / 1000);
    }
    console.log("engine\top\tn\tp50_us\tp95_us\tmax_us");
    for (const [group, times] of groups) {
      const [n, ...percentiles] = numbers(times);
      console.log([group, n, ...percentiles.map((n) => n.toFixed(2))].join("\t"));
    }
    break;
  }
  default:
    throw new Error("usage: collect.mjs ipc|io|screens|storage DIR MODE_OR_INPUT");
}
