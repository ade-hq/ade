// Lists the cases of ui/e2e as Playwright would, without Playwright and without
// a browser: the spec files are loaded with a stand-in for "@playwright/test"
// that writes titles down and runs no test. `node scripts/browser-case-list.mjs
// <root>` prints the list of the tree in <root> as JSON.
import { existsSync, readFileSync, readdirSync, statSync } from "node:fs";
import { registerHooks, stripTypeScriptTypes } from "node:module";
import { dirname, resolve } from "node:path";
import { fileURLToPath, pathToFileURL } from "node:url";

let file = "";
let groups = [];
let cases = [];

const list = (value) => (value === undefined ? [] : [value].flat());

/** The line of the spec file that a call came from. */
function callLine() {
  const [, line] = new Error().stack.match(/\.spec\.ts:(\d+)/) ?? [];
  return Number(line ?? 0);
}

function declare(title, details, body) {
  // test.skip(condition, reason) declares no case.
  if (typeof title !== "string") return;
  const own = typeof details === "object" ? details : {};
  cases.push({
    file,
    line: callLine(),
    titles: [...groups.map((group) => group.title), title].filter(Boolean),
    tags: [...groups.flatMap((group) => group.tags), ...list(own.tag)],
    annotations: list(own.annotation),
    groupAnnotations: groups.flatMap((group) => group.annotations),
    body: String(body ?? details),
  });
}

function describe(...args) {
  const run = args.pop();
  const [title, details = {}] = args;
  groups.push({
    title,
    tags: list(details.tag),
    annotations: list(details.annotation),
  });
  try {
    run();
  } finally {
    groups.pop();
  }
}

/** Stands for whatever else a spec calls or reads while it loads. */
const anything = new Proxy(function anything() {}, {
  get: (_, name) => (name === Symbol.toPrimitive ? () => "" : anything),
  apply: () => anything,
});
const known = (target, members) =>
  new Proxy(target, { get: (_, name) => members[name] ?? anything });

const groupKinds = { configure: anything };
const group = known(describe, groupKinds);
for (const kind of ["only", "skip", "fixme", "serial", "parallel"])
  groupKinds[kind] = group;
const testKinds = { describe: group, extend: () => test };
for (const kind of ["only", "skip", "fixme", "fail"]) testKinds[kind] = declare;

export const test = known(declare, testKinds);
export const devices = new Proxy({}, { get: () => ({}) });
export {
  anything as chromium,
  anything as expect,
  anything as firefox,
  anything as request,
  anything as selectors,
  anything as webkit,
};
export default test;

function readable(path) {
  return existsSync(path) && statSync(path).isFile();
}

/** Resolves and loads the modules of the tree in `root` as Vite would. */
function hook(root) {
  const tree = pathToFileURL(`${root}/`).href;
  return registerHooks({
    resolve(specifier, context, next) {
      if (specifier === "@playwright/test")
        return { url: import.meta.url, shortCircuit: true };
      if (!context.parentURL?.startsWith(tree)) return next(specifier, context);
      // A tree that was unpacked from a commit has no packages of its own.
      if (!specifier.startsWith("."))
        return next(specifier, { ...context, parentURL: import.meta.url });
      const path = resolve(
        dirname(fileURLToPath(context.parentURL)),
        specifier,
      );
      const found = ["", ".ts", ".tsx", ".mjs", ".js", "/index.ts"]
        .map((end) => path + end)
        .find(readable);
      return found
        ? { url: pathToFileURL(found).href, shortCircuit: true }
        : next(specifier, context);
    },
    load(url, context, next) {
      if (!url.startsWith(tree) || /\.m?js$/.test(url))
        return next(url, context);
      const module = (source) => ({
        format: "module",
        source,
        shortCircuit: true,
      });
      const path = fileURLToPath(url);
      if (path.endsWith(".ts"))
        return module(stripTypeScriptTypes(readFileSync(path, "utf8")));
      if (path.endsWith(".json"))
        return module(`export default ${readFileSync(path, "utf8")}`);
      return module('export default "";');
    },
  });
}

/** The cases of the tree in `root`, and the spec files that did not load. */
export async function listCases(root) {
  const folder = resolve(root, "ui/e2e");
  const hooks = hook(resolve(root));
  const failed = [];
  cases = [];
  // The deepest frame of a case with nested loops is far from its own call.
  Error.stackTraceLimit = 50;
  for (const name of readdirSync(folder, { recursive: true }).sort()) {
    if (!name.endsWith(".spec.ts")) continue;
    file = name.replaceAll("\\", "/");
    groups = [];
    const before = cases.length;
    try {
      await import(pathToFileURL(resolve(folder, name)).href);
    } catch (error) {
      cases.length = before;
      failed.push({ file, reason: String(error).split("\n")[0] });
    }
  }
  hooks.deregister();
  return { cases, failed };
}

// Without `await`: the spec files import this module, so it has to end first.
if (process.argv[1] && import.meta.url === pathToFileURL(process.argv[1]).href)
  void listCases(process.argv[2] ?? ".").then((result) =>
    process.stdout.write(`\n${JSON.stringify(result)}\n`),
  );
