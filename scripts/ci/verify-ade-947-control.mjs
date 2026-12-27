import assert from "node:assert/strict";
import { appendFileSync, readFileSync, writeFileSync } from "node:fs";
import { stripVTControlCharacters } from "node:util";

const [command, control, engine] = process.argv.slice(2);
const limits = "ui/src/usage/LimitsView.tsx";

function replace(file, old, next) {
  const source = readFileSync(file, "utf8");
  assert.equal(source.split(old).length, 2, "expected one mutation point");
  writeFileSync(file, source.replace(old, next));
}

function mutate() {
  switch (control) {
    case "late":
      replace(
        "ui/src/data/core-usage.ts",
        "if (!active) return;\n            const first = last === undefined;",
        [
          "if (!active && 'period' in args) {",
          "              setAnswer({ key: untrack(key)!, selection: untrack(selection)!, result });",
          "              return;",
          "            }",
          "            if (!active) return;",
          "            const first = last === undefined;",
        ].join("\n"),
      );
      break;
    case "reread":
      replace(
        limits,
        "  const spend = source.watchSpend",
        [
          "  let opened = false;",
          "  createEffect(() => props.place.month ?? props.place.period, () => {",
          "    if (opened) watch.retry();",
          "    opened = true;",
          "  });",
          "  const spend = source.watchSpend",
        ].join("\n"),
      );
      break;
    case "chips":
      appendFileSync(
        "ui/src/usage/usage.css",
        '\n.usage-account-summary:has([aria-expanded="false"]) [data-slowed] { display: none; }\n',
      );
      break;
    case "order":
      replace(limits, "accountIds={accountIds()}", "accountIds={[]}");
      break;
    default:
      assert.fail("unknown control");
  }
}

const period = "ADE-947 applies the selected period";
const redirect = "ADE-947 keeps the project and the month";
const phone = "ADE-947 shows signed-out and slowed accounts";
const chips = [
  phone,
  /toHaveCount\(expected\) failed/,
  /\[data-slowed\]:visible/,
  /Expected:\s+5\b/,
];
const expected = {
  "base-chromium": [
    [period, /toEqual[\s\S]*matrix/],
    [redirect, /toHaveURL[\s\S]*section=resources/],
  ],
  "base-webkit": [chips],
  "late-chromium": [
    [period, /late spend cannot replace the account total/, /toContainText/],
  ],
  "reread-chromium": [
    [
      period,
      /changing the spend period sends no extra limits request/,
      /toEqual/,
    ],
  ],
  "chips-webkit": [chips],
  "order-webkit": [
    [phone, /the matrix uses the upper table's account order/, /toHaveText/],
  ],
};

function readCases(suites) {
  return suites.flatMap((suite) => [
    ...(suite.specs ?? []),
    ...readCases(suite.suites ?? []),
  ]);
}

function verify() {
  const assertions = expected[control + "-" + engine];
  assert.ok(assertions, "unknown control");
  const run = JSON.parse(readFileSync("artifacts/ade947-control.json", "utf8"));
  assert.equal(run.errors.length, 0, "control had a suite-level error");
  const cases = readCases(run.suites);
  assert.equal(
    cases.length,
    assertions.length,
    "wrong number of control cases",
  );
  for (const [title, ...patterns] of assertions) {
    const found = cases.find((spec) => spec.title.startsWith(title));
    assert.ok(found && /(^|\/)usage\.spec\.ts$/.test(found.file), title);
    const [test] = found.tests;
    const [result] = test.results;
    assert.equal(test.projectName, engine);
    assert.equal(result.status, "failed", title);
    const message = stripVTControlCharacters(result.error?.message ?? "");
    for (const pattern of patterns) assert.match(message, pattern, title);
    console.log(found.title);
    console.log(message);
  }
}

if (command === "mutate") mutate();
else if (command === "verify") verify();
else assert.fail("expected mutate or verify");
