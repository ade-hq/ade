import { existsSync, globSync, readFileSync } from "node:fs";
import { basename } from "node:path";

const dir = "artifacts/phone/ade-1263";
const resultsPath = `${dir}/round-results.jsonl`;
const results = existsSync(resultsPath)
  ? readFileSync(resultsPath, "utf8")
      .trim()
      .split("\n")
      .map((line) => JSON.parse(line))
  : [];
const observations = new Map();
for (const path of globSync(`${dir}/*/*.json`)) {
  const data = JSON.parse(readFileSync(path, "utf8"));
  const key = `${data.round}:${basename(path, ".json")}`;
  observations.set(key, data);
}

function sample(data) {
  return data?.timeline.findLast(({ stage }) => stage === "sample");
}

function logTimeline(data) {
  if (!data) return;
  for (const event of data.timeline) console.log(JSON.stringify(event));
  console.log(`Dropped events ${JSON.stringify(data.dropped)}`);
}

let passed = 0;
const counts = {
  passed: { offscreen: 0, visible: 0, unknown: 0 },
  blank: { offscreen: 0, visible: 0, unknown: 0 },
};
let wrongText = 0;

function visibility(before, original) {
  if (
    !before?.intersection ||
    original.dropped.browser ||
    original.dropped.wire
  )
    return "unknown";
  return before.intersection.width > 0 && before.intersection.height > 0
    ? "visible"
    : "offscreen";
}

for (let round = 1; round <= 40; round++) {
  const result = results.find((entry) => entry.round === round);
  const status = result?.status ?? "missing";
  if (status === "passed") passed++;
  const original = observations.get(
    `${round}:${result?.treeAssertion ? "blank-tree" : status === "passed" ? "passed" : "other-failure"}`,
  );
  const before = sample(original);
  console.log(
    `Round ${round} ${status} ${result?.durationMs ?? "?"} ms ${result?.treeAssertion ? "tree assertion" : ""}`,
  );
  if (before) console.log(JSON.stringify(before));
  if (status === "passed") counts.passed[visibility(before, original)]++;

  if (!result?.treeAssertion) continue;
  if (before?.tree.nonblank) wrongText++;
  else counts.blank[visibility(before, original)]++;

  console.log("Original failure timeline");
  logTimeline(original);
  const after = observations.get(`${round}:after-reveal`);
  console.log("Reveal timeline");
  if (after) {
    const lastOriginal = original?.timeline.at(-1)?.at ?? 0;
    logTimeline({
      ...after,
      timeline: after.timeline.filter(({ at }) => at > lastOriginal),
    });
  }
}

console.log(`${passed}/40 passed. Wrong nonblank tree: ${wrongText}.`);
console.log(JSON.stringify(counts));
if (
  new Set(results.map(({ round }) => round)).size !== 40 ||
  results.length !== 40
) {
  console.error(
    `Expected exactly one result per round. Recorded ${results.length}.`,
  );
  process.exitCode = 1;
}
