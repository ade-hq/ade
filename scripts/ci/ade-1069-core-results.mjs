import { readFileSync } from "node:fs";
import { LIST, parts, readList } from "./windows-tests.mjs";

const [file, code] = process.argv.slice(2);
const { known, flaky } = readList(readFileSync(LIST, "utf8"));
const results = parts
  .find((part) => part.id === "2-rust")
  .read({
    log: readFileSync(file, "utf8"),
    exit: Number(code),
  });
const unexpected = results.failures.filter(
  (name) => !known.has(name) && !flaky.has(name),
);
console.log(
  `${results.passed} passed, ${results.failures.length} failed, ${unexpected.length} unexpected.`,
);
for (const issue of [...results.problems, ...unexpected]) console.error(issue);
if (!results.passed || results.problems.length || unexpected.length)
  process.exitCode = 1;
