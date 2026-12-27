import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { stripVTControlCharacters } from "node:util";

const [path, status] = process.argv.slice(2);
assert.equal(status, "1", "Expected the old placement rule to fail");
const log = stripVTControlCharacters(readFileSync(path, "utf8"));
assert.doesNotMatch(
  log,
  /invalid cleanup value|REACTIVE_WRITE_IN_OWNED_SCOPE/i,
);
const file = "src/overview/expense-placement.test.ts";
const header = new RegExp(
  `^[ \\t]*FAIL[ \\t]+${RegExp.escape(file)}[ \\t]+>[ \\t]+`,
  "m",
);
const sections = log.split(header).slice(1);
const cases = [
  ["opening status-only idle rows keeps Expense beside three working rows", 95],
  ["opening the limits list never reduces the room for Expense", 110],
];
assert.equal(sections.length, cases.length);
for (const [name, line] of cases) {
  const matches = sections.filter(
    (section) => section.split("\n")[0].trim() === name,
  );
  assert.equal(matches.length, 1, name);
  assert.match(matches[0], /^AssertionError:/m, name);
  assert.match(
    matches[0],
    new RegExp(`${RegExp.escape(file)}:${line}:\\d+\\b`),
    name,
  );
  console.log(`Verified ${file}:${line}: ${name}`);
}
