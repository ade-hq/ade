#!/usr/bin/env node
// Names the new cases of ui/e2e that run in several widths, in two languages or
// in both engines without a reason beside them. The rule:
//
// - A new browser case is one width and one engine. Looks, scrolling, touch,
//   keyboard and focus go to WebKit, the engine of the window on Linux and macOS
//   and of the iPhone; other behaviour goes to Chromium, which costs half. The
//   tag "@webkit" or "@chromium" chooses the engine.
// - A second width, language or engine only where the check depends on it, with
//   the reason beside the test:
//
//     test(`the model column, ${width}`, {
//       tag: "@webkit",
//       annotation: { type: "why-widths", description: "it shows from 1440" },
//     }, async ({ page }) => {
//
// - Plain logic and words go to Vitest.
//
// Older cases have the tag "@nightly-webkit": Chromium runs them every time, and
// WebKit only in the night run of main. A new case chooses its one engine.
//
// Only what a branch adds is judged, against its merge base with main, so the
// cases that exist need no list of exceptions. Whether a reason is true is for
// the reviewer: all new reasons are printed together. Every case is also
// checked for tags that conflict or leave it without a planned run.
//
//     node scripts/check-browser-cases.mjs [base commit] [commit]
import { execFileSync } from "node:child_process";
import {
  appendFileSync,
  mkdirSync,
  mkdtempSync,
  readFileSync,
  readdirSync,
  rmSync,
} from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { fileURLToPath, pathToFileURL } from "node:url";
import { nightTag } from "./ci/browser-shards.mjs";

const engines = { webkit: "WebKit", chromium: "Chromium" };
const kinds = {
  widths: "why-widths",
  languages: "why-languages",
  engines: "why-engines",
};
// GitHub shows ten warnings of a step and drops the others.
const mostWarnings = 10;

const widthWord = /(?<!\d)(?:[3-9]\d\d|[1-3]\d{3})(?!\d)(?:\s?px|x\d+)?/g;
const languageWord =
  /(?<![a-z])(?:russian|english|(?:ru|en)(?:-RU|-US)?)(?![a-z])/gi;

const fullTitle = ({ titles }) => titles.join(" > ");
const found = (word, item) =>
  (fullTitle(item).match(word) ?? []).join().toLowerCase();

const hasTag = (item, tag) =>
  new RegExp(`${tag}\\b`).test([fullTitle(item), ...item.tags].join(" "));

/** The engines that run a case: `grepInvert` in ui/playwright.config.ts. */
function enginesOf(item) {
  return Object.keys(engines).filter((engine) =>
    Object.keys(engines).every(
      (other) => other === engine || !hasTag(item, `@${other}`),
    ),
  );
}

function conflictingNightTags(item) {
  return hasTag(item, "@chromium") && hasTag(item, nightTag);
}

function routingError({ nowhere, nightConflict }) {
  return nowhere || nightConflict;
}

export function routingExitCode(findings) {
  return findings.some(routingError) ? 1 : 0;
}

/** One test: the cases of a file whose titles differ only in width and language. */
function groupTests(cases) {
  const name = (item) =>
    fullTitle(item)
      .replace(widthWord, "…")
      .replace(languageWord, "…")
      .replace(/\s+/g, " ");
  return [...Map.groupBy(cases, (item) => `${item.file}\n${name(item)}`)].map(
    ([key, group]) => ({
      key,
      name: name(group[0]),
      file: group[0].file,
      line: group[0].line,
      bodies: [...new Set(group.map(({ body }) => body))],
      cases: group,
      widths: [...new Set(group.map((item) => found(widthWord, item)))],
      languages: [...new Set(group.map((item) => found(languageWord, item)))],
      engines: [...new Set(group.flatMap(enginesOf))],
    }),
  );
}

const measures =
  /boundingBox|getBoundingClientRect|getClientRects|(?:scroll|client|offset)(?:Width|Height|Top|Left)|getComputedStyle|toBeInViewport|toHaveCSS|elementFromPoint/;
const branches =
  /\b(?:width|size|wide|narrow|phone|mobile|desktop)\s*(?:[<>]|[!=]==|\?(?![?.])|&&|\|\|)|\(!?(?:wide|narrow|phone|mobile|desktop)\)/;

/** The texts under which a source formatted by Prettier declares a name. */
function declared(source, name) {
  const start = new RegExp(
    `^( *)(?:export )?(?:async )?(?:function|const) ${name}\\b`,
    "gm",
  );
  return [...source.matchAll(start)].map(({ index, 1: indent }) => {
    const [first, ...rest] = source.slice(index).split("\n");
    // Its other lines stand deeper, but for the ones that close a bracket.
    const next = rest.findIndex(
      (line) =>
        line.trim() &&
        line.search(/\S/) <= indent.length &&
        !/^\s*[)}\]]/.test(line),
    );
    return [first, ...(next < 0 ? rest : rest.slice(0, next))].join("\n");
  });
}

// The height of the window that goes with a width decides nothing.
const windowHeight = /\bheight(?::| =)[^,;}]*/g;

/** Whether a test, or a helper it calls, measures or decides by the width. */
export function usesWidth(body, sources) {
  const seen = new Set();
  const queue = [body];
  for (const code of queue) {
    const text = code.replace(windowHeight, "");
    if (measures.test(text) || branches.test(text)) return true;
    for (const [, name] of text.matchAll(/(?<![.\w])([a-zA-Z_]\w*)\(/g)) {
      if (seen.has(name)) continue;
      seen.add(name);
      queue.push(...sources.flatMap((source) => declared(source, name)));
    }
  }
  return false;
}

/**
 * What the tests of `after` that are not in `before` have to give a reason for.
 * `sourcesOf` returns the text of a spec file and of its helpers. Tests that
 * one `test(` call declares make one finding.
 */
export function compareCases(before, after, sourcesOf = () => []) {
  const old = new Map(groupTests(before).map((test) => [test.key, test]));
  const now = groupTests(after);
  const kept = new Set(now.map(({ key }) => key));
  const gone = [...old.values()].filter(({ key }) => !kept.has(key));
  /** The test under its title before: the same steps under a title that is gone. */
  const renamed = (test) => {
    const same = gone.filter(({ bodies }) =>
      bodies.some((body) => test.bodies.includes(body)),
    );
    const last = same.find(({ file }) => file === test.file) ?? same[0];
    if (last) gone.splice(gone.indexOf(last), 1);
    return last;
  };
  const calls = new Map();
  for (const test of now) {
    const last = old.get(test.key) ?? renamed(test);
    const several = Object.keys(kinds).filter(
      (kind) => test[kind].length > Math.max(1, last?.[kind].length ?? 0),
    );
    const nowhere = test.cases.some((item) => !enginesOf(item).length);
    const nightConflict = test.cases.some(conflictingNightTags);
    if (last && !several.length && !nowhere && !nightConflict) continue;
    const place = `${test.file}:${test.line}`;
    const call = calls.get(place) ?? { ...test, tests: 0, count: 0 };
    calls.set(place, call);
    call.tests++;
    call.count += test.cases.length - (last?.cases.length ?? 0);
    call.nowhere ||= nowhere;
    call.nightConflict ||= nightConflict;
    call.isNew ||= !last;
    call.several = [...new Set([...(call.several ?? []), ...several])];
    for (const kind of several)
      if (test[kind].length > call[kind].length) call[kind] = test[kind];
  }
  return [...calls.values()].map((call) => {
    const [{ annotations, groupAnnotations, body }] = call.cases;
    const reason = (all, kind) => all.find(({ type }) => type === kinds[kind]);
    const text = (kind) => reason(annotations, kind)?.description?.trim() ?? "";
    return {
      file: call.file,
      line: call.line,
      name: call.name,
      isNew: call.isNew,
      tests: call.tests,
      count: call.count,
      nowhere: call.nowhere,
      nightConflict: call.nightConflict,
      several: Object.fromEntries(
        call.several.map((kind) => [kind, call[kind]]),
      ),
      reasons: call.several
        .filter((kind) => text(kind))
        .map((kind) => ({ type: kinds[kind], text: text(kind) })),
      missing: call.several
        .filter((kind) => !text(kind))
        .map((kind) => ({
          type: kinds[kind],
          empty: Boolean(reason(annotations, kind)),
          onGroup: Boolean(reason(groupAnnotations, kind)),
        })),
      asksWidth:
        call.several.includes("widths") &&
        text("widths") !== "" &&
        !usesWidth(body, sourcesOf(call.file)),
    };
  });
}

const several = {
  widths: (values) => `${values.length} widths`,
  languages: (values) => `${values.length} languages`,
  engines: () => "both engines",
};

/** What the author of a finding should look at; nothing when all is in order. */
export function advice(finding) {
  const said = [];
  if (finding.nowhere)
    said.push("has the tags of both engines and so runs in neither");
  if (finding.nightConflict)
    said.push(
      `has both @chromium and ${nightTag}, which excludes it from nightly WebKit`,
    );
  if (finding.missing.length) {
    const runs = finding.missing.map(({ type }) => {
      const [kind] = Object.entries(kinds).find(([, name]) => name === type);
      return several[kind](finding.several[kind]);
    });
    const notes = finding.missing.map(({ type, empty, onGroup }) => {
      if (empty) return `${type} is empty`;
      if (onGroup) return `${type} stands on the group, not on the test`;
      return `${type} is missing`;
    });
    said.push(`runs in ${runs.join(", ")}: ${notes.join(", ")}`);
  }
  if (finding.asksWidth)
    said.push(
      "gives a reason for its widths, but neither measures nor decides by the width: does one width do?",
    );
  return said.join("; ");
}

/** How many cases each engine runs. */
export function countByEngine(cases) {
  return Object.fromEntries(
    Object.keys(engines).map((engine) => [
      engine,
      cases.filter((item) => enginesOf(item).includes(engine)).length,
    ]),
  );
}

export function summary({ findings, before, after, failed, night = 0 }) {
  const cell = (text) => text.replaceAll("|", "\\|");
  const row = (...cells) => `| ${cells.map(cell).join(" | ")} |`;
  const place = ({ file, line }) => `\`${file}:${line}\``;
  const lines = ["### New browser cases", ""];
  for (const [engine, name] of Object.entries(engines)) {
    const change = after[engine] - before[engine];
    lines.push(
      `- ${name}: ${after[engine]} cases, ${change < 0 ? "" : "+"}${change} in this change${
        engine === "webkit" && night
          ? `; ${night} of them only in the night run of main`
          : ""
      }`,
    );
  }
  const judged = findings.filter((finding) => advice(finding));
  if (judged.length)
    lines.push(
      "",
      "Conflicting tags and cases without a planned run fail this check. The recommendations on widths, languages and engines are advisory.",
      "",
      "| Test | Title | Cases | To look at |",
      "| --- | --- | --- | --- |",
      ...judged.map((finding) =>
        row(
          place(finding),
          finding.name,
          String(finding.count),
          advice(finding),
        ),
      ),
    );
  else lines.push("", "No new case needs a reason that it does not give.");
  const reasons = findings.flatMap((finding) =>
    finding.reasons.map((reason) => ({ ...finding, ...reason })),
  );
  if (reasons.length)
    lines.push(
      "",
      "Reasons to read; the check does not know whether they are true:",
      "",
      ...reasons.map(
        (reason) => `- ${place(reason)} ${reason.type}: ${reason.text}`,
      ),
    );
  if (failed.length)
    lines.push(
      "",
      "**Not judged**, because the file did not load outside Playwright:",
      "",
      ...failed.map(({ file, reason }) => `- \`${file}\`: ${reason}`),
    );
  return `${lines.join("\n")}\n`;
}

/** The annotations of a run, with routing errors first. */
export function warnings({ findings, failed }) {
  const escape = (text) =>
    text.replaceAll("%", "%25").replaceAll("\r", "%0D").replaceAll("\n", "%0A");
  const all = [
    ...failed.map(
      ({ file, reason }) =>
        `::warning file=ui/e2e/${file}::${escape(`The new cases of this file were not judged: ${reason}`)}`,
    ),
    ...findings
      .filter((finding) => advice(finding))
      .map(
        (finding) =>
          `::${routingError(finding) ? "error" : "warning"} file=ui/e2e/${finding.file},line=${finding.line}::${escape(`This test ${advice(finding)}`)}`,
      ),
  ].sort(
    (left, right) =>
      Number(right.startsWith("::error ")) -
      Number(left.startsWith("::error ")),
  );
  if (all.length <= mostWarnings) return all;
  const shown = all.slice(0, mostWarnings - 1);
  return [
    ...shown,
    `::warning::${all.length - shown.length} more warnings about browser cases stand in the summary of this run`,
  ];
}

const repo = fileURLToPath(new URL("..", import.meta.url));
const git = (...args) =>
  execFileSync("git", args, { cwd: repo, encoding: "utf8" }).trim();

function listTree(root) {
  const output = execFileSync(
    process.execPath,
    [
      "--disable-warning=ExperimentalWarning",
      join(repo, "scripts/browser-case-list.mjs"),
      root,
    ],
    {
      encoding: "utf8",
      maxBuffer: 256 * 1024 * 1024,
      stdio: ["ignore", "pipe", "inherit"],
    },
  );
  // A spec file may print while it loads; the list is the last line.
  return JSON.parse(output.trim().split("\n").at(-1));
}

function unpack(commit, folder) {
  mkdirSync(folder);
  const archive = `${folder}.tar`;
  git("archive", "--output", archive, commit);
  execFileSync("tar", ["-xf", archive, "-C", folder]);
  return folder;
}

function run([base, commit]) {
  const folder = mkdtempSync(join(tmpdir(), "browser-cases-"));
  try {
    const from = base ?? git("merge-base", "origin/main", commit ?? "HEAD");
    const root = commit ? unpack(commit, join(folder, "after")) : repo;
    const before = listTree(unpack(from, join(folder, "before")));
    const after = listTree(root);
    const failed = [...after.failed, ...before.failed];
    const read = (path) => readFileSync(join(root, "ui/e2e", path), "utf8");
    const helpers = readdirSync(join(root, "ui/e2e/support")).map((name) =>
      read(`support/${name}`),
    );
    const result = {
      findings: compareCases(before.cases, after.cases, (file) => [
        read(file),
        ...helpers,
      ]).filter(
        (finding) =>
          routingError(finding) ||
          !failed.some(({ file }) => file === finding.file),
      ),
      before: countByEngine(before.cases),
      after: countByEngine(after.cases),
      failed,
      night: after.cases.filter(
        (item) => hasTag(item, nightTag) && enginesOf(item).includes("webkit"),
      ).length,
    };
    const text = summary(result);
    console.log(text);
    if (process.env.GITHUB_ACTIONS)
      for (const warning of warnings(result)) console.log(warning);
    if (process.env.GITHUB_STEP_SUMMARY)
      appendFileSync(process.env.GITHUB_STEP_SUMMARY, text);
    return routingExitCode(result.findings);
  } finally {
    rmSync(folder, { recursive: true, force: true });
  }
}

if (process.argv[1] && import.meta.url === pathToFileURL(process.argv[1]).href)
  try {
    process.exitCode = run(process.argv.slice(2));
  } catch (error) {
    const [reason] = String(error).split("\n");
    console.log(`::warning::The new browser cases were not judged: ${reason}`);
  }
