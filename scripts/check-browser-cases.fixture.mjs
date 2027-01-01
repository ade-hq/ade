import assert from "node:assert/strict";
import { mkdirSync, mkdtempSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { dirname, join } from "node:path";
import { test } from "node:test";
import { listCases } from "./browser-case-list.mjs";
import {
  advice,
  compareCases,
  countByEngine,
  routingExitCode,
  summary,
  usesWidth,
  warnings,
} from "./check-browser-cases.mjs";

/** Lists the cases of a tree with these files under ui/e2e. */
async function listed(files) {
  const root = mkdtempSync(join(tmpdir(), "browser-cases-fixture-"));
  try {
    for (const [name, text] of Object.entries(files)) {
      const path = join(root, "ui/e2e", name);
      mkdirSync(dirname(path), { recursive: true });
      writeFileSync(path, text);
    }
    return await listCases(root);
  } finally {
    rmSync(root, { recursive: true, force: true });
  }
}

/** What a spec that is new in a branch is told, by title. */
async function told(text, before = "") {
  const old = await listed({ "a.spec.ts": before });
  const now = await listed({ "a.spec.ts": text });
  assert.deepEqual([...old.failed, ...now.failed], []);
  return compareCases(old.cases, now.cases, () => [text]).map((finding) => [
    finding.name,
    advice(finding),
  ]);
}

const head = 'import { expect, test } from "@playwright/test";\n';
const measured =
  "async ({ page }) => { await page.evaluate(() => document.body.scrollWidth); }";

test("the list has the titles, lines, tags and reasons of a spec file", async () => {
  const { cases, failed } = await listed({
    "support/words.ts": 'export const words: string[] = ["ru", "en"];\n',
    "a.spec.ts": `import { devices, test, type Page } from "@playwright/test";
import { words } from "./support/words";
test.use({ ...devices["iPhone 15"] });
test.skip(({ browserName }) => browserName !== "webkit", "a condition");
const open = async (page: Page) => page.goto("/");
for (const language of words)
  test.describe(\`the menu in \${language}\`, { tag: "@webkit" }, () => {
    test.beforeEach(({ page }) => open(page));
    test("opens", {
      tag: ["@slow"],
      annotation: { type: "why-languages", description: "it wraps" },
    }, async ({ page }) => open(page));
  });
test.fixme("later", async () => {});
`,
  });
  assert.deepEqual(failed, []);
  assert.deepEqual(
    cases.map(({ titles, line, tags, annotations }) => ({
      titles,
      line,
      tags,
      reasons: annotations.map(({ description }) => description),
    })),
    [
      ...["ru", "en"].map((language) => ({
        titles: [`the menu in ${language}`, "opens"],
        line: 9,
        tags: ["@webkit", "@slow"],
        reasons: ["it wraps"],
      })),
      { titles: ["later"], line: 14, tags: [], reasons: [] },
    ],
  );
  assert.deepEqual(countByEngine(cases), { webkit: 3, chromium: 1 });
});

test("a file that does not load is named, and the others are listed", async () => {
  const { cases, failed } = await listed({
    "a.spec.ts": `${head}test("one", async () => {});\nthrow new Error("spoiled");\n`,
    "b.spec.ts": `${head}test("two", async () => {});\n`,
  });
  assert.deepEqual(
    cases.map(({ titles }) => titles),
    [["two"]],
  );
  assert.deepEqual(failed, [{ file: "a.spec.ts", reason: "Error: spoiled" }]);
});

test("a new case in one width and one engine needs no reason", async () => {
  assert.deepEqual(
    await told(`${head}test("one", { tag: "@webkit" }, async () => {});\n`),
    [["one", ""]],
  );
});

test("a new case names each reason that it does not give", async () => {
  assert.deepEqual(
    await told(`${head}for (const width of [390, 1440])
  for (const language of ["ru", "en"])
    test(\`one, \${language}-\${width}\`, async () => {});
`),
    [
      [
        "one, …-…",
        "runs in 2 widths, 2 languages, both engines: why-widths is missing, why-languages is missing, why-engines is missing",
      ],
    ],
  );
});

test("a reason beside the test is enough, an empty one or one on the group is not", async () => {
  const spec = (group, own) => `${head}test.describe("menu", ${group}, () => {
  for (const width of [390, 1440])
    test(\`one at \${width}px\`, ${own}, ${measured});
});
`;
  const why = (text) =>
    `{ tag: "@webkit", annotation: { type: "why-widths", description: "${text}" } }`;
  for (const [group, own, expected] of [
    ["{}", why("it wraps"), ""],
    ["{}", why(" "), "runs in 2 widths: why-widths is empty"],
    [
      why("it wraps"),
      "{}",
      "runs in 2 widths: why-widths stands on the group, not on the test",
    ],
  ])
    assert.deepEqual(await told(spec(group, own)), [
      ["menu > one at …", expected],
    ]);
});

test("a case with the tags of both engines runs nowhere, and is named", async () => {
  assert.deepEqual(
    await told(
      `${head}test("one", { tag: ["@webkit", "@chromium"] }, async () => {});\n`,
    ),
    [["one", "has the tags of both engines and so runs in neither"]],
  );
});

test("conflicting routing fails even for an existing case", async () => {
  for (const declaration of [
    'test("one", { tag: ["@chromium", "@nightly-webkit"] }, async () => {});',
    'test("one @chromium @nightly-webkit", async () => {});',
    'test("@chromium one", { tag: "@nightly-webkit" }, async () => {});',
    'test.describe("group @chromium", () => { test("one", { tag: "@nightly-webkit" }, async () => {}); });',
    'test("one @webkit", { tag: "@chromium" }, async () => {});',
  ]) {
    const { cases, failed } = await listed({ "a.spec.ts": head + declaration });
    assert.deepEqual(failed, []);
    const findings = compareCases(cases, cases);
    assert.equal(routingExitCode(findings), 1);
    assert.match(
      warnings({ findings, failed })[0],
      /^::error file=ui\/e2e\/a\.spec\.ts/,
    );
  }
});

test("valid routes and advisory reasons keep the check green", async () => {
  const { cases, failed } = await listed({
    "a.spec.ts": `${head}
test("night in both", { tag: "@nightly-webkit" }, async () => {});
test("Chromium only", { tag: "@chromium" }, async () => {});
test("night only in WebKit", { tag: ["@webkit", "@nightly-webkit"] }, async () => {});
test("both engines without a reason", async () => {});
`,
  });
  assert.deepEqual(failed, []);
  const findings = compareCases([], cases);
  assert.equal(routingExitCode(findings), 0);
  assert.ok(findings.some((finding) => advice(finding)));
});

test("a case that exists is judged only when it gets one more of something", async () => {
  const widths = (list, title = "one", steps = "page.goto('/')") =>
    `${head}for (const width of [${list.join()}])
  test(\`${title} \${width}\`, async ({ page }) => { await ${steps}; });
`;
  const before = widths([390, 1440]);
  assert.deepEqual(await told(before, before), []);
  assert.deepEqual(
    await told(widths([390, 1440], "one", "page.reload()"), before),
    [],
    "other steps",
  );
  assert.deepEqual(
    await told(widths([390, 1440], "another title"), before),
    [],
    "another title over the same steps",
  );
  assert.deepEqual(await told(widths([390]), before), [], "one width less");
  assert.deepEqual(await told(widths([390, 1024, 1440]), before), [
    ["one …", "runs in 3 widths: why-widths is missing"],
  ]);
  const tagged = `${head}test("one", { tag: "@webkit" }, async () => {});\n`;
  assert.deepEqual(
    await told(`${head}test("one", async () => {});\n`, tagged),
    [["one", "runs in both engines: why-engines is missing"]],
  );
});

test("a reason for widths is asked about when nothing uses the width", () => {
  const helpers = [
    `const frame = JSON.parse(text);
async function open(page, width) {
  await page.setViewportSize({ width, height: width === 390 ? 844 : 900 });
}
async function frame(page) {
  await fits(page);
}
const picture = (name) =>
  info.outputPath(name);
const fits = async (page) => {
  await page.evaluate(() => document.body.scrollWidth);
};
`,
  ];
  for (const [body, expected] of [
    ["await open(page, width); await expect(row).toBeVisible();", false],
    ["await page.setViewportSize({ width, height: 900 });", false],
    // A helper of two lines ends before the one that measures.
    ["await open(page, width); await shot(page, picture(name));", false],
    ["await open(page, width); await frame(page);", true],
    ["await expect(row).toBeInViewport();", true],
    ["if (width === 390) await row.click();", true],
    ["await expect(row).toHaveCount(phone ? 1 : 2);", true],
  ])
    assert.equal(usesWidth(body, helpers), expected, body);
});

const finding = (line) => ({
  file: "a.spec.ts",
  line,
  name: "one | two",
  count: 2,
  several: { engines: ["webkit", "chromium"] },
  reasons: [{ type: "why-widths", text: "it wraps" }],
  missing: [{ type: "why-engines" }],
});

test("the summary has the counts, the findings, the reasons and what did not load", () => {
  const text = summary({
    findings: [finding(7)],
    before: { webkit: 10, chromium: 10 },
    after: { webkit: 12, chromium: 9 },
    failed: [{ file: "b.spec.ts", reason: "Error: spoiled" }],
  });
  for (const part of [
    "- WebKit: 12 cases, +2 in this change",
    "- Chromium: 9 cases, -1 in this change",
    "| `a.spec.ts:7` | one \\| two | 2 | runs in both engines: why-engines is missing |",
    "- `a.spec.ts:7` why-widths: it wraps",
    "- `b.spec.ts`: Error: spoiled",
  ])
    assert.ok(text.includes(part), part);
});

test("no more warnings than GitHub shows, and the last one counts the others", () => {
  const some = (length) =>
    warnings({
      findings: Array.from({ length }, (_, line) => finding(line + 1)),
      failed: [],
    });
  assert.equal(
    some(1)[0],
    "::warning file=ui/e2e/a.spec.ts,line=1::This test runs in both engines: why-engines is missing",
  );
  assert.equal(some(10).length, 10);
  assert.equal(some(12).length, 10);
  assert.match(some(12).at(-1), /^::warning::3 more warnings/);
});

test("routing errors take priority within GitHub's annotation limit", () => {
  const result = warnings({
    findings: [
      ...Array.from({ length: 12 }, (_, line) => finding(line + 1)),
      { ...finding(13), nightConflict: true },
    ],
    failed: [{ file: "b.spec.ts", reason: "Error: spoiled" }],
  });
  assert.equal(result.length, 10);
  assert.match(result[0], /^::error file=ui\/e2e\/a\.spec\.ts,line=13::/);
  assert.match(result[1], /^::warning file=ui\/e2e\/b\.spec\.ts::/);
  assert.match(result.at(-1), /^::warning::5 more warnings/);
});
