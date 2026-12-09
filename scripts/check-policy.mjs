import { execFileSync } from "node:child_process";
import { readFileSync } from "node:fs";
import { parse } from "yaml";
import { parseSync } from "vite";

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

function checkProduct() {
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
    if (file.startsWith("crates/ade-platform/")) continue;

    const platformSpecific = file.endsWith(".rs")
      ? selectsPlatform(contents)
      : /(^|\/)Cargo\.toml$/.test(file) && cargoTargetSelectsPlatform(contents);
    if (platformSpecific) {
      fail(file, "OS-specific cfg belongs in crates/ade-platform");
    }
  }
}

// Every job runs on our own machines, so a pull request from a fork must run
// nothing. The other triggers that can run a fork's code with this
// repository's rights (pull_request_target, workflow_run, comments) are
// refused, and each job's `if` is evaluated against fork pull requests: it
// must come out false. A runner-side hook (scripts/ci-vm/runner.sh) refuses
// the same events, since a fork's pull request can edit this file.
// Workflows run for pushes to branches and for pull requests, nothing else:
// no tag pushes, manual runs, schedules or fork-facing events.
const allowedTriggers = new Set(["push", "pull_request"]);

function forkPullRequest(headRepo) {
  return {
    github: {
      event_name: "pull_request",
      repository: "owner/ade",
      ref: "refs/pull/7/merge",
      event: {
        pull_request: {
          head: { repo: headRepo },
          base: { repo: { full_name: "owner/ade" } },
        },
      },
    },
  };
}
const forkEvents = [
  ["a fork's pull request", forkPullRequest({ full_name: "someone/ade" })],
  ["a pull request from a deleted fork", forkPullRequest(null)],
];
const ownEvents = [
  [
    "a pull request from this repository",
    forkPullRequest({ full_name: "Owner/ADE" }),
  ],
  [
    "a push",
    {
      github: {
        event_name: "push",
        repository: "owner/ade",
        ref: "refs/heads/main",
        event: {},
      },
    },
  ],
];

// The subset of the GitHub Actions expression language a job guard needs:
// literals, context paths, ==, !=, !, &&, || and parentheses, with GitHub's
// case-insensitive string comparison and number coercion. Anything else
// throws, so a guard the policy cannot read fails the check.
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
  const truthy = (value) =>
    !(
      value === false ||
      value === null ||
      value === "" ||
      value === 0 ||
      Number.isNaN(value)
    );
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
  return truthy(value);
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
  return evaluate(source, context);
}

// The guard's own fixtures: if the evaluator stops telling a fork from this
// repository, the policy fails before it judges any workflow.
function checkGuardFixtures() {
  const guard =
    "github.event_name != 'pull_request' || github.event.pull_request.head.repo.full_name == github.repository";
  const self = "scripts/check-policy.mjs";
  for (const [event, context] of forkEvents) {
    if (runsFor(guard, context)) fail(self, `the fork guard runs on ${event}`);
    if (!runsFor(undefined, context))
      fail(self, `a job without if skips ${event}`);
  }
  for (const [event, context] of ownEvents)
    if (!runsFor(guard, context)) fail(self, `the fork guard skips ${event}`);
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
    if (!allowedTriggers.has(trigger))
      fail(
        file,
        `trigger ${trigger} is not a push to a branch or a pull request`,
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

function checkForkGuard(file, name, condition) {
  for (const [event, context] of forkEvents) {
    let runs;
    try {
      runs = runsFor(condition, context);
    } catch (error) {
      fail(file, `job ${name}: if cannot be evaluated: ${error.message}`);
      return;
    }
    if (runs) fail(file, `job ${name} runs on our machines for ${event}`);
  }
}

function checkWorkflows() {
  checkGuardFixtures();
  for (const file of files.filter((path) =>
    /^\.github\/workflows\/[^/]+\.ya?ml$/.test(path),
  )) {
    const contents = read(file);
    if (!contents.trim()) continue;
    const workflow = parse(contents);
    checkTriggers(file, workflow?.on);
    const jobs = workflow?.jobs;
    if (!jobs || typeof jobs !== "object" || Array.isArray(jobs)) {
      fail(
        file,
        "workflow must declare jobs with literal self-hosted runner labels",
      );
      continue;
    }
    for (const [name, job] of Object.entries(jobs)) {
      checkForkGuard(file, name, job?.if);
      const runsOn = job?.["runs-on"];
      const value = runsOn?.labels ?? runsOn;
      const labels = Array.isArray(value) ? value : [value];
      if (
        !labels.every(
          (label) => typeof label === "string" && /^[\w.-]+$/.test(label),
        )
      ) {
        fail(file, `job ${name} must use literal runner labels`);
        continue;
      }
      const normalized = labels.map((label) => label.toLowerCase());
      if (
        normalized.some((label) =>
          /^(ubuntu-|windows-|macos-)|-latest$/.test(label),
        )
      ) {
        fail(file, `job ${name} names a GitHub-hosted runner label`);
      }
      if (!normalized.includes("self-hosted")) {
        fail(file, `job ${name} is missing the self-hosted runner label`);
      }
    }
  }
}

if (!policy || policy === "product") {
  checkProduct();
  checkColours();
}
if (!policy || policy === "workflows") checkWorkflows();
