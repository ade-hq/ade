// Probe only: the writes, the flushes and the waits of others around each move of a log.
import { readFileSync } from "node:fs";
const lines = readFileSync(process.argv[2], "utf8").split(/\r?\n/);
const rows = [];
const moves = [];
for (const line of lines) {
  const row = /(?:^|\s)([WFA]) (\d{13}) (\d+) ?(.*)$/.exec(line);
  if (row) rows.push({ kind: row[1], at: Number(row[2]), ms: Number(row[3]) / 1000, what: row[4] });
  const move = /MOVE from (\S+), (\d+) ms/.exec(line);
  if (move) moves.push({ from: Date.parse(move[1]), took: Number(move[2]) });
}
rows.sort((a, b) => a.at - b.at);
const starts = rows.filter((row) => row.kind === "W" && /insert generations/.test(row.what)).map((row) => row.at);
const sum = (list) => list.reduce((all, one) => all + one.ms, 0).toFixed(0);
const most = (list) => list.reduce((all, one) => Math.max(all, one.ms), 0).toFixed(0);
const tell = (name, from, to, every) => {
  const within = rows.filter((row) => row.at >= from && row.at <= to);
  const of = (kind) => within.filter((row) => row.kind === kind);
  const [w, f, a] = ["W", "F", "A"].map(of);
  console.log(`${name}: ${to - from} ms; store writes ${w.length}, sum ${sum(w)}, longest ${most(w)}; file flushes ${f.length}, sum ${sum(f)}, longest ${most(f)}; others asked ${a.length} times, longest wait ${most(a)}, over 20 ms ${a.filter((one) => one.ms > 20).length}, over 100 ms ${a.filter((one) => one.ms > 100).length}`);
  if (every)
    for (const row of within)
      if (row.kind !== "A" || row.ms > 20) console.log(`  +${row.at - from} ${row.kind} ${row.ms.toFixed(1)} ${row.what}`);
};
const every = process.argv[3] === "every";
for (const at of starts) tell("START", at - 1200, at + 1200, every);
for (const move of moves) tell("MOVE", move.from - 200, move.from + move.took + 1500, every);
const all = rows.filter((row) => row.kind === "A");
console.log(`ALL of the case: others asked ${all.length} times, longest wait ${most(all)}, over 20 ms ${all.filter((one) => one.ms > 20).length}, over 100 ms ${all.filter((one) => one.ms > 100).length}; store writes ${rows.filter((row) => row.kind === "W").length}`);
