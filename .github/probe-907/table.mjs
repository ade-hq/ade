// The tables of ADE-907: per kind of opening its length and where it went, then the longest ones.
import { existsSync, readFileSync, readdirSync } from "node:fs";
import { join } from "node:path";

const out = process.argv[2];
const ms = (us) => (us / 1000).toFixed(us < 10000 ? 1 : 0);
const rank = (sorted, share) => sorted[Math.max(0, Math.ceil(sorted.length * share) - 1)] ?? 0;
const three = (values) => {
  const sorted = values.toSorted((a, b) => a - b);
  return [rank(sorted, 0.5), rank(sorted, 0.95), sorted.at(-1) ?? 0].map(ms).join(" / ");
};
const disk = (step) => Object.values(step.io).reduce((sum, [, us]) => sum + us, 0);
const sync = (step) => step.io.sync?.[1] ?? 0;
const flush = (step) => (step.name === "step: flush the copy" ? step.wall : sync(step));
const total = (steps, of) => steps.reduce((sum, step) => sum + of(step), 0);

for (const file of readdirSync(out).filter((name) => name.endsWith(".jsonl"))) {
  const opens = readFileSync(join(out, file), "utf8").trim().split("\n").map((line) => JSON.parse(line));
  const kinds = Map.groupBy(opens, ({ label }) => label);
  console.log(`\n##### ${file}: median / p95 / longest, ms`);
  for (const [kind, all] of kinds) {
    if (kind === "set-up") continue;
    console.log(`\n${kind}: ${all.length} openings, whole ${three(all.map(({ wall }) => wall))}` +
      `, processor ${three(all.map(({ steps }) => total(steps, ({ cpu }) => cpu)))}` +
      `, flushes ${three(all.map(({ steps }) => total(steps, flush)))}` +
      `, other disk ${three(all.map(({ steps }) => total(steps, (step) => disk(step) - sync(step))))}`);
    const names = [...new Set(all.flatMap(({ steps }) => steps.map(({ name }) => name)))];
    for (const name of names) {
      const per = all.map(({ steps }) => steps.filter((step) => step.name === name));
      const sum = (of) => three(per.map((steps) => total(steps, of)));
      console.log(`  ${name.padEnd(24)} x${per[0].length || 1} ${sum(({ wall }) => wall)} | flushes ${sum(flush)} | processor ${sum(({ cpu }) => cpu)}`);
    }
  }
  console.log(`\nlongest of ${file}`);
  for (const open of opens.toSorted((a, b) => b.wall - a.wall).slice(0, 12)) {
    const { steps } = open;
    const slow = steps.toSorted((a, b) => b.wall - a.wall).slice(0, 4)
      .map((step) => `${step.v ?? ""} ${step.name} ${ms(step.wall)} (processor ${ms(step.cpu)}, flushes ${ms(flush(step))}, disk ${ms(disk(step))})`);
    console.log(`${new Date(open.began).toISOString().slice(11, 23)} ${open.label} ${ms(open.wall)}: processor ${ms(total(steps, ({ cpu }) => cpu))}, flushes ${ms(total(steps, flush))}; ${slow.join("; ")}`);
  }
}

const canary = join(out, "canary.txt");
if (existsSync(canary)) {
  const rows = readFileSync(canary, "utf8").split("\n").filter((line) => /^\d+ sleep/.test(line)).map((line) => line.split(" "));
  const column = (at) => rows.map((row) => Number(row[at]) * 1000);
  console.log(`\n##### canary: ${rows.length} looks, sleep of 100 ms ${three(column(2))}`);
  for (let at = 3; at < (rows[0]?.length ?? 0); at += 3) {
    console.log(`${rows[0][at]}: write of 4 KB ${three(column(at + 1))}, with its flush ${three(column(at + 2))}`);
  }
  console.log("looks over one second:");
  const slow = rows.filter((row) => Number(row[2]) > 1000 || row.some((value, at) => at > 3 && at % 3 === 2 && Number(value) > 1000));
  for (const row of slow.slice(0, 40)) console.log(new Date(Number(row[0])).toISOString().slice(11, 23), row.slice(1).join(" "));
}
