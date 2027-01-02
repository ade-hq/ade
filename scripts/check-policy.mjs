import assert from "node:assert/strict";
import { execFileSync, spawnSync } from "node:child_process";
import { readFileSync } from "node:fs";
import { parse } from "yaml";
import { parseSync } from "vite";
import {
  browserShards,
  engineNames,
  shardNumbers,
  verifyBrowserShards,
} from "./ci/browser-shards.mjs";
import {
  chooseLane,
  diagnosticJobs,
  isFullPush,
  passedGate,
} from "./ci/lane.mjs";
import { nativeJobs } from "./ci/native-jobs.mjs";
import { windowsLoopbackFilters } from "./ci/rust-tests.mjs";
import { unitJobNames } from "./ci/quick-evidence.mjs";
import { rustTestSkips } from "./check-rust-test-skips.mjs";

const policy = process.argv[2];
const checks = ["product", "workflows"];
if (policy && !checks.includes(policy))
  throw new Error(`Unknown policy: ${policy}`);

const files = [
  ...new Set(
    execFileSync(
      "git",
      [
        "ls-files",
        "-z",
        "--cached",
        "--others",
        "--exclude-standard",
        "--",
        "Cargo.toml",
        "crates",
        "app",
        "ui",
        ".github/workflows",
      ],
      { encoding: "utf8" },
    )
      .split("\0")
      .filter(Boolean),
  ),
];

function fail(file, message) {
  console.error(`${file}: ${message}`);
  process.exitCode = 1;
}

function read(file) {
  try {
    const contents = readFileSync(file);
    return contents.includes(0) ? "" : contents.toString("utf8");
  } catch (error) {
    // git ls-files also sees an unstaged deletion.
    if (error.code !== "ENOENT") throw error;
    return "";
  }
}

function endOfBlockComment(contents, start) {
  const delimiters = /\/\*|\*\//g;
  delimiters.lastIndex = start;
  let depth = 1;
  for (let match; (match = delimiters.exec(contents));) {
    depth += match[0] === "/*" ? 1 : -1;
    if (depth === 0) return delimiters.lastIndex;
  }
  return contents.length;
}

function selectsPlatform(contents) {
  const tokens =
    /\/\/[^\r\n]*|\/\*|[bc]?r(#{0,255})"[\s\S]*?"\1|"(?:\\.|[^"\\])*"|'(?:\\.|[^'\\\r\n])'|[!()]|\b\w+\b/g;
  let pendingCfg = false;
  let depth = 0;
  for (let match; (match = tokens.exec(contents));) {
    const [token] = match;
    if (token === "/*") {
      tokens.lastIndex = endOfBlockComment(contents, tokens.lastIndex);
      continue;
    }
    if (token.startsWith("//") || (token === "!" && pendingCfg)) continue;

    if (token === "(" && (pendingCfg || depth > 0)) depth++;
    if (token === ")" && depth > 0) depth--;
    if (
      depth > 0 &&
      /^(target_os|target_family|target_vendor|target_env|windows|unix)$/.test(
        token,
      )
    ) {
      return true;
    }
    pendingCfg = token === "cfg" || token === "cfg_attr";
  }
  return false;
}

function cargoTargetSelectsPlatform(contents) {
  const headers =
    /^[ \t]*\[\[?[ \t]*(?:target|"target"|'target')[ \t]*\.[ \t]*(?:"((?:\\.|[^"\\\r\n])*)"|'([^'\r\n]*)'|([\w-]+))[ \t]*[.\]]/gm;
  for (const [, doubleQuoted, singleQuoted, bare] of contents.matchAll(
    headers,
  )) {
    const target = doubleQuoted?.replaceAll('\\"', '"') ?? singleQuoted ?? bare;
    if (!/^cfg[ \t]*\(/.test(target) || selectsPlatform(target)) return true;
  }
  return false;
}

const orcaWord = /(?<![a-z0-9])orca(?![a-z0-9])/i;
const orcaIdentifier =
  /(?:(?<![A-Za-z0-9])(?:orca|ORCA)|(?<![A-Z])Orca)(?=[A-Z])/;

// Colours live in the theme block (ui/src/shell/themes/, ADE-11 base, lead
// decision 42); anywhere else in ui/src a raw colour fails. CSS is checked in
// declaration values, TypeScript in string literals and SVG colour attributes.
const themeFolder = "ui/src/shell/themes/";
const namedColour =
  /(?<![-\w])(?:white|black|red|green|blue|gr[ae]y|yellow|orange|purple|pink|silver|navy|maroon|olive|teal|aqua|fuchsia|lime)(?![-\w])/i;
const colourFunction = /(?<![-\w])(?:rgba?|hsla?|hwb|lab|lch|oklab|oklch)\(/i;
const cssHex = /#[0-9a-f]{3,8}(?![0-9a-z_-])/i;
const quotedHex = /["'`]#(?:[0-9a-f]{6}|[0-9a-f]{8})["'`]/i;
const quotedColourFunction =
  /["'`]\s*(?:rgba?|hsla?|hwb|lab|lch|oklab|oklch)\(/i;
const svgColour =
  /\b(?:fill|stroke|stop-color|flood-color|lighting-color|color)=["']#[0-9a-f]{3,8}["']/i;

function withoutComments(contents, css) {
  const block = contents.replace(/\/\*[\s\S]*?\*\//g, " ");
  return css ? block : block.replace(/(^|[^:"'`])\/\/[^\n]*/g, "$1");
}

function rawColour(file, contents) {
  if (file.endsWith(".css")) {
    for (const [, value] of withoutComments(contents, true).matchAll(
      /:\s*([^;{}]+);/g,
    )) {
      if (
        [cssHex, colourFunction, namedColour].some((rule) => rule.test(value))
      )
        return value.trim();
    }
    return null;
  }
  const code = withoutComments(contents, false);
  for (const rule of [quotedHex, quotedColourFunction, svgColour]) {
    const match = code.match(rule);
    if (match) return match[0];
  }
  return null;
}

function checkColours() {
  for (const file of files.filter(
    (path) =>
      path.startsWith("ui/src/") &&
      !path.startsWith(themeFolder) &&
      /\.(css|tsx?)$/.test(path) &&
      !/\.test\.tsx?$/.test(path),
  )) {
    const found = rawColour(file, read(file));
    if (found)
      fail(
        file,
        `raw colour «${found}»: use a theme token from ${themeFolder}`,
      );
  }
}

const presentationProps = new Set([
  "alt",
  "aria-description",
  "aria-label",
  "aria-placeholder",
  "aria-roledescription",
  "aria-valuetext",
  "caption",
  "description",
  "empty",
  "fallback",
  "hint",
  "label",
  "placeholder",
  "qualifier",
  "summary",
  "text",
  "title",
]);

// Follow JSX output positions. Classes, ids, option values, paths and the
// inputs to calls in an expression can contain non-display strings.
function checkInlineStrings(file, contents) {
  const { program, errors } = parseSync(file, contents);
  for (const error of errors) fail(file, error.message);
  const report = (node, value) => {
    if (typeof value !== "string" || !/[\p{Letter}\p{Number}]/u.test(value))
      return;
    const line = contents.slice(0, node.start).split("\n").length;
    fail(
      `${file}:${line}`,
      `inline interface text ${JSON.stringify(value.trim())}: use the language catalogs`,
    );
  };
  const output = (node) => {
    if (!node) return;
    switch (node.type) {
      case "JSXText":
      case "Literal":
        report(node, node.value);
        break;
      case "JSXExpressionContainer":
        output(node.expression);
        break;
      case "TemplateLiteral":
        for (const part of node.quasis) report(part, part.value.cooked);
        node.expressions.forEach(output);
        break;
      case "ConditionalExpression":
        output(node.consequent);
        output(node.alternate);
        break;
      case "LogicalExpression":
        if (node.operator !== "&&") output(node.left);
        output(node.right);
        break;
      case "BinaryExpression":
        if (node.operator === "+") {
          output(node.left);
          output(node.right);
        }
        break;
      case "ArrayExpression":
        node.elements.forEach(output);
        break;
    }
  };

  const visit = (node) => {
    if (!node || typeof node !== "object") return;
    if (node.type === "JSXElement" || node.type === "JSXFragment")
      node.children.forEach(output);
    if (node.type === "JSXAttribute" && presentationProps.has(node.name.name))
      output(node.value);
    for (const child of Object.values(node)) {
      if (Array.isArray(child)) child.forEach(visit);
      else visit(child);
    }
  };
  visit(program);
}

function checkRustTestSkipFixtures() {
  const file = "crates/ade-core/tests/skip_policy_fixture.rs";
  const os = 'std::env::consts::OS != "linux"';
  const reason =
    'ade_platform::fixture_fs::left_out("needs the Linux fixture");';
  const expect = (name, source, refused) => {
    const hits = rustTestSkips(file, source).map(({ name }) => name);
    assert.deepEqual(
      hits,
      refused ? [name] : [],
      `Rust test skip policy: ${name}`,
    );
  };
  for (const [name, source] of [
    [
      "early_unit",
      `#[test] fn early_unit() { if ${os} { RECORD return; } assert!(true); }`,
    ],
    [
      "early_none",
      `fn early_none() -> Option<()> { if ${os} { RECORD return None; } Some(()) }`,
    ],
    [
      "early_false",
      `fn early_false() -> bool { if ${os} { RECORD return false; } true }`,
    ],
    [
      "early_ok",
      `#[test] fn early_ok() -> Result<(), ()> { if ${os} { RECORD return Ok(()); } Ok(()) }`,
    ],
    [
      "pattern",
      `fn qualified() -> Option<()> { (!(${os})).then_some(()) }
      #[test] fn pattern() { let Some(()) = qualified() else { RECORD return; }; }`,
    ],
    [
      "arm",
      `fn arm() -> Result<(), ()> { match std::env::consts::OS {
      "linux" => { assert!(true); Ok(()) }, _ => { RECORD return Ok(()); }
    } }`,
    ],
    [
      "local_item",
      `#[test] fn local_item() { struct Local; if ${os} { RECORD return; } assert!(true); }`,
    ],
  ]) {
    expect(name, source.replace("RECORD", ""), true);
    expect(name, source.replace("RECORD", reason), false);
  }
  expect(
    "whole",
    `#[test] fn whole() { if has_a_probe() { assert!(true); } }`,
    true,
  );
  expect(
    "whole",
    `#[test] fn whole() { if require_probe() { assert!(true); } }`,
    false,
  );
  expect(
    "partial",
    `#[test] fn partial() { if ${os} { assert!(true); return; } assert!(true); }`,
    false,
  );
  expect(
    "match_return",
    `#[test] fn match_return() { match std::env::consts::OS {
    "linux" => assert!(true), _ => return,
  } }`,
    true,
  );
  expect(
    "platform_value",
    `#[test] fn platform_value() {
    let expected = if ${os} { Err(()) } else { Ok(()) };
    assert_eq!(actual(), expected);
  }`,
    false,
  );
  expect(
    "match_value",
    `#[test] fn match_value() -> Result<(), ()> {
    match std::env::consts::OS {
      "linux" => { assert!(true); Ok(()) }, _ => Ok(()),
    }
  }`,
    true,
  );
  expect(
    "fixture",
    "#[test] fn fixture() { let Some(core) = PlanCore::start() else { return; }; }",
    false,
  );
}

function checkProduct() {
  checkRustTestSkipFixtures();
  const known = new Map();
  let exceptionFile;
  const exceptions = new URL(
    "./rust-test-skip-exceptions.txt",
    import.meta.url,
  );
  for (const line of readFileSync(exceptions, "utf8").split(/\r?\n/)) {
    if (!line || line.startsWith("#")) continue;
    const header = line.match(/^\[(crates\/[^\]]+\.rs)\]$/);
    if (header) {
      exceptionFile = header[1];
      continue;
    }
    const entry = line.match(/^(\w+)\t(.+)$/);
    if (!entry || !exceptionFile)
      throw new Error(`Malformed Rust skip exception: ${line}`);
    const [, name, condition] = entry;
    const key = JSON.stringify([exceptionFile, name, condition]);
    known.set(key, (known.get(key) ?? 0) + 1);
  }
  for (const file of files.filter(
    (path) => path === "Cargo.toml" || /^(crates|app|ui)\//.test(path),
  )) {
    const contents = read(file);
    if (
      [file, contents].some(
        (text) => orcaWord.test(text) || orcaIdentifier.test(text),
      )
    ) {
      fail(file, "Orca reference in product code");
    }
    if (/^ui\/src\/.*(?<!\.test)\.tsx$/.test(file))
      checkInlineStrings(file, contents);
    if (file.startsWith("crates/") && file.endsWith(".rs")) {
      for (const { name, condition, line } of rustTestSkips(file, contents)) {
        const key = JSON.stringify([file, name, condition]);
        const remaining = known.get(key);
        if (remaining === 1) known.delete(key);
        else if (remaining) known.set(key, remaining - 1);
        else
          fail(
            `${file}:${line}`,
            `Rust test or fixture ${name} leaves on a platform condition without a left_out reason`,
          );
      }
    }
    if (file.startsWith("crates/ade-platform/")) continue;

    const platformSpecific = file.endsWith(".rs")
      ? selectsPlatform(contents)
      : /(^|\/)Cargo\.toml$/.test(file) && cargoTargetSelectsPlatform(contents);
    if (platformSpecific) {
      fail(file, "OS-specific cfg belongs in crates/ade-platform");
    }
  }
  for (const key of known.keys()) {
    const [file, name] = JSON.parse(key);
    fail(file, `Remove the obsolete Rust test skip exception for ${name}`);
  }
}

function checkMacosBundle() {
  const overlayPath = "app/src-tauri/tauri.macos.conf.json";
  let overlay;
  try {
    overlay = JSON.parse(read(overlayPath));
  } catch {
    fail(overlayPath, "the macOS overlay must be valid JSON");
  }

  // Cargo checks auto-merge this overlay before any sidecar is staged.
  const bundle = overlay?.bundle ?? {};
  if (
    Object.hasOwn(bundle, "externalBin") ||
    Object.hasOwn(bundle, "external-bin")
  ) {
    fail(
      overlayPath,
      "declare the macOS sidecar only in scripts/bundle-macos.sh",
    );
  }

  const script = "scripts/bundle-macos.sh";
  const sidecar = read(script).match(
    /^\s*--config '[^'\n]*"externalBin"\s*:\s*\[\s*"binaries\/([\w.-]+)"\s*\]/m,
  )?.[1];
  if (!sidecar) {
    fail(script, "the macOS bundle config must declare one sidecar");
    return;
  }

  const plist = "app/src-tauri/platform/macos/io.github.dxvsi.ade.core.plist";
  const programs = [
    ...read(plist)
      .replace(/<!--[\s\S]*?-->/g, "")
      .matchAll(/<key>BundleProgram<\/key>\s*(?:<string>([^<]*)<\/string>)?/g),
  ];
  const expectedProgram = `Contents/MacOS/${sidecar}`;
  if (programs.length !== 1 || programs[0][1] !== expectedProgram) {
    fail(
      plist,
      `BundleProgram must match the bundled sidecar at ${expectedProgram}`,
    );
  }
}

// ADE-93: a spec under ui/e2e fakes the desktop bridge and takes its
// screenshots through ui/e2e/support/core-build.ts, so the window and the fake
// core report one build and a build banner cannot reach a screenshot unseen.
// core-build.spec.ts tests the banner and keeps its own mismatched builds.
const e2eModule = "ui/e2e/support/core-build.ts";

/** The text inside the parentheses that open at `open`, or "" when unclosed. */
function callArguments(code, open) {
  let depth = 0;
  for (let index = open; index < code.length; index++) {
    if (code[index] === "(") depth++;
    if (code[index] === ")" && --depth === 0) return code.slice(open, index);
  }
  return "";
}

/** What a spec does that bypasses the shared module, or null. */
function e2eBypass(contents) {
  const code = withoutComments(contents, false);
  if (/\.screenshot\s*\(/.test(code))
    return `takes a screenshot directly; call shot from ${e2eModule}, which refuses a page with the build banner`;
  for (const call of code.matchAll(/\.addInitScript\s*\(/g)) {
    const args = callArguments(code, call.index + call[0].length - 1);
    const bridge = /^\(\s*([A-Za-z_$][\w$]*)\s*[,)]/.exec(args)?.[1];
    const start = bridge ? code.indexOf(`function ${bridge}`) : -1;
    const body =
      start < 0 ? "" : code.slice(start, code.indexOf("\n}\n", start));
    if (args.includes("desktop_build") || body.includes("desktop_build"))
      return `fakes the desktop bridge through addInitScript; call addCoreBridge from ${e2eModule}, which reports one build for the window and the core`;
  }
  return null;
}

function checkE2eFixtures() {
  const self = "scripts/check-policy.mjs";
  for (const [name, source, refused] of [
    ["a direct screenshot", "await page.screenshot({ path });", true],
    [
      "a chained screenshot",
      "await page\n  .locator('.a')\n  .screenshot();",
      true,
    ],
    [
      "a bridge function behind addInitScript",
      'function coreBridge(setup) {\n  switch (c) {\n    case "desktop_build":\n      return 1;\n  }\n}\nawait page.addInitScript(coreBridge, {});',
      true,
    ],
    [
      "an inline bridge",
      'await page.addInitScript(() => { invoke("desktop_build"); });',
      true,
    ],
    ["a screenshot in a comment", "// page.screenshot() is wrapped\n", false],
    ["the shared screenshot", "await shot(page, { path });", false],
    [
      "the shared bridge",
      'function coreBridge(setup) {\n  const x = "desktop_build";\n}\nawait addCoreBridge(page, coreBridge, {});',
      false,
    ],
    [
      "an unrelated init script",
      "await page.addInitScript(() => { window.a = 1; });",
      false,
    ],
  ])
    if ((e2eBypass(source) !== null) !== refused)
      fail(self, `the e2e rule misjudges ${name}`);
}

function checkE2e() {
  checkE2eFixtures();
  for (const file of files.filter(
    (path) =>
      /^ui\/e2e\/(?:.+\/)?[^/]+\.spec\.ts$/.test(path) &&
      path !== "ui/e2e/core-build.spec.ts",
  )) {
    const problem = e2eBypass(read(file));
    if (problem) fail(file, problem);
  }
}

// Workflows run in ade-hq/ade. Only the dedicated page side-run workflow may
// name the owned runner group. No job reads a secret; tokens are read-only.
// Actions are GitHub's own, pinned by commit, and container images by digest.
// Each job's `if` must come out false in a fork or private copy.
//
// A fork's pull request can edit these files, so these rules alone do not keep
// it away from an owned machine. The runner group restricts the workflow and
// the runner checks the push before loading any steps. An outside contributor's
// run waits for a maintainer's approval, and GitHub gives a fork's pull request
// a read-only token and no secrets. `pull_request_target`, `workflow_run` and
// comment triggers, which would run with this repository's rights, are refused.
const ownRepository = "ade-hq/ade";
const hostedLabels = new Set(["ubuntu-24.04", "windows-2025", "macos-15"]);
const pageCompanionWorkflow = ".github/workflows/page-side-companion.yml";
const pageControllerWorkflow = ".github/workflows/page-side.yml";
const ownedPageWorkflow = ".github/workflows/page-side-owned.yml";
const ownedPageCall = `${ownRepository}/${ownedPageWorkflow}@`;
const pageOwnedSwitch = "vars.PAGE_SIDE_OWNED_ENABLED=='true'";
const fullPagePin = /^(?!0{40}$)[0-9a-f]{40}$/;
const pageSideBranches = "real/page-side/**";
const ownedPageTarget = { group: "ci-linux", labels: "ci-linux-probe-a" };
const ownedPagePushGuard = [
  `github.repository=='${ownRepository}'`,
  "github.event_name=='push'",
  `github.event.repository.full_name=='${ownRepository}'`,
  "github.event.repository.fork==false",
  "github.ref_type=='branch'",
  "github.event.deleted==false",
  "github.run_attempt==1",
];
const allowedTriggers = new Set([
  "push",
  "pull_request",
  "schedule",
  "workflow_dispatch",
]);

function eventIn(repository, eventName, pullRequest = {}) {
  return {
    github: {
      event_name: eventName,
      repository,
      ref: "refs/heads/main",
      event: eventName === "pull_request" ? { pull_request: pullRequest } : {},
    },
    needs: {},
    vars: {},
  };
}
const forkPullRequest = {
  head: { repo: { full_name: "someone/ade" } },
  base: { repo: { full_name: ownRepository } },
};
const elsewhere = [
  ["a push in a fork", eventIn("someone/ade", "push")],
  ["a push in a private copy", eventIn("owner/ade-private", "push")],
  ["a schedule in a fork", eventIn("someone/ade", "schedule")],
  ["a manual run in a fork", eventIn("someone/ade", "workflow_dispatch")],
  [
    "a pull request inside a fork",
    eventIn("someone/ade", "pull_request", {
      head: { repo: { full_name: "someone/ade" } },
      base: { repo: { full_name: "someone/ade" } },
    }),
  ],
];
const here = [
  ["a push", eventIn(ownRepository, "push")],
  ["a schedule", eventIn(ownRepository, "schedule")],
  [
    "a fork's pull request",
    eventIn(ownRepository, "pull_request", forkPullRequest),
  ],
];

// The subset of the GitHub Actions expression language a job guard needs:
// literals, context paths, ==, !=, !, &&, || and parentheses, with GitHub's
// case-insensitive string comparison and number coercion. Anything else
// throws, so a guard the policy cannot read fails the check.
const truthy = (value) =>
  !(
    value === false ||
    value === null ||
    value === "" ||
    value === 0 ||
    Number.isNaN(value)
  );

function evaluate(source, context) {
  const tokens = [];
  const pattern =
    /\s*(?:('(?:[^']|'')*')|(\|\||&&|==|!=|[!().])|(-?\d+(?:\.\d+)?)|([A-Za-z_][\w-]*))/y;
  for (let at = 0; at < source.length;) {
    pattern.lastIndex = at;
    const match = pattern.exec(source);
    if (!match) {
      if (!source.slice(at).trim()) break;
      throw new Error(`cannot read «${source.slice(at)}»`);
    }
    at = pattern.lastIndex;
    const [, string, operator, number, word] = match;
    if (string !== undefined)
      tokens.push({ value: string.slice(1, -1).replaceAll("''", "'") });
    else if (number !== undefined) tokens.push({ value: Number(number) });
    else if (operator !== undefined) tokens.push({ op: operator });
    else tokens.push({ word });
  }
  let index = 0;
  const peek = () => tokens[index];
  const take = (op) => {
    if (peek()?.op !== op) throw new Error(`expected ${op}`);
    index++;
  };
  const number = (value) =>
    value === null
      ? 0
      : typeof value === "boolean"
        ? Number(value)
        : typeof value === "string"
          ? value.trim() === ""
            ? 0
            : Number(value)
          : value;
  const equal = (left, right) => {
    if (typeof left === "string" && typeof right === "string")
      return left.toLowerCase() === right.toLowerCase();
    const object = (value) => value !== null && typeof value === "object";
    if (object(left) || object(right)) return left === right;
    return number(left) === number(right);
  };
  const primary = () => {
    const token = tokens[index++];
    if (!token) throw new Error("unexpected end");
    if ("value" in token) return token.value;
    if (token.op === "(") {
      const value = or();
      take(")");
      return value;
    }
    if (!token.word) throw new Error(`unexpected ${token.op}`);
    const literals = { true: true, false: false, null: null };
    if (token.word in literals) return literals[token.word];
    if (peek()?.op === "(") {
      take("(");
      take(")");
      const status = { success: true, always: true, failure: false };
      if (!(token.word in status))
        throw new Error(`unsupported function ${token.word}()`);
      return status[token.word];
    }
    if (!(token.word in context))
      throw new Error(`unknown context ${token.word}`);
    let value = context[token.word];
    while (peek()?.op === ".") {
      take(".");
      const key = tokens[index++]?.word;
      if (!key) throw new Error("expected a property name");
      value =
        value !== null && typeof value === "object" && key in value
          ? value[key]
          : null;
    }
    return value;
  };
  const comparison = () => {
    const left = primary();
    const op = peek()?.op;
    if (op !== "==" && op !== "!=") return left;
    index++;
    const same = equal(left, primary());
    return op === "==" ? same : !same;
  };
  const unary = () => {
    if (peek()?.op !== "!") return comparison();
    index++;
    return !truthy(unary());
  };
  const and = () => {
    let value = unary();
    while (peek()?.op === "&&") {
      index++;
      const right = unary();
      value = truthy(value) ? right : value;
    }
    return value;
  };
  const or = () => {
    let value = and();
    while (peek()?.op === "||") {
      index++;
      const right = and();
      value = truthy(value) ? value : right;
    }
    return value;
  };
  const value = or();
  if (index !== tokens.length) throw new Error("unexpected trailing tokens");
  return value;
}

// A job without `if` runs on every event; `${{ }}` around the whole value is
// optional, and a value with text outside it is a non-empty string, true.
function runsFor(condition, context) {
  if (condition === undefined) return true;
  if (typeof condition === "boolean") return condition;
  if (typeof condition !== "string") throw new Error("if must be a string");
  const wrapped = condition.trim().match(/^\$\{\{([\s\S]*)\}\}$/);
  const source = wrapped ? wrapped[1] : condition;
  if (source.includes("${{")) throw new Error("if mixes text and ${{ }}");
  return truthy(evaluate(source, context));
}

// The guard's own fixtures: if the evaluator stops telling this repository
// from a copy, the policy fails before it judges any workflow.
function checkGuardFixtures() {
  const guard = `github.repository == '${ownRepository}'`;
  const self = "scripts/check-policy.mjs";
  for (const [event, context] of elsewhere) {
    if (runsFor(guard, context)) fail(self, `the guard runs on ${event}`);
    if (!runsFor(undefined, context))
      fail(self, `a job without if skips ${event}`);
  }
  for (const [event, context] of here)
    if (!runsFor(guard, context)) fail(self, `the guard skips ${event}`);
  for (const [condition, names] of [
    [guard, true],
    [`${"$"}{{ always() && ${guard} }}`, true],
    [`(${guard}) && needs.plan.outputs.lane == 'full'`, false],
    [`${guard} || needs.plan.outputs.lane == 'full'`, false],
    ["needs.plan.outputs.lane == 'full'", false],
    [`${guard} && needs.plan.result == 'success'`, true],
  ])
    if (namesRepository(condition) !== names)
      fail(self, `the repository rule misreads ${condition}`);
}

function checkTriggers(file, on) {
  const triggers =
    typeof on === "string"
      ? [on]
      : Array.isArray(on)
        ? on
        : on && typeof on === "object"
          ? Object.keys(on)
          : [];
  if (!triggers.length) fail(file, "workflow must declare its triggers");
  for (const trigger of triggers)
    if (
      !allowedTriggers.has(trigger) &&
      !(file === ownedPageWorkflow && trigger === "workflow_call")
    )
      fail(
        file,
        `trigger ${trigger} is not a push to a branch, a pull request, a schedule or a manual run`,
      );
  if (!triggers.includes("push")) return;
  // Without a branches filter a push trigger also fires for every tag push.
  const push =
    on && typeof on === "object" && !Array.isArray(on) ? on.push : null;
  const branches = push && typeof push === "object" ? push.branches : undefined;
  if (
    !Array.isArray(branches) ||
    !branches.length ||
    "tags" in push ||
    "tags-ignore" in push
  )
    fail(file, "push must name its branches and no tags");
}

function readOnlyPermissions(permissions) {
  return (
    permissions &&
    typeof permissions === "object" &&
    !Array.isArray(permissions) &&
    Object.values(permissions).every(
      (value) => value === "read" || value === "none",
    )
  );
}

// Read or none for every scope; the workflow must say so itself.
function checkPermissions(file, where, permissions, required) {
  if (permissions === undefined && !required) return;
  if (!readOnlyPermissions(permissions))
    fail(file, `${where} permissions must be read or none for each scope`);
}

// The parts that `&&` joins at the top of a condition, without white space.
// Each of them must hold; none when `||` stands at the top.
function conjuncts(condition) {
  if (typeof condition !== "string") return [];
  const wrapped = condition.trim().match(/^\$\{\{([\s\S]*)\}\}$/);
  const source = wrapped ? wrapped[1] : condition;
  const parts = [""];
  let depth = 0;
  let quoted = false;
  for (let i = 0; i < source.length; i++) {
    const char = source[i];
    if (char === "'") quoted = !quoted;
    else if (!quoted && char === "(") depth++;
    else if (!quoted && char === ")") depth--;
    else if (!quoted && depth === 0 && source.startsWith("||", i)) return [];
    else if (!quoted && depth === 0 && source.startsWith("&&", i)) {
      parts.push("");
      i++;
      continue;
    }
    parts[parts.length - 1] += char;
  }
  return parts.map((part) => part.replace(/\s+/g, ""));
}

// The job's own `if` requires the repository, as a conjunct at the top:
// then no output of another job can make it run in a copy.
function namesRepository(condition) {
  return conjuncts(condition).includes(`github.repository=='${ownRepository}'`);
}

function checkGuard(file, name, condition) {
  if (!namesRepository(condition))
    fail(
      file,
      `job ${name}: if must require github.repository == '${ownRepository}'`,
    );
  for (const [event, context] of elsewhere) {
    let runs;
    try {
      runs = runsFor(condition, context);
    } catch (error) {
      fail(file, `job ${name}: if cannot be evaluated: ${error.message}`);
      return;
    }
    if (runs) fail(file, `job ${name} runs for ${event}`);
  }
}

function ownedPageIssue(file, name, job, on) {
  if (
    name !== "page" ||
    ![ownedPageWorkflow, pageCompanionWorkflow].includes(file)
  )
    return "only the dedicated page side-run workflow may use the owned runner";
  if (!ownedPagePushGuard.every((part) => conjuncts(job.if).includes(part)))
    return "the owned runner requires a branch push in this repository";
  if (job.environment !== undefined || job.secrets !== undefined)
    return "the owned page job cannot use an environment or secrets";

  if (file === ownedPageWorkflow) {
    const target = job["runs-on"];
    if (
      !target ||
      Object.keys(target).length !== 2 ||
      target.group !== ownedPageTarget.group ||
      target.labels !== ownedPageTarget.labels
    )
      return "the owned page job must use its dedicated runner group and label";
    if (on !== "workflow_call")
      return "the owned page workflow is callable only, with no inputs or secrets";
    if (!startsWithPageGrant(job.steps))
      return "the owned page job must verify its grant before checkout and every workload step";
    return null;
  }

  if (
    !on?.push ||
    Object.keys(on).length !== 1 ||
    Object.keys(on.push).length !== 1 ||
    !Array.isArray(on.push.branches) ||
    on.push.branches.length !== 1 ||
    on.push.branches[0] !== pageSideBranches
  )
    return "the page companion requires a push to a page side-run branch";
  if (!pageCompanionPin(job) || job.with !== undefined)
    return "the page companion must call the pinned owned page workflow without inputs";
  if (!conjuncts(job.if).includes(pageOwnedSwitch))
    return "the page companion must require the repository's owned runner switch";
  return null;
}

function pageCompanionPin(job) {
  const call = job?.uses;
  if (typeof call !== "string" || !call.startsWith(ownedPageCall)) return null;
  const pin = call.slice(ownedPageCall.length);
  return fullPagePin.test(pin) ? pin : null;
}

function pageWorkflowPairIssue(companion, controller) {
  if (companion === undefined && controller === undefined) return null;
  const pin = pageCompanionPin(companion?.jobs?.page);
  if (!pin)
    return "the page companion must pin a nonzero reusable workflow SHA";
  const steps = controller?.jobs?.route?.steps;
  const route =
    Array.isArray(steps) && steps.filter((step) => step?.id === "route");
  const env = route?.length === 1 ? route[0].env : undefined;
  if (
    typeof env?.PAGE_OWNED_WORKFLOW_SHA !== "string" ||
    !fullPagePin.test(env.PAGE_OWNED_WORKFLOW_SHA)
  )
    return "the page controller must pin a nonzero reusable workflow SHA";
  if (env.PAGE_OWNED_WORKFLOW_SHA !== pin)
    return "the page companion and controller pins must match";
  const enabled = env.PAGE_SIDE_OWNED_ENABLED;
  if (
    typeof enabled !== "string" ||
    enabled.replace(/\s+/g, "") !== "${{" + pageOwnedSwitch + "}}"
  )
    return "the page controller must use the repository's owned runner switch";
  return null;
}

function startsWithPageGrant(steps) {
  if (!Array.isArray(steps) || steps.length < 2) return false;
  const [grant, ...work] = steps;
  return (
    grant?.id === "grant" &&
    typeof grant.run === "string" &&
    grant.uses === undefined &&
    grant.if === undefined &&
    grant["continue-on-error"] === undefined &&
    work.every((step) =>
      conjuncts(step?.if).includes("steps.grant.outputs.granted=='true'"),
    )
  );
}

function checkOwnedPageFixtures() {
  const callable = "workflow_call";
  const push = { push: { branches: [pageSideBranches] } };
  const guard = ownedPagePushGuard.join(" && ");
  const job = {
    "runs-on": ownedPageTarget,
    if: guard,
    steps: [
      { id: "grant", run: "verify-grant" },
      { uses: "actions/checkout", if: "steps.grant.outputs.granted == 'true'" },
    ],
  };
  const caller = {
    uses: ownedPageCall + "a".repeat(40),
    if: `${guard} && ${pageOwnedSwitch}`,
  };
  assert.equal(ownedPageIssue(ownedPageWorkflow, "page", job, callable), null);
  assert.equal(
    ownedPageIssue(pageCompanionWorkflow, "page", caller, push),
    null,
  );
  assert.ok(readOnlyPermissions({ actions: "read", contents: "read" }));
  assert.ok(!readOnlyPermissions({ actions: "write" }));

  const refuses = (file, candidate, triggers, reason) =>
    assert.match(ownedPageIssue(file, "page", candidate, triggers), reason);
  for (const file of [
    ".github/workflows/quick.yml",
    ".github/workflows/gate.yml",
  ])
    for (const candidate of [job, caller])
      refuses(file, candidate, callable, /dedicated/);
  for (const trigger of ["pull_request", "workflow_dispatch"]) {
    refuses(
      ownedPageWorkflow,
      job,
      { workflow_call: null, [trigger]: {} },
      /callable only/,
    );
    refuses(
      pageCompanionWorkflow,
      caller,
      { ...push, [trigger]: {} },
      /requires a push/,
    );
  }
  for (const missing of ownedPagePushGuard) {
    const ifWithoutCheck = ownedPagePushGuard
      .filter((part) => part !== missing)
      .join(" && ");
    refuses(
      ownedPageWorkflow,
      { ...job, if: ifWithoutCheck },
      callable,
      /requires a branch push/,
    );
  }
  const ownPush = eventIn(ownRepository, "push");
  ownPush.github.ref_type = "branch";
  ownPush.github.run_attempt = 1;
  ownPush.github.event = {
    repository: { full_name: ownRepository, fork: false },
    deleted: false,
  };
  assert.equal(runsFor(guard, ownPush), true);
  assert.equal(runsFor(caller.if, ownPush), false);
  ownPush.vars.PAGE_SIDE_OWNED_ENABLED = "true";
  assert.equal(runsFor(caller.if, ownPush), true);
  for (const context of [
    eventIn(ownRepository, "pull_request", forkPullRequest),
    eventIn(ownRepository, "pull_request"),
    eventIn(ownRepository, "workflow_dispatch"),
    eventIn("someone/ade", "push"),
    {
      github: {
        ...ownPush.github,
        event: {
          ...ownPush.github.event,
          repository: { full_name: "someone/ade", fork: true },
        },
      },
    },
  ])
    assert.equal(runsFor(guard, context), false);
  refuses(
    ownedPageWorkflow,
    { ...job, environment: "ci" },
    callable,
    /environment or secrets/,
  );
  refuses(
    ownedPageWorkflow,
    { ...job, steps: job.steps.toReversed() },
    callable,
    /before checkout/,
  );
  refuses(
    ownedPageWorkflow,
    { ...job, steps: [job.steps[0], { uses: "actions/checkout" }] },
    callable,
    /before checkout/,
  );
  refuses(
    pageCompanionWorkflow,
    { ...caller, secrets: "inherit" },
    push,
    /environment or secrets/,
  );
  const unpinned = { ...caller, uses: caller.uses.replace(/@.*$/, "@main") };
  refuses(pageCompanionWorkflow, unpinned, push, /must call the pinned/);
  refuses(pageCompanionWorkflow, { ...caller, if: guard }, push, /switch/);

  const companion = (pin) => ({
    jobs: { page: { ...caller, uses: ownedPageCall + pin } },
  });
  const controller = (pin, enabled = "${{" + pageOwnedSwitch + "}}") => ({
    jobs: {
      route: {
        steps: [
          {
            id: "route",
            env: {
              PAGE_OWNED_WORKFLOW_SHA: pin,
              PAGE_SIDE_OWNED_ENABLED: enabled,
            },
          },
        ],
      },
    },
  });
  const reviewed = "a".repeat(40);
  const zeros = "0".repeat(40);
  assert.equal(pageWorkflowPairIssue(undefined, undefined), null);
  assert.equal(
    pageWorkflowPairIssue(companion(reviewed), controller(reviewed)),
    null,
  );
  assert.match(
    pageWorkflowPairIssue(companion(zeros), controller(reviewed)),
    /companion.*nonzero/,
  );
  assert.match(
    pageWorkflowPairIssue(companion(reviewed), controller(zeros)),
    /controller.*nonzero/,
  );
  assert.match(
    pageWorkflowPairIssue(companion(reviewed), controller("b".repeat(40))),
    /pins must match/,
  );
  assert.match(
    pageWorkflowPairIssue(companion(reviewed), controller(reviewed, "true")),
    /switch/,
  );
}

// A literal GitHub-hosted label, or `${{ matrix.os }}` over such labels.
function checkRunner(file, name, job, on) {
  const runsOn = job?.["runs-on"];
  if (
    file === ownedPageWorkflow ||
    file === pageCompanionWorkflow ||
    "uses" in job ||
    (runsOn && typeof runsOn === "object" && !Array.isArray(runsOn))
  ) {
    const issue = ownedPageIssue(file, name, job, on);
    if (issue) fail(file, `job ${name}: ${issue}`);
    return;
  }
  if (
    typeof runsOn === "string" &&
    /^\$\{\{\s*matrix\.os\s*\}\}$/.test(runsOn)
  ) {
    const matrix = job?.strategy?.matrix;
    const values = [
      ...(Array.isArray(matrix?.os) ? matrix.os : []),
      ...(Array.isArray(matrix?.include)
        ? matrix.include.map((entry) => entry?.os)
        : []),
    ];
    if (!values.length || !values.every((label) => hostedLabels.has(label)))
      fail(file, `job ${name}: matrix.os must list GitHub-hosted labels only`);
    return;
  }
  const labels = Array.isArray(runsOn) ? runsOn : [runsOn];
  if (labels.length !== 1 || !hostedLabels.has(labels[0]))
    fail(
      file,
      `job ${name} must run on one GitHub-hosted label: ${[...hostedLabels].join(", ")}`,
    );
}

const pinnedImage = /^[a-z0-9][\w./-]*(?::[\w.-]+)?@sha256:[0-9a-f]{64}$/;
const pinnedAction = /^actions\/[\w.-]+(?:\/[\w./-]+)?@[0-9a-f]{40}$/;

function checkJob(file, name, job, on) {
  if (!job || typeof job !== "object") {
    fail(file, `job ${name} is not a mapping`);
    return;
  }
  checkGuard(file, name, job.if);
  checkRunner(file, name, job, on);
  checkPermissions(file, `job ${name}`, job.permissions, false);
  for (const [kind, value] of [
    ["container", job.container],
    ...Object.entries(job.services ?? {}).map(([service, value]) => [
      `service ${service}`,
      value,
    ]),
  ]) {
    if (value === undefined) continue;
    const image = typeof value === "string" ? value : value?.image;
    if (typeof image !== "string" || !pinnedImage.test(image))
      fail(file, `job ${name}: ${kind} image must be pinned by digest`);
  }
  for (const step of Array.isArray(job.steps) ? job.steps : []) {
    if (step?.uses === undefined) continue;
    if (typeof step.uses !== "string" || !pinnedAction.test(step.uses)) {
      fail(
        file,
        `job ${name}: ${step.uses} is not a GitHub action pinned by commit`,
      );
      continue;
    }
    if (
      step.uses.startsWith("actions/checkout@") &&
      step.with?.["persist-credentials"] !== false
    )
      fail(file, `job ${name}: checkout must not keep the token`);
  }
}

// The quick checks quote what they reject: the formatter and linter print
// code, the types print source lines, the product policy prints interface
// text. In a public log the first of them to meet a pasted private line must
// be the private-content check, whose findings leave the text out. So a step
// that runs one of them comes after an unconditional step that runs exactly
// `node scripts/check-public.mjs`, in its own job or in a job it needs and
// does not outlive (no always(), failure() or cancelled() in its if).
const quotesSource =
  /\b(?:check-policy\.mjs|prettier|oxlint|tsc)\b|\bbun run (?:check|check:source|format:check|lint|types)\b/;

function privateCheckOrder(steps) {
  const list = Array.isArray(steps) ? steps : [];
  const runs = (step) => (typeof step?.run === "string" ? step.run : "");
  const quoting = list.findIndex((step) => quotesSource.test(runs(step)));
  const check = list.findIndex(
    (step) =>
      step?.if === undefined &&
      !step?.["continue-on-error"] &&
      runs(step).trim() === "node scripts/check-public.mjs",
  );
  return { quoting, first: check >= 0 && (quoting < 0 || check < quoting) };
}

// The jobs that quote source before the private-content check has passed.
function privateCheckLate(jobs) {
  const covered = (name, seen) => {
    const job = jobs[name];
    if (seen.has(name) || !job || typeof job !== "object") return false;
    seen.add(name);
    if (job["continue-on-error"]) return false;
    if (privateCheckOrder(job.steps).first) return true;
    if (/\b(?:always|failure|cancelled)\s*\(/.test(String(job.if ?? "")))
      return false;
    const needs = [job.needs ?? []].flat();
    return needs.some((need) => covered(need, seen));
  };
  return Object.entries(jobs)
    .filter(([, job]) => privateCheckOrder(job?.steps).quoting >= 0)
    .filter(([name]) => !covered(name, new Set()))
    .map(([name]) => name);
}

// The order rule's own fixtures, as checkGuardFixtures does for the guard.
function checkPrivateCheckFixtures() {
  const self = "scripts/check-policy.mjs";
  const first = {
    steps: [
      { run: "node scripts/check-public.mjs" },
      { run: "bun run lint\nnode scripts/check-policy.mjs" },
    ],
  };
  const late = {
    steps: [
      { run: "bun run format:check\nnode scripts/check-policy.mjs" },
      { run: "node scripts/check-public.mjs" },
    ],
  };
  const after = (plan, extra = {}) => ({
    plan,
    check: {
      needs: ["plan"],
      steps: [{ run: "bun run check:source" }],
      ...extra,
    },
  });
  for (const [what, jobs, refused] of [
    ["the private check first", { plan: first }, []],
    ["the policy before the private check", { plan: late }, ["plan"]],
    ["a job after one that checks first", after(first), []],
    ["a job after one that checks late", after(late), ["plan", "check"]],
    [
      "a job that outlives the check",
      after(first, { if: "always()" }),
      ["check"],
    ],
    [
      "a private check that prints the text",
      {
        plan: {
          steps: [
            { run: "node scripts/check-public.mjs --show-matches" },
            { run: "bun run types" },
          ],
        },
      },
      ["plan"],
    ],
    [
      "a private check that may be skipped",
      {
        plan: {
          steps: [
            {
              if: "github.event_name == 'push'",
              run: "node scripts/check-public.mjs",
            },
            { run: "bun run lint" },
          ],
        },
      },
      ["plan"],
    ],
  ])
    if (privateCheckLate(jobs).join() !== refused.join())
      fail(self, `the private-check order rule misjudges ${what}`);
}

// A skipped required check counts as passing, and main's ruleset counts the
// `gate` check of a push run only (ADE-116). So a workflow with a `gate` job,
// by id or by name, takes pushes to main and to full/** and no other branch;
// the full gate of a branch is a push of its head to full/<branch>. A run on
// any other branch push publishes no gate check at all, and for a branch the
// required check stays missing until that push.
function checkGateName(file, workflow, jobs) {
  const named = Object.entries(jobs).some(
    ([id, job]) =>
      id.toLowerCase() === "gate" ||
      String(job?.name ?? "").toLowerCase() === "gate",
  );
  if (!named) return;
  const on = workflow?.on;
  const pushes =
    typeof on === "string"
      ? on === "push"
      : Array.isArray(on)
        ? on.includes("push")
        : Boolean(on) && typeof on === "object" && "push" in on;
  if (!pushes) return;
  const branches =
    on && typeof on === "object" && !Array.isArray(on)
      ? on.push?.branches
      : undefined;
  const allowed = ["main", "full/**"];
  if (
    !Array.isArray(branches) ||
    branches.length !== allowed.length ||
    !allowed.every((branch) => branches.includes(branch))
  )
    fail(
      file,
      "a workflow with a gate job takes pushes to main and full/** only: a quick push must publish no gate check",
    );
}

function browserMatrixShards(matrix, lane, shards = '["all"]', job = "") {
  const expression =
    typeof matrix?.shard === "string" &&
    matrix.shard.trim().match(/^\$\{\{\s*fromJSON\(([\s\S]*)\)\s*\}\}$/)?.[1];
  if (!expression || Object.keys(matrix).length !== 1) return;
  try {
    return JSON.parse(
      evaluate(expression, {
        needs: { plan: { outputs: { lane, shards, job } } },
      }),
    );
  } catch {
    return undefined;
  }
}

const fullLaneStep = (step) =>
  step.if === "needs.plan.outputs.lane == 'full'" && !step["continue-on-error"];

function requireBrowserShardGate(jobs) {
  const gate = jobs.gate;
  for (const engine of ["webkit", "chromium"]) {
    const id = `browser-${engine}`;
    const total = browserShards[engine];
    const matrix = jobs[id]?.strategy?.matrix;
    assert.deepEqual(
      browserMatrixShards(matrix, "full"),
      shardNumbers(engine),
      `${id} must use ${total} shards in the full lane`,
    );
    assert.deepEqual(
      browserMatrixShards(matrix, "dispatch"),
      ["all"],
      `${id} must use one job outside the full lane`,
    );
    assert.deepEqual(
      browserMatrixShards(matrix, "dispatch", '["2"]'),
      ["2"],
      `${id} must run the shard that a manual run chose`,
    );
    // The plan names the job of a manual run and of no other.
    assert.deepEqual(
      browserMatrixShards(matrix, "dispatch", '["all"]', id),
      shardNumbers(engine),
      `${id} must run every shard when a manual run takes the whole job`,
    );
    assert.deepEqual(
      browserMatrixShards(matrix, "dispatch", '["2"]', id),
      ["2"],
      `${id} must run only the shard that a manual run of it chose`,
    );
    for (const lane of ["shots", "shots-webkit"])
      assert.deepEqual(
        browserMatrixShards(matrix, lane),
        ["all"],
        `${id} must take its captures in one job`,
      );
    assert.ok(
      jobs[id].name?.startsWith(
        `Browser e2e (${engineNames[engine]})\${{ matrix.shard != 'all' && format(' shard {0}/${total}', matrix.shard)`,
      ),
      `${id} must name its shards out of ${total}, as the merge guard knows them`,
    );
    assert.equal(
      jobs[id].env?.ADE_BROWSER_SHARD_TOTAL,
      String(total),
      `${id} must split the tests into ${total} shards`,
    );
    assert.ok(gate?.needs?.includes(id), `gate must need ${id}`);
  }

  const steps = gate?.steps ?? [];
  const download = steps.findIndex(
    (step) =>
      fullLaneStep(step) &&
      step.uses?.startsWith("actions/download-artifact@") &&
      step.with?.pattern === "ade-shard-selection-*" &&
      step.with.path === "${{ runner.temp }}/ade-browser-selections" &&
      !step.with["merge-multiple"],
  );
  assert.ok(
    download >= 0,
    "gate must download the browser test selections in the full lane",
  );
  const verify = steps.findIndex(
    (step) =>
      fullLaneStep(step) &&
      step.run?.trim() ===
        'node scripts/ci/browser-shards.mjs "$RUNNER_TEMP/ade-browser-selections"',
  );
  assert.ok(
    verify > download,
    "gate must verify browser test selections after downloading them",
  );
}

function checkBrowserShardGate(file, jobs) {
  try {
    requireBrowserShardGate(jobs);
  } catch (error) {
    fail(file, error.message);
    return;
  }
  const missingVerifier = structuredClone(jobs);
  missingVerifier.gate.steps = missingVerifier.gate.steps.filter(
    (step) => !step.run?.includes("scripts/ci/browser-shards.mjs"),
  );
  assert.throws(
    () => requireBrowserShardGate(missingVerifier),
    /must verify browser test selections/,
  );

  for (const engine of Object.keys(browserShards)) {
    const id = `browser-${engine}`;
    const total = browserShards[engine];
    const fewer = JSON.stringify(shardNumbers(engine).slice(0, -1));
    for (const shards of ['["1"]', fewer]) {
      const tooFew = structuredClone(jobs);
      tooFew[id].strategy.matrix = {
        shard: `\${{ fromJSON(needs.plan.outputs.lane == 'full' && '${shards}' || needs.plan.outputs.shards) }}`,
      };
      assert.throws(
        () => requireBrowserShardGate(tooFew),
        new RegExp(`${id} must use ${total} shards`),
      );
    }

    // One job for a whole manual run, fewer shards than the full lane has, every
    // shard where one was chosen, and shards for a capture.
    const every = JSON.stringify(shardNumbers(engine));
    const inFull = "needs.plan.outputs.lane == 'full'";
    const byHand = `needs.plan.outputs.job == '${id}'`;
    const whole = `${byHand} && needs.plan.outputs.shards == '["all"]'`;
    for (const [shards, message] of [
      [
        `${inFull} && '${every}' || needs.plan.outputs.shards`,
        "must run every shard when a manual run takes the whole job",
      ],
      [
        `${inFull} && '${every}' || ${whole} && '${fewer}' || needs.plan.outputs.shards`,
        "must run every shard when a manual run takes the whole job",
      ],
      [
        `(${inFull} || ${byHand}) && '${every}' || needs.plan.outputs.shards`,
        "must run only the shard that a manual run of it chose",
      ],
      [
        `(${inFull} || ${whole} || needs.plan.outputs.lane == 'shots') && '${every}' || needs.plan.outputs.shards`,
        "must take its captures in one job",
      ],
    ]) {
      const wrongShards = structuredClone(jobs);
      wrongShards[id].strategy.matrix = {
        shard: `\${{ fromJSON(${shards}) }}`,
      };
      assert.throws(
        () => requireBrowserShardGate(wrongShards),
        new RegExp(`${id} ${message}`),
      );
    }

    const other =
      id === "browser-webkit" ? "browser-chromium" : "browser-webkit";
    for (const name of [
      jobs[other].name,
      jobs[id].name.replace(`{0}/${total}`, `{0}/${total - 1}`),
    ]) {
      const wrongName = structuredClone(jobs);
      wrongName[id].name = name;
      assert.throws(
        () => requireBrowserShardGate(wrongName),
        new RegExp(`${id} must name its shards out of ${total}`),
      );
    }

    const wrongTotal = structuredClone(jobs);
    wrongTotal[id].env.ADE_BROWSER_SHARD_TOTAL = String(total - 1);
    assert.throws(
      () => requireBrowserShardGate(wrongTotal),
      new RegExp(`${id} must split the tests into ${total} shards`),
    );
  }

  const missingDownload = structuredClone(jobs);
  missingDownload.gate.steps = missingDownload.gate.steps.filter(
    (step) => !step.uses?.startsWith("actions/download-artifact@"),
  );
  assert.throws(
    () => requireBrowserShardGate(missingDownload),
    /must download the browser test selections/,
  );
}

// `quick` and `gate` see the unit matrix as one result, and a row or a step that is gone leaves
// that result green. The merge guard finds the jobs by name, and takes a run with none of the names
// for an intended skip. So the rows, their names and the tests each of them runs are fixed here.
const unitSuites = {
  "core-library": ["bun run test:rust:library"],
  workspace: ["bun run test:ui", "bun run test:rust:rest"],
  "core-control-rest": ["node scripts/ci/rust-tests.mjs library-control-rest"],
  "core-control-open-wait": [
    "node scripts/ci/rust-tests.mjs library-control-open-wait",
  ],
  "core-control-account-plan": [
    "node scripts/ci/rust-tests.mjs library-control-account-plan",
  ],
  "core-standing": ["node scripts/ci/rust-tests.mjs library-standing"],
  "core-standing-stopped-work": [
    "node scripts/ci/rust-tests.mjs library-standing-stopped-work",
  ],
  "loopback-library": ["bun run test:rust:loopback:library"],
  "loopback-tasks": ["bun run test:rust:loopback:tasks"],
  "loopback-open-wait": ["node scripts/ci/rust-tests.mjs loopback-open-wait"],
  "loopback-account-plan": [
    "node scripts/ci/rust-tests.mjs loopback-account-plan",
  ],
  "loopback-standing": ["node scripts/ci/rust-tests.mjs loopback-standing"],
  features: ["bun run test:rust:loopback:rest\nbun run test:rust:desktop-e2e"],
};

function requireUnitSuites(jobs, aggregate) {
  const { unit } = jobs;
  const { include, ...axes } = unit?.strategy?.matrix ?? {};
  assert.deepEqual(
    [Object.keys(axes), include?.map(({ suite }) => suite)],
    [[], Object.keys(unitSuites)],
    `the unit matrix must have exactly the suites ${Object.keys(unitSuites).join(", ")}`,
  );
  assert.deepEqual(
    [unit.name, ...include.map(({ name }) => name)],
    ["${{ matrix.name }}", ...unitJobNames],
    `the unit jobs must be named ${unitJobNames.join("; ")}, as the merge guard knows them`,
  );
  assert.ok(
    !unit["continue-on-error"],
    "the unit job must not continue on error",
  );
  const tests = unit.steps.filter((step) =>
    /\btest:|\brust-tests\.mjs\b/.test(step.run ?? ""),
  );
  for (const [suite, expected] of Object.entries(unitSuites))
    assert.deepEqual(
      tests
        .filter(
          (step) =>
            step.if === `matrix.suite == '${suite}'` &&
            !step["continue-on-error"],
        )
        .map((step) => step.run.trim()),
      expected,
      `the unit suite ${suite} must run exactly its own tests`,
    );
  for (const [suite, limit] of Object.entries({
    "core-control-rest": 20,
    "core-control-open-wait": 20,
    "core-control-account-plan": 20,
    "core-standing": 20,
    "core-standing-stopped-work": 20,
    "loopback-tasks": 20,
    "loopback-open-wait": 20,
    "loopback-account-plan": 20,
    "loopback-standing": 20,
  }))
    assert.equal(
      tests.find((step) => step.if === `matrix.suite == '${suite}'`)?.[
        "timeout-minutes"
      ],
      limit,
      `the unit suite ${suite} must have a ${limit}-minute test limit`,
    );
  assert.equal(
    tests.length,
    Object.values(unitSuites).flat().length,
    "every test step of the unit job must belong to one suite",
  );
  assert.ok(
    jobs[aggregate]?.needs?.includes("unit"),
    `${aggregate} must need the unit jobs`,
  );
}

function checkUnitSuites(file, jobs, aggregate) {
  try {
    requireUnitSuites(jobs, aggregate);
  } catch (error) {
    fail(file, error.message);
    return;
  }
  const changes = [
    [
      (changed) => {
        changed[aggregate].needs = ["plan", "check"];
      },
      /must need the unit jobs/,
    ],
    [
      ({ unit }) => {
        for (const row of unit.strategy.matrix.include) row.name += " (Linux)";
      },
      /the unit jobs must be named/,
    ],
  ];
  for (const suite of [
    "core-library",
    "core-control-rest",
    "core-control-open-wait",
    "core-control-account-plan",
    "core-standing",
    "core-standing-stopped-work",
    "loopback-library",
    "loopback-tasks",
    "loopback-open-wait",
    "loopback-account-plan",
    "loopback-standing",
  ]) {
    const own = (step) => step.run === unitSuites[suite][0];
    const lost = new RegExp(`suite ${suite} must run exactly its own tests`);
    changes.push(
      [
        ({ unit }) => {
          const { matrix } = unit.strategy;
          matrix.include = matrix.include.filter((row) => row.suite !== suite);
        },
        /must have exactly the suites/,
      ],
      [
        ({ unit }) => {
          unit.steps = unit.steps.filter((step) => !own(step));
        },
        lost,
      ],
      [
        ({ unit }) => {
          unit.steps.find(own)["continue-on-error"] = true;
        },
        lost,
      ],
    );
  }
  for (const [change, message] of changes) {
    const changed = structuredClone(jobs);
    change(changed);
    assert.throws(() => requireUnitSuites(changed, aggregate), message);
  }
}

// `gate` sees each native job by its id and the merge guard by its name, but a test step that is
// gone or may fail leaves its job green. So the tests of each are fixed here.
const macOSTests = {
  "native-macos": [
    "env.MACOS_PART == 'workspace'",
    `time bun run test:ui
result=0
time node scripts/ci/rust-tests.mjs macos-workspace "$RUNNER_TEMP/macos-tests.json" || result=1
time bun run test:rust:desktop-e2e --no-fail-fast || result=1
exit "$result"`,
  ],
  "native-macos-control": [
    "env.MACOS_PART == 'control'",
    'time node scripts/ci/rust-tests.mjs macos-control "$RUNNER_TEMP/macos-tests.json"',
  ],
  "native-macos-loopback": [
    "env.MACOS_PART == 'loopback'",
    'time node scripts/ci/rust-tests.mjs macos-loopback "$RUNNER_TEMP/macos-tests.json"',
  ],
  "native-macos-loopback-rest": [
    "env.MACOS_PART == 'loopback-rest'",
    'time node scripts/ci/rust-tests.mjs macos-loopback-rest "$RUNNER_TEMP/macos-tests.json"',
  ],
};
const macOSLoopbackTargetsJob = "native-macos-loopback-targets";
const macOSLoopbackTargetsRun =
  "time node scripts/ci/rust-tests.mjs macos-loopback-targets";
const loopbackListCheck =
  "node scripts/ci/rust-tests.mjs verify-loopback-lists || exit 1";
const windowsTests = {
  native: {
    condition:
      "${{ !cancelled() && runner.os == 'Windows' && steps.windows-log-folder.outcome == 'success' }}",
    prepareWhen: "runner.os == 'Windows'",
    uploadWhen: "${{ always() && runner.os == 'Windows' }}",
    artifact: "ade-windows-unit-tests-workspace",
    suites: [
      [
        "test:ui",
        "1-ui",
        "--bail=0 --reporter=default --reporter=json --outputFile.json=../out/1-ui.json",
      ],
      ["windows-workspace-targets", "2-rust", ""],
      ["windows-workspace-libraries", "7-rust-libraries", ""],
      ["windows-workspace-docs", "8-rust-docs", ""],
    ],
  },
  "native-windows-core-library": {
    condition:
      "${{ !cancelled() && steps.windows-log-folder.outcome == 'success' }}",
    uploadWhen: "always()",
    artifact: "ade-windows-unit-tests-core-library",
    suites: [["windows-core-library", "6-core-library", ""]],
  },
  "native-windows-core-accounts": {
    condition:
      "${{ !cancelled() && steps.windows-log-folder.outcome == 'success' }}",
    uploadWhen: "always()",
    artifact: "ade-windows-unit-tests-core-accounts",
    suites: [["windows-core-accounts", "9-core-accounts", ""]],
  },
  "native-windows-loopback": {
    condition:
      "${{ !cancelled() && steps.windows-log-folder.outcome == 'success' }}",
    uploadWhen: "always()",
    artifact: "ade-windows-unit-tests-loopback",
    suites: [
      [
        "test:rust:loopback",
        "3-loopback",
        `--no-fail-fast --lib -- ${windowsLoopbackFilters.rest.join(" ")}`,
      ],
      ["test:rust:desktop-e2e", "4-desktop", "--no-fail-fast"],
    ],
  },
  "native-windows-loopback-standing": {
    condition:
      "${{ !cancelled() && steps.windows-log-folder.outcome == 'success' }}",
    uploadWhen: "always()",
    artifact: "ade-windows-unit-tests-loopback-standing",
    suites: [
      [
        "test:rust:loopback",
        "5-loopback-standing",
        `--no-fail-fast --lib -- ${windowsLoopbackFilters.standing.join(" ")}`,
      ],
    ],
  },
  "native-windows-loopback-other": {
    condition:
      "${{ !cancelled() && steps.windows-log-folder.outcome == 'success' }}",
    uploadWhen: "always()",
    artifact: "ade-windows-unit-tests-loopback-other",
    suites: [
      ["windows-loopback-other", "10-loopback-other", ""],
      ["windows-loopback-docs", "11-loopback-docs", ""],
    ],
  },
};
const windowsComparison = "windows-unit-tests";
const windowsComparisonCondition = `${"$"}{{ always() && github.repository == '${ownRepository}' && needs.plan.result == 'success' && (needs.plan.outputs.lane == 'full' || needs.plan.outputs.job == 'windows-unit-tests') }}`;
const windowsComparisonRun = `mkdir -p "$RUNNER_TEMP/windows-unit-tests"
result=0
node scripts/ci/windows-tests.mjs --split "$RUNNER_TEMP/windows-unit-tests" || result=$?
if ((result)); then
  echo "Windows unit test judgement is red." >> "$GITHUB_STEP_SUMMARY"
  node scripts/ci/windows-disk-clock.mjs report "$RUNNER_TEMP/windows-unit-tests/"{2-rust,3-loopback,4-desktop,5-loopback-standing,6-core-library,7-rust-libraries,8-rust-docs,9-core-accounts,10-loopback-other,11-loopback-docs} || true
else
  echo "Windows unit test judgement is green." >> "$GITHUB_STEP_SUMMARY"
fi
exit "$result"`;
// The suites of `bun run test` that rust-tests.mjs runs in the macOS jobs. They share the libraries'
// tests: `gate` compares all four lists.
const macOSSuites = {
  "macos-workspace": "test:rust",
  "macos-control": "test:rust",
  "macos-loopback": "test:rust:loopback",
  "macos-loopback-rest": "test:rust:loopback",
  "macos-loopback-targets": "test:rust:loopback",
};
const suitesIn = (command) =>
  [
    ...command.matchAll(
      /\bbun run (test[\w:-]*)|\brust-tests\.mjs ((?:macos|windows)-[\w-]+)/g,
    ),
  ].map(([, suite, part]) => suite ?? macOSSuites[part] ?? part);
const macOSList = {
  if: "runner.os == 'macOS'",
  name: "ade-macos-tests-${{ env.MACOS_PART }}",
  path: "${{ runner.temp }}/macos-tests.json",
};
const crossCheck = "scripts/check-targets.sh";

// Clippy for macOS runs in two places. The first command of `lint:rust`, the workspace, runs for the
// macOS target on Linux, in `check:targets`, and the second, the loopback build, on macOS itself.
function requireMacOSClippy(jobs, lint, targets) {
  const [workspace, loopback, ...others] = lint.split(" && ");
  assert.deepEqual(others, [], "lint:rust must have its two commands");
  assert.deepEqual(
    jobs.native.steps
      .filter(({ run }) => /lint:rust|cargo clippy/.test(run ?? ""))
      .map((step) => [step.if, step.run, step["continue-on-error"]]),
    [
      ["runner.os == 'Windows'", "bun run lint:rust", undefined],
      ["env.MACOS_PART == 'loopback'", loopback, undefined],
    ],
    "Clippy must run whole on Windows and on the loopback build in the macOS loopback job",
  );
  const [, apple] = targets.split("\n  else\n");
  assert.ok(
    /^for target in .*\baarch64-apple-darwin\b.*; do$/m.test(targets) &&
      apple?.includes(
        `\n    ${workspace.replace(" -- ", ' --target "$target" -- ')}\n`,
      ),
    `${crossCheck} must run the workspace's Clippy for macOS: no macOS job does`,
  );
}

function requireMacOSLists(jobs) {
  const { steps } = jobs.native;
  const upload = steps.findIndex(
    (step) =>
      step.if === macOSList.if &&
      !step["continue-on-error"] &&
      step.uses?.startsWith("actions/upload-artifact@") &&
      step.with?.name === macOSList.name &&
      step.with.path === macOSList.path &&
      step.with["if-no-files-found"] === "error",
  );
  assert.ok(
    upload > steps.findLastIndex(({ run }) => /macos-tests/.test(run ?? "")),
    "each macOS job must upload the list of its library tests after them",
  );
  const download = jobs.gate.steps.findIndex(
    (step) =>
      fullLaneStep(step) &&
      step.uses?.startsWith("actions/download-artifact@") &&
      step.with?.pattern === "ade-macos-tests-*" &&
      step.with.path === "${{ runner.temp }}/ade-macos-tests" &&
      !step.with["merge-multiple"],
  );
  const compare = jobs.gate.steps.findIndex(
    (step) =>
      fullLaneStep(step) &&
      step.run?.trim() ===
        'node scripts/ci/rust-tests.mjs macos-lists "$RUNNER_TEMP/ade-macos-tests"',
  );
  assert.ok(
    download >= 0 && compare > download,
    "gate must download the lists of all macOS library jobs and compare them",
  );
}

function requireWindowsUnitTests(jobs, wholeTest) {
  const macOSConditions = Object.values(macOSTests).map(([when]) => when);
  const suites = [];
  for (const [
    id,
    { condition, prepareWhen, uploadWhen, artifact, suites: own },
  ] of Object.entries(windowsTests)) {
    const job = jobs[id];
    const tests = job.steps.filter(
      ({ run, if: when }) =>
        suitesIn(run ?? "").length && !macOSConditions.includes(when),
    );
    assert.deepEqual(
      tests.map((step) => [
        step.if,
        step.run.trim(),
        step["continue-on-error"],
      ]),
      own.map(([suite, file, flags]) => [
        condition,
        suite === "test:ui"
          ? `set +e
bun run ${suite} ${flags} 2>&1 | tee -i out/${file}.log
echo "${"$"}{PIPESTATUS[0]}" > out/${file}.exit`
          : `node scripts/ci/windows-disk-clock.mjs run out/${file} bash -c '
  set +e
  ${suite === "test:rust:loopback" ? loopbackListCheck + "\n  " : ""}${flags ? `bun run ${suite} ${flags}` : `node scripts/ci/rust-tests.mjs ${suite}`} 2>&1 | tee -i out/${file}.log
  echo "${"$"}{PIPESTATUS[0]}" > out/${file}.exit
'`,
        true,
      ]),
      `${id} must run each of its Windows suites once and keep its log and exit code`,
    );
    const prepare = job.steps.find((step) => step.id === "windows-log-folder");
    assert.ok(
      prepare?.run === "mkdir -p out" &&
        prepare.if === prepareWhen &&
        job.steps.indexOf(prepare) < job.steps.indexOf(tests[0]),
      `${id} must prepare the Windows log folder before the tests`,
    );
    assert.deepEqual(
      job.steps.filter((step) => step["continue-on-error"] !== undefined),
      tests,
      `${id} must continue on error only while recording the unit tests`,
    );
    suites.push(...tests.flatMap(({ run }) => suitesIn(run)));
    const upload = job.steps.find((step) => step.id === "windows-logs");
    assert.ok(
      upload?.if === uploadWhen &&
        upload.uses?.startsWith("actions/upload-artifact@") &&
        upload.with?.name === artifact &&
        upload.with?.path === "out/" &&
        upload.with?.overwrite === true &&
        job.steps.indexOf(upload) > job.steps.indexOf(tests.at(-1)) &&
        job.outputs?.["windows-logs"] ===
          "${{ steps.windows-logs.outputs.artifact-id }}",
      `${id} must publish its Windows logs after the tests`,
    );
  }
  assert.deepEqual(
    suites.sort(),
    suitesIn(wholeTest)
      .flatMap((suite) =>
        suite === "test:rust"
          ? [
              "windows-workspace-targets",
              "windows-workspace-libraries",
              "windows-workspace-docs",
              "windows-core-library",
              "windows-core-accounts",
            ]
          : suite === "test:rust:loopback"
            ? [suite, suite, "windows-loopback-other", "windows-loopback-docs"]
            : [suite],
      )
      .sort(),
    "the Windows jobs must cover every suite of `bun run test` and split the workspace and loopback builds",
  );
  assert.ok(
    jobs.native.steps.some(
      (step) =>
        step.if === "runner.os == 'Windows'" &&
        step.run === "cargo test --locked -p ade-platform --no-fail-fast",
    ),
    "the Windows platform tests must remain blocking",
  );
}

function requireWindowsComparison(jobs) {
  const comparison = jobs[windowsComparison];
  const producers = Object.keys(windowsTests);
  assert.deepEqual(
    comparison?.needs,
    ["plan", ...producers],
    "the Windows comparison must need all Windows test jobs",
  );
  assert.ok(
    jobs.gate?.needs?.includes(windowsComparison),
    "the gate must need the Windows comparison",
  );
  assert.ok(
    comparison.if === windowsComparisonCondition &&
      comparison["runs-on"] === "ubuntu-24.04" &&
      !comparison.strategy,
    "the Windows comparison must run once on Ubuntu even after a lost job",
  );
  const downloads = comparison.steps.filter((step) =>
    step.uses?.startsWith("actions/download-artifact@"),
  );
  const [download] = downloads;
  const collectors = comparison.steps.filter(({ run }) =>
    run?.includes("scripts/ci/windows-tests.mjs"),
  );
  const [collector] = collectors;
  assert.ok(
    downloads.length === 1 &&
      download.if ===
        producers
          .map((id) => `needs.${id}.outputs.windows-logs`)
          .join(" || ") &&
      download.with?.["artifact-ids"] ===
        producers
          .map((id) => `${"$"}{{ needs.${id}.outputs.windows-logs }}`)
          .join(",") &&
      download.with?.path === "${{ runner.temp }}/windows-unit-tests" &&
      download.with?.["merge-multiple"] === true &&
      collectors.length === 1 &&
      collector.if === "always()" &&
      comparison.steps.indexOf(collector) >
        comparison.steps.indexOf(download) &&
      collector.run.trim() === windowsComparisonRun,
    "the Windows comparison must gather the logs and report the shared verdict once",
  );
  assert.deepEqual(
    comparison.steps.filter((step) => step["continue-on-error"] !== undefined),
    [download],
    "the Windows comparison job must continue only at download",
  );
  assert.ok(
    !comparison["continue-on-error"] && download["continue-on-error"] === true,
    "the Windows comparison must fail the job on a red verdict and tolerate log download errors",
  );
}

function requireNativeJobs(jobs, wholeTest) {
  for (const [id, { name, machine, part }] of Object.entries(nativeJobs)) {
    const job = jobs[id];
    assert.deepEqual(
      [job?.name, job?.["runs-on"], job?.env?.MACOS_PART, job?.strategy],
      [name, machine, part, undefined],
      `${id} must be one job named "${name}" on ${machine}`,
    );
    assert.ok(!job["continue-on-error"], `${id} must not continue on error`);
    assert.ok(jobs.gate?.needs?.includes(id), `gate must need ${id}`);
    if (part) {
      const tests = job.steps.filter(
        ({ run, if: when }) =>
          suitesIn(run ?? "").length && when !== windowsTests.native.condition,
      );
      assert.deepEqual(
        tests.map((step) => [
          step.if,
          step.run.trim(),
          step["continue-on-error"],
        ]),
        Object.values(macOSTests).map(([when, command]) => [
          when,
          command,
          undefined,
        ]),
        `${id} must run exactly its own tests`,
      );
    }
  }
  const targets = jobs[macOSLoopbackTargetsJob];
  assert.equal(
    Object.keys(jobs).at(-1),
    macOSLoopbackTargetsJob,
    "the macOS loopback targets job must be declared last",
  );
  assert.equal(targets["timeout-minutes"], 55);
  const targetTests = targets.steps.filter(
    ({ run }) => suitesIn(run ?? "").length,
  );
  assert.deepEqual(
    targetTests.map((step) => [
      step.if,
      step.run.trim(),
      step["continue-on-error"],
      step["timeout-minutes"],
    ]),
    [[undefined, macOSLoopbackTargetsRun, undefined, 45]],
    `${macOSLoopbackTargetsJob} must run exactly its own tests within 45 minutes`,
  );
  // The workspace suite has two parts and loopback has three. The UI and desktop suites run once.
  assert.deepEqual(
    [
      ...Object.values(macOSTests).flatMap(([, command]) => suitesIn(command)),
      ...suitesIn(targetTests[0].run),
    ].sort(),
    [
      ...suitesIn(wholeTest),
      "test:rust",
      "test:rust:loopback",
      "test:rust:loopback",
    ].sort(),
    "the macOS jobs must run every suite of `bun run test` once",
  );
  requireWindowsUnitTests(jobs, wholeTest);
  requireWindowsComparison(jobs);
}

function checkNativeJobs(file, jobs) {
  const { test: wholeTest, "lint:rust": lint } = JSON.parse(
    readFileSync("package.json", "utf8"),
  ).scripts;
  const targets = readFileSync(crossCheck, "utf8");
  try {
    requireNativeJobs(jobs, wholeTest);
    requireMacOSClippy(jobs, lint, targets);
    requireMacOSLists(jobs);
  } catch (error) {
    fail(file, error.message);
    return;
  }
  assert.throws(
    () => requireNativeJobs(jobs, `${wholeTest} && bun run test:new`),
    /must run every suite of `bun run test` once/,
  );
  assert.throws(
    () => requireWindowsUnitTests(jobs, `${wholeTest} && bun run test:new`),
    /the Windows jobs must cover every suite/,
  );
  const altered = (change) => {
    const changed = JSON.parse(JSON.stringify(jobs));
    change(changed);
    return changed;
  };
  const clippy = (step) => /cargo clippy/.test(step.run ?? "");
  for (const change of [
    ({ native }) => (native.steps = native.steps.filter((s) => !clippy(s))),
    ({ native }) => (native.steps.find(clippy)["continue-on-error"] = true),
    ({ native }) =>
      (native.steps.find(({ run }) => run === "bun run lint:rust").if =
        "env.MACOS_PART == 'loopback'"),
  ])
    assert.throws(
      () => requireMacOSClippy(altered(change), lint, targets),
      /Clippy must run whole on Windows and on the loopback build/,
    );
  for (const changed of [
    targets.replace(" aarch64-apple-darwin", ""),
    targets.replace(/^ {4}cargo clippy .*\n(?= {2}fi$)/m, ""),
  ]) {
    assert.notEqual(changed, targets);
    assert.throws(
      () => requireMacOSClippy(jobs, lint, changed),
      /must run the workspace's Clippy for macOS/,
    );
  }
  const ofLists = (kind) => (step) =>
    JSON.stringify(step).includes("macos-tests") &&
    (step.uses ?? "run").includes(kind);
  for (const [id, own, message] of [
    ["native", ofLists("upload-artifact"), /must upload the list/],
    ["gate", ofLists("download-artifact"), /must download the lists/],
    ["gate", ofLists("run"), /must download the lists/],
  ])
    for (const change of [
      (job) => (job.steps = job.steps.filter((step) => !own(step))),
      (job) => (job.steps.find(own)["continue-on-error"] = true),
    ])
      assert.throws(
        () => requireMacOSLists(altered((changed) => change(changed[id]))),
        message,
      );
  for (const id of Object.keys(nativeJobs)) {
    const targetJob = id === macOSLoopbackTargetsJob;
    const command = targetJob ? macOSLoopbackTargetsRun : macOSTests[id]?.[1];
    const own = (step) => command && step.run?.trim() === command;
    const lost = new RegExp(`${id} must run exactly its own tests`);
    const changes = [
      [(changed) => delete changed[id], new RegExp(`${id} must be one job`)],
      [
        (changed) => (changed[id].name += " 2"),
        new RegExp(`${id} must be one job`),
      ],
      [
        (changed) => (changed[id]["continue-on-error"] = true),
        new RegExp(`${id} must not continue on error`),
      ],
      [
        ({ gate }) => (gate.needs = gate.needs.filter((job) => job !== id)),
        new RegExp(`gate must need ${id}`),
      ],
    ];
    if (command)
      changes.push(
        [
          (changed) =>
            (changed[id].steps = changed[id].steps.filter((s) => !own(s))),
          lost,
        ],
        [
          (changed) =>
            (changed[id].steps.find(own)["continue-on-error"] = true),
          lost,
        ],
      );
    if (targetJob)
      for (const [key, value] of [
        ["if", "${{ false }}"],
        ["timeout-minutes", 46],
      ])
        changes.push([
          (changed) => (changed[id].steps.find(own)[key] = value),
          lost,
        ]);
    for (const [change, message] of changes) {
      // Not structuredClone alone: it keeps the steps that the three jobs share by an alias.
      const changed = JSON.parse(JSON.stringify(jobs));
      change(changed);
      assert.throws(() => requireNativeJobs(changed, wholeTest), message);
    }
  }
  for (const [id, { condition }] of Object.entries(windowsTests)) {
    for (const count of [0, 2]) {
      const changed = altered((copy) => {
        const { steps } = copy[id];
        const first = steps.findIndex(
          (step) => step.if === condition && suitesIn(step.run ?? "").length,
        );
        steps.splice(first, 1, ...Array(count).fill(steps[first]));
      });
      assert.throws(
        () => requireNativeJobs(changed, wholeTest),
        new RegExp(`${id} must run each of its Windows suites once`),
      );
    }
  }
  for (const [change, message] of [
    [
      ({ gate }) =>
        (gate.needs = gate.needs.filter((job) => job !== windowsComparison)),
      /the gate must need the Windows comparison/,
    ],
    [
      (changed) => (changed[windowsComparison].needs = ["plan", "native"]),
      /the Windows comparison must need all Windows test jobs/,
    ],
    [
      (changed) =>
        (changed[windowsComparison].if = changed[windowsComparison].if.replace(
          "always() && ",
          "",
        )),
      /even after a lost job/,
    ],
  ]) {
    assert.throws(() => requireWindowsComparison(altered(change)), message);
  }
  for (const edit of [
    (run) =>
      run.replace(
        "\nnode scripts/ci/windows-tests.mjs",
        "\n# node scripts/ci/windows-tests.mjs",
      ),
    (run) => run.replace('exit "$result"', 'result=0\nexit "$result"'),
  ]) {
    const changed = altered((copy) => {
      const step = copy[windowsComparison].steps.find(({ run }) =>
        run?.includes("scripts/ci/windows-tests.mjs"),
      );
      step.run = edit(step.run);
    });
    assert.throws(
      () => requireWindowsComparison(changed),
      /gather the logs and report the shared verdict once/,
    );
  }
}

// The store of GitHub's cache holds 10 GB, and an entry saved from another ref
// serves only that ref. So every entry is saved on main alone, by a job that
// passed. A changed fallback fails no run, it only makes the runs start empty,
// so the fallback is held here too.
const packageFolder = "${{ runner.temp }}/ade-packages";

function requireCacheRules(jobs) {
  for (const [id, job] of Object.entries(jobs))
    for (const step of Array.isArray(job?.steps) ? job.steps : []) {
      const action = /^actions\/cache(\/\w+)?@/.exec(step?.uses ?? "");
      if (!action) continue;
      assert.ok(
        action[1] === "/restore" || action[1] === "/save",
        `job ${id}: actions/cache saves from every ref; use its restore and save`,
      );
      if (action[1] === "/save") {
        const required = conjuncts(step.if);
        assert.ok(
          required.includes("github.ref=='refs/heads/main'") &&
            required.includes("github.event_name!='pull_request'"),
          `job ${id}: a cache entry is saved only on main`,
        );
        assert.ok(
          !/\b(?:always|failure|cancelled)\s*\(/.test(step.if),
          `job ${id}: a job that failed saves no cache entry`,
        );
        if (step.with?.path === packageFolder) {
          const restore = job.steps.find(
            (other) =>
              other.uses?.startsWith("actions/cache/restore@") &&
              other.with?.path === packageFolder,
          );
          assert.ok(
            restore?.id &&
              step.with.key ===
                `\${{ steps.${restore.id}.outputs.cache-primary-key }}`,
            `job ${id}: the packages are saved under the key of the restore step`,
          );
        }
        continue;
      }
      const { path, key } = step.with ?? {};
      const fallbacks = (step.with?.["restore-keys"] ?? "").trim().split("\n");
      if (path === packageFolder) {
        const list = "${{ steps.packages.outputs.list }}-";
        assert.equal(
          key,
          `${list}\${{ steps.packages.outputs.week }}`,
          `job ${id}: the package entry is named by its list and the week`,
        );
        assert.deepEqual(
          fallbacks,
          [list],
          `job ${id}: the packages fall back to an older entry of the same list only`,
        );
      }
    }
}

function checkCaches(file, jobs) {
  try {
    requireCacheRules(jobs);
  } catch (error) {
    fail(file, error.message);
    return;
  }
  if (file !== ".github/workflows/gate.yml") return;

  // Each rule must refuse the edit it is there for.
  const refuses = (action, folder, edit, message) => {
    const edited = structuredClone(jobs);
    const step = Object.values(edited)
      .flatMap((job) => job.steps)
      .find(
        (step) =>
          step.uses?.startsWith(`actions/cache/${action}@`) &&
          step.with.path === folder,
      );
    assert.ok(step, `${file} has no ${action} step for ${folder}`);
    edit(step);
    assert.throws(() => requireCacheRules(edited), message);
  };
  for (const edit of [
    (step) => delete step.if,
    (step) => (step.if = step.if.replace("refs/heads/main", "refs/heads/x")),
    (step) => (step.if += " || startsWith(github.ref, 'refs/heads/full/')"),
  ])
    refuses("save", packageFolder, edit, /saved only on main/);
  refuses(
    "save",
    packageFolder,
    (step) => (step.if = `always() && ${step.if}`),
    /a job that failed saves no cache entry/,
  );
  refuses(
    "restore",
    packageFolder,
    (step) => (step.uses = step.uses.replace("/restore@", "@")),
    /saves from every ref/,
  );
  refuses(
    "restore",
    packageFolder,
    (step) => delete step.with["restore-keys"],
    /fall back to/,
  );
  refuses(
    "save",
    packageFolder,
    (step) => (step.with.key = "${{ steps.packages.outputs.list }}-"),
    /saved under the key of the restore step/,
  );
  refuses(
    "restore",
    packageFolder,
    (step) => (step.with["restore-keys"] = "apt-"),
    /older entry of the same list only/,
  );
}

function requireDesktopCoreGate(jobs) {
  const job = jobs["desktop-core"];
  assert.ok(job, "gate must define desktop-core");
  assert.ok(
    jobs.gate?.needs?.includes("desktop-core"),
    "gate must need desktop-core",
  );
  assert.equal(
    job["timeout-minutes"],
    25,
    "desktop-core must keep its 25-minute job limit",
  );
  assert.deepEqual(
    job.strategy?.matrix,
    {
      include: [
        { suite: "scenarios", artifact: "ade-desktop-core" },
        { suite: "display", artifact: "ade-desktop-core-display" },
      ],
    },
    "desktop-core must run both scenarios and display",
  );
  const env = { DESKTOP_E2E_SUITE: "${{ matrix.suite }}" };
  const phases = [
    {
      name: "Check release build refuses desktop e2e",
      if: "matrix.suite == 'display'",
      "timeout-minutes": 3,
      run: "bun run e2e:core display release-guard",
    },
    {
      name: "Prepare desktop real-core e2e",
      "timeout-minutes": 8,
      env,
      run: 'bun run e2e:core "$DESKTOP_E2E_SUITE" prepare',
    },
    {
      name: "Run desktop real-core e2e",
      "timeout-minutes": 8,
      env,
      run: 'bun run e2e:core "$DESKTOP_E2E_SUITE" run-prepared',
    },
  ];
  const names = new Set(phases.map(({ name }) => name));
  assert.deepEqual(
    job.steps?.filter(({ name }) => names.has(name)),
    phases,
    "desktop-core must keep its display-only release guard and bounded build and run steps in order",
  );
}

function requireDesktopSmokeGate(jobs) {
  const job = jobs["desktop-smoke"];
  assert.equal(
    job?.["timeout-minutes"],
    24,
    "desktop-smoke must keep its job limit",
  );
  assert.deepEqual(
    job.steps.filter(({ run }) => run?.includes("bun run e2e:desktop")),
    [
      {
        name: "Prepare desktop smoke test",
        "timeout-minutes": 15,
        run: "bun run e2e:desktop prepare",
      },
      {
        name: "Run desktop smoke test",
        "timeout-minutes": 3,
        run: "bun run e2e:desktop run-prepared",
      },
    ],
    "desktop-smoke must build first and run the prepared binaries under the smoke limit",
  );
}

function checkDesktopCoreGate(file, jobs) {
  try {
    requireDesktopSmokeGate(jobs);
    requireDesktopCoreGate(jobs);
  } catch (error) {
    fail(file, error.message);
    return;
  }
  for (const { suite } of jobs["desktop-core"].strategy.matrix.include) {
    const edited = structuredClone(jobs);
    const matrix = edited["desktop-core"].strategy.matrix;
    matrix.include = matrix.include.filter((row) => row.suite !== suite);
    assert.throws(
      () => requireDesktopCoreGate(edited),
      /must run both scenarios and display/,
    );
  }
  const unguarded = structuredClone(jobs);
  unguarded["desktop-core"].steps = unguarded["desktop-core"].steps.filter(
    (step) => step.run !== "bun run e2e:core display release-guard",
  );
  assert.throws(
    () => requireDesktopCoreGate(unguarded),
    /display-only release guard/,
  );
}

// ADE-1161: `gate` sees the four phone jobs as one result, so a row, a part or a group that is
// gone or runs twice leaves it green. Both parts of each engine are fixed here, and so are the
// groups that scripts/phone-e2e.sh gives to each part.
const phoneRows = [
  ["chromium", "Chromium", 14, 16],
  ["webkit", "WebKit", 18, 20],
].flatMap(([engine, name, step, job]) =>
  [1, 2].map((part) => ({
    engine,
    name: `${name} ${part}/2`,
    part,
    "step-minutes": step,
    "job-minutes": job,
  })),
);
// The script from the part argument to its end, comments left out. The eleven groups stand in the
// order a whole run takes them; the first word after `phone_group` is the part.
const phoneScript = `part=all
if [[ $# -gt 1 ]]; then
if [[ $# -ne 2 || ($2 != 1 && $2 != 2) ]]; then
echo "Usage: bash scripts/phone-e2e.sh [chromium|webkit [1|2]]" >&2
exit 2
fi
part=$2
fi
projects=(chromium webkit)
if [[ $# -gt 0 ]]; then
projects=("$1")
fi
phone_group() {
if [[ $part == all || $part == "$1" ]]; then
node ui/e2e-phone/run.mjs "$fixture" "$project" "$build" "\${@:2}"
fi
}
for project in "\${projects[@]}"; do
phone_group 1
phone_group 2 "$core"
phone_group 1 "$core" accounts
phone_group 1 "$core" size-owner
phone_group 2 "$core" single-agent
phone_group 1 "$core" control
phone_group 2 "$core" owner-pages
phone_group 2 "$core" return
phone_group 2 "$core" windows
phone_group 1 "$core" attachments
phone_group 2 "$core" speech
done`;

function requirePhoneParts(jobs, script) {
  const { phone, gate } = jobs;
  assert.ok(gate?.needs?.includes("phone"), "gate must need the phone jobs");
  assert.deepEqual(
    gate.steps.find(({ run }) => run === "node scripts/ci/gate-results.mjs")
      ?.env?.GATE_JOB_RESULTS,
    "${{ toJSON(needs) }}",
    "gate must judge the result of the phone jobs",
  );
  assert.deepEqual(
    phone?.strategy,
    { "fail-fast": false, matrix: { include: phoneRows } },
    "the phone jobs must be exactly two parts of each engine, with their limits",
  );
  assert.equal(
    phone.name,
    "Build phone wasm and run phone e2e (${{ matrix.name }})",
    "the phone jobs must be named by their engine and part",
  );
  assert.equal(phone["timeout-minutes"], "${{ matrix.job-minutes }}");
  assert.ok(
    !phone["continue-on-error"] &&
      phone.steps.every((step) => !step["continue-on-error"]),
    "a failed phone part must fail its job",
  );
  assert.deepEqual(
    phone.steps.filter((step) =>
      /\be2e:phone\b|phone-e2e/.test(step.run ?? ""),
    ),
    [
      {
        name: "Build phone wasm and run phone e2e through a local relay",
        "timeout-minutes": "${{ matrix.step-minutes }}",
        shell: "bash",
        env: {
          PHONE_ENGINE: "${{ matrix.engine }}",
          PHONE_PART: "${{ matrix.part }}",
        },
        run: 'export CARGO_TARGET_DIR="$RUNNER_TEMP/ade-phone-target"\nbun run e2e:phone "$PHONE_ENGINE" "$PHONE_PART"\n',
      },
    ],
    "every phone job must run its own engine and part",
  );
  assert.deepEqual(
    phone.steps
      .filter((step) => step.uses?.startsWith("actions/upload-artifact@"))
      .map((step) => step.with.name),
    ["screenshots", "traces"].map(
      (kind) =>
        `ade-phone-\${{ matrix.engine }}-part-\${{ matrix.part }}-${kind}-attempt-\${{ github.run_attempt }}`,
    ),
    "phone artifacts must be distinct by engine, part and attempt",
  );
  const lines = script
    .split("\n")
    .map((line) => line.trim())
    .filter((line) => line && !line.startsWith("#"));
  const start = lines.indexOf("part=all");
  assert.equal(
    lines.slice(start).join("\n"),
    phoneScript,
    "scripts/phone-e2e.sh must run each phone group once, in its own part and in order",
  );
  const before = lines.slice(0, start);
  assert.ok(
    start > 0 &&
      before.includes("set -euo pipefail") &&
      !before.some((line) => /^(?:set \+|exit\b)|run\.mjs/.test(line)),
    "scripts/phone-e2e.sh must stop at a failed group and run none before its parts",
  );
}

function checkPhoneParts(file, jobs) {
  const script = read("scripts/phone-e2e.sh");
  try {
    assert.equal(
      JSON.parse(read("package.json")).scripts["e2e:phone"],
      "bash scripts/phone-e2e.sh",
      "e2e:phone must pass the engine and part to scripts/phone-e2e.sh",
    );
    requirePhoneParts(jobs, script);
  } catch (error) {
    fail(file, error.message);
    return;
  }
  const rows = ({ phone }) => phone.strategy.matrix.include;
  const exactRows = /exactly two parts of each engine/;
  for (const [change, message] of [
    [(changed) => rows(changed).pop(), exactRows],
    [(changed) => rows(changed).push(rows(changed)[0]), exactRows],
    [(changed) => (rows(changed)[1].part = 1), exactRows],
    [({ phone }) => (phone["continue-on-error"] = true), /must fail its job/],
    [
      ({ gate }) => (gate.needs = gate.needs.filter((id) => id !== "phone")),
      /gate must need the phone jobs/,
    ],
  ]) {
    const changed = structuredClone(jobs);
    change(changed);
    assert.throws(() => requirePhoneParts(changed, script), message);
  }
  const accounts = 'phone_group 1 "$core" accounts';
  for (const edited of [
    script.replace(accounts, ""),
    script.replace(accounts, `${accounts}\n  ${accounts}`),
    script.replace(accounts, 'phone_group 2 "$core" accounts'),
    script.replace(accounts, `${accounts} || true`),
  ])
    assert.throws(
      () => requirePhoneParts(jobs, edited),
      /must run each phone group once/,
    );
}

function checkLanePolicy(file, workflow, jobs) {
  const quick = file === ".github/workflows/quick.yml";
  checkUnitSuites(file, jobs, quick ? "quick" : "gate");
  if (quick) {
    checkChangedBrowserFiles(file, jobs);
    if (Object.keys(workflow.on ?? {}).join() !== "push")
      fail(file, "quick must only trigger on a work branch push");
  }
  if (!quick) {
    checkBrowserShardGate(file, jobs);
    checkDesktopCoreGate(file, jobs);
    checkPhoneParts(file, jobs);
    checkNativeJobs(file, jobs);
    const choices = workflow.on?.workflow_dispatch?.inputs?.job?.options;
    if (JSON.stringify(choices) !== JSON.stringify(diagnosticJobs))
      fail(file, "dispatch must offer exactly the diagnostic jobs");
    const shard = workflow.on?.workflow_dispatch?.inputs?.shard;
    const most = Math.max(...Object.values(browserShards));
    if (
      shard?.default !== "all" ||
      shard.options?.join() !==
        ["all", ...Array.from({ length: most }, (_, i) => i + 1)].join()
    )
      fail(
        file,
        `dispatch must offer all, the default, or a shard 1 to ${most}`,
      );

    const baseline = ["a", "b", "c"];
    const first = { baseline, selected: ["a", "c"] };
    const second = { baseline, selected: ["b"] };
    assert.equal(verifyBrowserShards(first, second), 3);
    assert.throws(
      () => verifyBrowserShards({ ...first, selected: ["a"] }, second),
      /Missing test IDs: c/,
    );
    assert.throws(
      () => verifyBrowserShards(first, { ...second, selected: ["b", "c"] }),
      /Duplicate test ID c/,
    );
  }

  const work = "refs/heads/DXVSI/task";
  const full = "refs/heads/full/DXVSI/task";
  const main = "refs/heads/main";
  const concept = `${full}-design-concept`;
  const docs = ["docs/research.md"];
  const spec = ["ui/e2e/concept-shot.spec.ts"];
  const product = ["ui/src/main.tsx", ...spec];
  const fullJobs = ["plan", ...diagnosticJobs, "gate"];
  const quickJobs = ["plan", "unit", "check", "quick"];
  function check(
    description,
    ref,
    paths,
    expected,
    { event = "push", labels = [], green = "", job, browser = "false" } = {},
  ) {
    const result = chooseLane(
      { event, ref, job },
      {
        greenRun: () => green,
        mainChanges: () => paths,
        workChanges: () => paths,
        labels: () => labels,
      },
    );
    const context = eventIn(ownRepository, event);
    context.github.ref = ref;
    context.needs.plan = {
      result: "success",
      outputs: { lane: result.lane, job: result.job ?? "", browser },
    };
    const selected = Object.keys(jobs).filter((id) =>
      runsFor(jobs[id].if, context),
    );
    if (selected.sort().join() !== expected.toSorted().join())
      fail(file, `${description} selects ${selected.join(", ")}`);
    if (quick) return;
    // GitHub may count a skipped job under its display name.
    const expression = jobs.gate.name.match(/^\$\{\{([\s\S]*)\}\}$/);
    const name = expression ? evaluate(expression[1], context) : jobs.gate.name;
    const counted = event === "push" && expected.includes("gate");
    if ((name === "gate") !== counted)
      fail(file, `${description} publishes the wrong gate check name`);
  }

  if (quick) {
    check("work push without prior gate", work, product, quickJobs);
    check(
      "work push with changed browser files",
      work,
      product,
      [...quickJobs, "browser"],
      { browser: "true" },
    );
    check("work push with exact green gate", work, product, ["plan"], {
      green: "123",
    });
    check("docs", work, docs, ["plan", "quick"]);
    check("concept waits for full ref", `${work}-research`, spec, ["plan"]);
    return;
  }
  check("full ref", full, product, fullJobs);
  check("nightly", main, [], fullJobs, { event: "schedule" });
  check("main without a prior gate", main, product, fullJobs);
  check("main with a prior gate", main, product, ["plan", "gate"], {
    green: "123",
  });
  check("main docs", main, docs, ["plan", "history-and-dependencies", "gate"]);
  check("PR with product changes", work, product, ["plan"], {
    event: "pull_request",
  });
  check("concept capture", concept, spec, ["plan", "browser-chromium"]);
  check("research capture with WebKit", `${full}-research-webkit`, docs, [
    "plan",
    "browser-chromium",
    "browser-webkit",
  ]);
  check("task concept label", full, spec, ["plan", "browser-chromium"], {
    labels: ["concept"],
  });
  check("concept changes product", concept, product, fullJobs);
  check("labeled task changes product", full, product, fullJobs, {
    labels: ["concept"],
  });
  check("concept changes workflows", concept, [file, ...docs], fullJobs);
  check("concept diff unavailable", concept, [], fullJobs);
  for (const job of diagnosticJobs) {
    // `native` stands for all the systems, the others for themselves.
    const chosen =
      job === "native"
        ? Object.keys(nativeJobs)
        : job === windowsComparison
          ? [...Object.keys(windowsTests), windowsComparison]
          : [job];
    check(`dispatch ${job}`, full, product, ["plan", ...chosen], {
      event: "workflow_dispatch",
      job,
    });
  }
}

// The quick run's browser job starts the changed spec files with the steps of
// gate.yml's browser jobs, within ten minutes, and its red makes `quick` red.
// What gate.yml does after the setup differs by its shards, so the test command
// is held here and the steps before it are compared.
const browserRun = "Run browser e2e";
const browserUpload = "Upload browser screenshots and timings";
const planProof = "Prove the gate path map and required job results";

function browserSetup(job) {
  const steps = job?.steps ?? [];
  return steps
    .slice(
      0,
      steps.findIndex(({ name }) => name === browserRun),
    )
    .map(({ uses, run, if: condition, with: inputs = {}, ...step }) => {
      const { ref: _, ...rest } = inputs;
      return [uses, run, condition, step["continue-on-error"], rest];
    });
}

function quickResult(job, env) {
  return (
    spawnSync(
      "bash",
      ["--noprofile", "--norc", "-eo", "pipefail", "-c", job.steps[0].run],
      { env: { PATH: process.env.PATH, ...env } },
    ).status === 0
  );
}

function requireChangedBrowserFiles(jobs, gateJobs) {
  const { plan, browser, quick } = jobs;
  assert.ok(browser, "quick.yml must have the job browser");
  assert.equal(
    browser["timeout-minutes"],
    10,
    "the browser job must stop after 10 minutes",
  );
  assert.ok(
    !browser["continue-on-error"] &&
      !browser.steps.some((step) => step["continue-on-error"]),
    "the browser job must not continue on error",
  );
  const choice = plan.steps.find(
    (step) =>
      /^node scripts\/ci\/quick-browser\.mjs$/m.test(step.run ?? "") &&
      step.if === "steps.lane.outputs.lane == 'quick'" &&
      !step["continue-on-error"],
  );
  assert.ok(
    choice?.id &&
      ["browser", "browser-jobs", "browser-omissions"].every(
        (output) =>
          plan.outputs[output] ===
          `\${{ steps.${choice.id}.outputs.${output} }}`,
      ),
    "the plan must choose the browser files with scripts/ci/quick-browser.mjs",
  );
  assert.deepEqual(
    browser.strategy?.matrix,
    { include: "${{ fromJSON(needs.plan.outputs.browser-jobs) }}" },
    "the browser job must take its rows from the plan",
  );

  const full = gateJobs["browser-webkit"];
  assert.deepEqual(
    browserSetup(browser),
    browserSetup(full),
    "the browser job must be set up as in gate.yml",
  );
  const { PLAYWRIGHT_PROJECT: engine, ...env } = browser.env ?? {};
  assert.ok(
    engine === "${{ matrix.engine }}" &&
      Object.entries(env).every(([name, value]) => full.env[name] === value) &&
      env.ADE_PLAYWRIGHT_CONTAINER === "1",
    "the browser job must use the environment of gate.yml",
  );
  const step = (job, name) => job.steps.find((step) => step.name === name);
  const run = step(browser, browserRun);
  assert.ok(
    run?.if === undefined &&
      run.env?.FILES === "${{ matrix.files }}" &&
      run.env?.BROWSER_SLICES === "${{ toJSON(matrix.slices) }}" &&
      run.run?.trim() ===
        [
          'read -ra files <<< "$FILES"',
          "selection=()",
          'if [[ -n "$BROWSER_SLICES" && "$BROWSER_SLICES" != null ]]; then',
          "  node scripts/ci/quick-browser.mjs selection artifacts/quick-browser-selection.txt",
          "  selection+=(--test-list=artifacts/quick-browser-selection.txt)",
          "fi",
          'bun run e2e:browser --project="$PLAYWRIGHT_PROJECT" --workers="$(nproc)" "${selection[@]}" "${files[@]}"',
        ].join("\n"),
    "the browser job must run its files through bun run e2e:browser",
  );
  const upload = step(browser, browserUpload);
  const fullUpload = step(full, browserUpload);
  assert.ok(
    upload?.if === "always()" &&
      upload.uses === fullUpload.uses &&
      upload.with.path === "artifacts/" &&
      upload.with["retention-days"] === fullUpload.with["retention-days"],
    "the browser job must keep its frames as gate.yml does",
  );

  assert.ok(quick?.needs?.includes("browser"), "quick must need browser");
  const passed = {
    LANE: "quick",
    PLAN: "success",
    CHECK: "success",
    UNIT: "success",
    BROWSER_FILES: "true",
    BROWSER: "success",
  };
  // The script below is run here by its text, so GitHub must run it too, and
  // take its exit code.
  const [result] = quick.steps;
  assert.ok(
    result.if === undefined &&
      !result["continue-on-error"] &&
      !quick["continue-on-error"],
    "quick must always run its result step and fail with it",
  );
  const { env: names } = result;
  assert.ok(
    names.BROWSER === "${{ needs.browser.result }}" &&
      names.BROWSER_FILES === "${{ needs.plan.outputs.browser }}" &&
      names.BROWSER_OMISSIONS ===
        "${{ needs.plan.outputs.browser-omissions }}" &&
      result.run.includes(
        'JSON.parse(process.env.BROWSER_OMISSIONS).join("\\n")',
      ) &&
      result.run.includes('>> "$GITHUB_STEP_SUMMARY"'),
    "quick must read the browser result",
  );
  for (const [change, green] of [
    [{}, true],
    [{ BROWSER: "failure" }, false],
    [{ BROWSER: "cancelled" }, false],
    [{ BROWSER: "skipped" }, false],
    [{ BROWSER_FILES: "false", BROWSER: "skipped" }, true],
    [{ BROWSER_FILES: "", BROWSER: "skipped" }, false],
    [{ UNIT: "failure" }, false],
    [{ CHECK: "failure" }, false],
  ])
    assert.equal(
      quickResult(quick, { ...passed, ...change }),
      green,
      `quick must be ${green ? "green" : "red"} after ${JSON.stringify(change)}`,
    );

  // A fixture that only the gate runs shows a mistake in quick.yml too late.
  const proof = step(plan, planProof);
  assert.ok(
    proof?.run &&
      proof.run === step(gateJobs.plan, planProof)?.run &&
      proof.if ===
        "steps.lane.outputs.lane == 'quick' || steps.lane.outputs.lane == 'docs'" &&
      !proof["continue-on-error"],
    "the plan must run the same fixtures as the plan of gate.yml",
  );
}

function checkChangedBrowserFiles(file, jobs) {
  const gateJobs = parse(read(".github/workflows/gate.yml")).jobs;
  try {
    requireChangedBrowserFiles(jobs, gateJobs);
  } catch (error) {
    fail(file, error.message);
    return;
  }
  // Each rule must refuse the edit it is there for.
  const own = (job, name) => job.steps.find((step) => step.name === name);
  for (const [change, message] of [
    [(changed) => delete changed.browser, /must have the job browser/],
    [
      ({ browser }) => delete browser["timeout-minutes"],
      /must stop after 10 minutes/,
    ],
    [
      ({ browser }) => (browser["timeout-minutes"] = 25),
      /must stop after 10 minutes/,
    ],
    [
      ({ browser }) => (own(browser, browserRun)["continue-on-error"] = true),
      /must not continue on error/,
    ],
    [
      ({ plan }) => delete plan.outputs.browser,
      /must choose the browser files/,
    ],
    [
      ({ browser }) =>
        (browser.strategy.matrix.include = [{ engine: "chromium" }]),
      /must take its rows from the plan/,
    ],
    [
      ({ browser }) =>
        (browser.steps = browser.steps.filter(
          ({ name }) => name !== "Pull pinned Playwright image",
        )),
      /must be set up as in gate\.yml/,
    ],
    [
      ({ browser }) => delete browser.env.ADE_PLAYWRIGHT_CONTAINER,
      /must use the environment of gate\.yml/,
    ],
    [
      ({ browser }) =>
        (own(browser, browserRun).run = "npx playwright test $FILES"),
      /through bun run e2e:browser/,
    ],
    [
      ({ browser }) => delete own(browser, browserRun).env.BROWSER_SLICES,
      /through bun run e2e:browser/,
    ],
    [
      ({ quick }) => delete quick.steps[0].env.BROWSER_OMISSIONS,
      /quick must read the browser result/,
    ],
    [
      ({ browser }) => (own(browser, browserUpload).with["retention-days"] = 1),
      /must keep its frames/,
    ],
    [
      ({ quick }) =>
        (quick.needs = quick.needs.filter((need) => need !== "browser")),
      /quick must need browser/,
    ],
    [
      ({ quick }) => (quick.steps[0].if = "${{ false }}"),
      /must always run its result step/,
    ],
    [
      ({ quick }) => (quick.steps[0]["continue-on-error"] = true),
      /must always run its result step/,
    ],
    [
      ({ quick }) => (quick["continue-on-error"] = true),
      /must always run its result step/,
    ],
    [
      ({ quick }) =>
        (quick.steps[0].run = quick.steps[0].run.replace(
          "[[ $BROWSER == success ]]",
          "true",
        )),
      /quick must be red after/,
    ],
    [
      ({ plan }) =>
        (plan.steps = plan.steps.filter(({ name }) => name !== planProof)),
      /must run the same fixtures/,
    ],
    [
      ({ plan }) =>
        (own(plan, planProof).run = own(plan, planProof).run.replace(
          ",quick-evidence",
          "",
        )),
      /must run the same fixtures/,
    ],
    [
      ({ plan }) =>
        (own(plan, planProof).if = "steps.lane.outputs.lane == 'docs'"),
      /must run the same fixtures/,
    ],
    [
      ({ plan }) => (own(plan, planProof)["continue-on-error"] = true),
      /must run the same fixtures/,
    ],
  ]) {
    const changed = structuredClone(jobs);
    change(changed);
    assert.throws(() => requireChangedBrowserFiles(changed, gateJobs), message);
  }
}

function checkFullReuseFixtures() {
  const self = "scripts/check-policy.mjs";
  const run = {
    id: 123,
    head_sha: "a".repeat(40),
    conclusion: "success",
    event: "push",
    head_branch: "full/DXVSI/task",
    head_repository: { full_name: ownRepository },
    path: ".github/workflows/gate.yml",
  };
  const eligible = (candidate) =>
    isFullPush(candidate, ownRepository, run.head_sha, "456");
  if (!eligible(run) || !passedGate([{ name: "gate", conclusion: "success" }]))
    fail(self, "quick must reuse a green full push on the exact head");
  for (const variant of [
    { head_sha: "b".repeat(40) },
    { conclusion: "failure" },
    { event: "workflow_dispatch" },
    { event: "pull_request" },
    { head_branch: "DXVSI/task" },
    { head_repository: { full_name: "someone/ade" } },
    { path: ".github/workflows/quick.yml" },
  ])
    if (eligible({ ...run, ...variant }))
      fail(
        self,
        `quick accepts an ineligible run: ${Object.keys(variant).join()}`,
      );
  if (
    passedGate([{ name: "gate", conclusion: "skipped" }]) ||
    passedGate([{ name: "Browser e2e (Chromium)", conclusion: "success" }])
  )
    fail(self, "quick accepts a skipped gate or a successful capture");
}

function checkWorkflows() {
  const claude = parse(read(".github/workflows/claude-real.yml"));
  assert.deepEqual(claude.on.push, { branches: ["real/**", "full/**"] });
  const { plan, "real-claude": builds } = claude.jobs;
  assert.equal(plan.name, "Claude Code paths");
  assert.equal(plan.steps[0].with["fetch-depth"], 0);
  assert.equal(plan.outputs.needed, "${{ steps.paths.outputs.needed }}");
  assert.equal(
    plan.steps.find((step) => step.name === "Claude Code not needed")?.if,
    "steps.paths.outputs.needed == 'false'",
  );
  assert.equal(builds.needs, "plan");
  assert.equal(
    builds.if,
    "github.repository == 'ade-hq/ade' && needs.plan.outputs.needed == 'true'",
  );
  assert.deepEqual(
    builds.strategy.matrix.include.map((entry) => entry.version).sort(),
    ["2.1.345", "2.1.357", "2.1.358"],
  );
  checkGuardFixtures();
  checkOwnedPageFixtures();
  checkPrivateCheckFixtures();
  checkFullReuseFixtures();
  const pageWorkflows = new Map();
  for (const file of files.filter((path) =>
    /^\.github\/workflows\/[^/]+\.ya?ml$/.test(path),
  )) {
    const contents = read(file);
    if (!contents.trim()) continue;
    if (/self-hosted/i.test(contents))
      fail(file, "a workflow here never names a self-hosted runner");
    if (/\bsecrets[ \t]*[.:[]/.test(contents))
      fail(file, "a workflow here reads no secrets");
    const workflow = parse(contents);
    if (file === pageCompanionWorkflow || file === pageControllerWorkflow)
      pageWorkflows.set(file, workflow);
    checkTriggers(file, workflow?.on);
    checkPermissions(file, "workflow", workflow?.permissions, true);
    const jobs = workflow?.jobs;
    if (!jobs || typeof jobs !== "object" || Array.isArray(jobs)) {
      fail(file, "workflow must declare its jobs");
      continue;
    }
    for (const [name, job] of Object.entries(jobs))
      checkJob(file, name, job, workflow.on);
    checkGateName(file, workflow, jobs);
    checkCaches(file, jobs);
    if (
      file === ".github/workflows/gate.yml" ||
      file === ".github/workflows/quick.yml"
    )
      checkLanePolicy(file, workflow, jobs);
    for (const name of privateCheckLate(jobs))
      fail(
        file,
        `job ${name} runs a check that quotes source before node scripts/check-public.mjs has passed`,
      );
  }
  const pageIssue = pageWorkflowPairIssue(
    pageWorkflows.get(pageCompanionWorkflow),
    pageWorkflows.get(pageControllerWorkflow),
  );
  if (pageIssue) fail(pageCompanionWorkflow, pageIssue);
}

if (!policy || policy === "product") {
  checkProduct();
  checkMacosBundle();
  checkE2e();
  checkColours();
}
if (!policy || policy === "workflows") checkWorkflows();
