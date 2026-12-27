import { readFileSync } from "node:fs";
import assert from "node:assert/strict";

const engine = process.argv[2];
const expected =
  engine === "chromium"
    ? [
        ["ADE-947 applies the selected period", /toEqual[\s\S]*matrix/],
        [
          "ADE-947 keeps the project and the month",
          /toHaveURL[\s\S]*section=resources/,
        ],
      ]
    : [
        [
          "ADE-947 shows signed-out and slowed accounts",
          /toBeVisible[\s\S]*Войти/,
        ],
      ];

const run = JSON.parse(readFileSync("artifacts/ade947-control.json", "utf8"));
const specs = (suites) =>
  suites.flatMap((suite) => [
    ...(suite.specs ?? []),
    ...specs(suite.suites ?? []),
  ]);
const cases = specs(run.suites);
assert.equal(run.errors.length, 0, "control had a suite-level error");
assert.equal(
  cases.length,
  expected.length,
  "control selected the wrong number of cases",
);
for (const [title, assertion] of expected) {
  const found = cases.find((spec) => spec.title.startsWith(title));
  assert.ok(found && /(^|\/)usage\.spec\.ts$/.test(found.file), title);
  const [result] = found.tests[0].results;
  assert.equal(result.status, "failed", title);
  assert.equal(found.tests[0].projectName, engine);
  assert.match(result.error?.message ?? "", assertion, title);
  console.log(found.title);
  console.log(result.error.message);
}
