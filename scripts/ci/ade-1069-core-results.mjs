import { readFileSync } from "node:fs";
import { LIST, linesOf, parts, programsOf, readList } from "./windows-tests.mjs";

const [file, code, featureList, onlyTarget] = process.argv.slice(2);
const log = readFileSync(file, "utf8");
const features = featureList.split(",");
const workspace = JSON.parse(readFileSync("ade-1069-targets.json", "utf8"));
const core = workspace.packages.find(({ name }) => name === "ade-core");
const expected = core.targets.filter(
  (target) =>
    (!onlyTarget || target.name === onlyTarget) &&
    target.test &&
    target.kind.includes("test") &&
    (target["required-features"] ?? []).every((feature) => features.includes(feature)),
);
const integrationPrograms = programsOf(linesOf(log)).flatMap(
  ([first]) => /^ {5}Running (?:.*[\\/])?tests[\\/]([^ ]+)\.rs \(/.exec(first)?.[1] ?? [],
);
const counts = new Map();
for (const name of integrationPrograms) {
  counts.set(name, (counts.get(name) ?? 0) + 1);
}
const missingOrRepeated = expected.filter(({ name }) => counts.get(name) !== 1);
console.log(
  `${integrationPrograms.length} integration programs ran. Expected ${expected.length}: ${expected.map(({ name }) => name).join(", ")}`,
);
for (const { name } of missingOrRepeated) {
  console.error(`Expected one run of ${name}, saw ${counts.get(name) ?? 0}`);
}

const part = features.includes("test-loopback") ? "3-loopback" : "2-rust";
const results = parts.find(({ id }) => id === part).read({
  log,
  exit: Number(code),
});
const { known, flaky } =
  process.env.RUNNER_OS === "Windows"
    ? readList(readFileSync(LIST, "utf8"))
    : { known: new Set(), flaky: new Set() };
const unexpected = results.failures.filter(
  (name) => !known.has(name) && !flaky.has(name),
);
console.log(
  `${results.passed} passed, ${results.failures.length} failed, ${unexpected.length} unexpected.`,
);
for (const issue of [...results.problems, ...unexpected]) console.error(issue);
if (
  !results.passed ||
  results.problems.length ||
  unexpected.length ||
  missingOrRepeated.length ||
  (onlyTarget && integrationPrograms.length !== 1)
) {
  process.exitCode = 1;
}
