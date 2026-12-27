import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { stripVTControlCharacters } from "node:util";

const failureCounts = {
  unit: 3,
  browser: 2,
  expense: 1,
  "r2-unit": 3,
  "r2-chromium": 1,
  "r2-webkit": 1,
};
const [suite, path, status] = process.argv.slice(2);
assert.ok(
  Object.hasOwn(failureCounts, suite),
  `Unknown control suite: ${suite}`,
);
assert.equal(status, "1", `Expected a test failure exit from ${suite}`);

const log = stripVTControlCharacters(readFileSync(path, "utf8"));
assert.doesNotMatch(
  log,
  /invalid cleanup value|REACTIVE_WRITE_IN_OWNED_SCOPE/i,
);

const unitFile = "src/overview/models-placement.test.ts";
const browserFile = "ui/e2e/usage.spec.ts";

function sections(header) {
  const blocks = log.split(header).slice(1);
  assert.equal(
    blocks.length,
    failureCounts[suite],
    `Unexpected failure sections in ${suite}`,
  );
  return blocks.map((block) => {
    const end = block.indexOf("\n");
    return { title: block.slice(0, end).trim(), details: block.slice(end + 1) };
  });
}

function check(blocks, title, message, assertion) {
  const matching = blocks.filter((block) => block.title === title);
  assert.equal(matching.length, 1, `Expected a single failure for "${title}"`);
  assert.match(matching[0].details, message, `Wrong error for "${title}"`);
  assert.match(
    matching[0].details,
    assertion,
    `Wrong assertion site for "${title}"`,
  );
  console.log(`Verified the expected assertion failure for "${title}"`);
}

if (suite === "unit") {
  const failures = sections(
    /^[ \t]*FAIL[ \t]+src\/overview\/models-placement\.test\.ts[ \t]+>[ \t]+/m,
  );
  const cases = [
    [
      "Models moves once when three status rows get their first limit windows",
      30,
      37,
    ],
    [
      "Models keeps its place when returning terminals meet a cached answer",
      41,
      48,
    ],
    [
      "a change in the row count alone does not publish the same Models placement",
      52,
      57,
    ],
  ];
  for (const [title, expectLine, matcherLine] of cases) {
    // The source map can point to the opening expect or its matcher.
    const site = new RegExp(
      `${RegExp.escape(unitFile)}:(?:${expectLine}|${matcherLine}):\\d+\\b`,
    );
    check(failures, title, /^AssertionError:/m, site);
  }
} else if (suite === "r2-unit") {
  const failures = sections(
    /^[ \t]*FAIL[ \t]+src\/overview\/expense-placement\.test\.ts[ \t]+>[ \t]+/m,
  );
  const cases = [
    ["late quota windows never move Expense after Models has moved", 55],
    [
      "Expense and Models can move together and stay when a reading disappears",
      80,
    ],
    [
      "four working paired quota rows need stacked resets unless an idle row is folded",
      86,
    ],
  ];
  for (const [title, line] of cases) {
    const site = new RegExp(
      `src/overview/expense-placement\\.test\\.ts:${line}:\\d+\\b`,
    );
    check(failures, title, /^AssertionError:/m, site);
  }
} else if (suite.startsWith("r2-")) {
  const engine = suite.slice(3);
  const header = new RegExp(
    `^[ \\t]*\\d+\\)[ \\t]+\\[${engine}\\][ \\t]+›[ \\t]+ui/e2e/team\\.spec\\.ts:\\d+:\\d+[ \\t]+›[ \\t]+`,
    "m",
  );
  check(
    sections(header),
    "open Expense fits the narrow Overview column at 1200px",
    /Error: expect\(received\)\.toEqual\(expected\)/,
    /at [^\n]*\/ui\/e2e\/team\.spec\.ts:1697:\d+\b/,
  );
} else {
  const failures = sections(/^\s*\d+\) \[(?:chromium|webkit)\] › [^\n]+ › /m);
  if (suite === "browser") {
    check(
      failures,
      "two working quota rows and more idle accounts leave Models at its content height @nightly-webkit",
      /Error: expect\(locator\)\.not\.toHaveAttribute\(\) failed/,
      /at [^\n]*\/ui\/e2e\/usage\.spec\.ts:4174:\d+/,
    );
    check(
      failures,
      "the short preview returns when an expanded list shrinks to two accounts @nightly-webkit",
      /Error: expect\(locator\)\.toHaveAttribute\(expected\) failed/,
      /at [^\n]*\/ui\/e2e\/usage\.spec\.ts:4194:\d+/,
    );
  } else {
    const source = readFileSync(browserFile, "utf8").split("\n");
    const title =
      "pressing Show all moves Expense while the reopened limits reply is held";
    const titleLine = source.findIndex((line) => line.includes(`"${title}"`));
    assert.ok(titleLine >= 0, "Missing held-reply test source");
    const site =
      titleLine +
      source
        .slice(titleLine)
        .findIndex((line) =>
          line.includes("expect.poll(expenseBeside).toBe(true)"),
        ) +
      1;
    assert.ok(site > titleLine + 1, "Missing held-reply expect");
    const stack = new RegExp(
      `at [^\\n]*/${RegExp.escape(browserFile)}:${site}:\\d+`,
    );
    check(
      failures,
      `${title} @webkit`,
      /Error: expect\(received\)\.toBe\(expected\)/,
      stack,
    );
  }
}
