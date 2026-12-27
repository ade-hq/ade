import { readFileSync, readdirSync } from "node:fs";
import { join } from "node:path";
import { fileURLToPath } from "node:url";
import { parseAst } from "vite";
import { expect, it } from "vitest";

type Node = { type: string; [field: string]: unknown };

function node(value: unknown): Node | undefined {
  return value &&
    typeof value === "object" &&
    "type" in value &&
    typeof value.type === "string"
    ? (value as Node)
    : undefined;
}

function walk(value: unknown, visit: (item: Node) => void) {
  if (Array.isArray(value)) {
    for (const entry of value) walk(entry, visit);
    return;
  }
  const ast = node(value);
  if (!ast) return;
  visit(ast);
  for (const child of Object.values(ast)) walk(child, visit);
}

function name(value: unknown) {
  const ast = node(value);
  return ast?.type === "Identifier" && typeof ast.name === "string"
    ? ast.name
    : undefined;
}

function member(value: unknown) {
  const callee = node(value);
  return callee?.type === "MemberExpression"
    ? name(callee.property)
    : undefined;
}

function args(call: Node): readonly unknown[] {
  return Array.isArray(call.arguments) ? call.arguments : [];
}

function operation(call: Node) {
  const opcode = node(args(call)[0]);
  return typeof opcode?.value === "string"
    ? opcode.value
    : "(computed operation)";
}

function background(call: Node, source: string) {
  const options = node(args(call)[3]);
  if (!options) return false;
  // Task Changes passes the same options into each of its staged reads.
  if (name(options) === "reading")
    return source.includes(
      "const reading = { background, read: true, signal }",
    );
  if (!Array.isArray(options.properties)) return false;
  return options.properties.some((value: unknown) => {
    const property = node(value);
    if (name(property?.key) !== "background") return false;
    const flag = node(property?.value);
    return (
      flag?.value === true ||
      name(flag) === "background" ||
      (flag?.type === "BinaryExpression" &&
        member(flag.left) === "kind" &&
        node(flag.right)?.value === "status")
    );
  });
}

const subscriptions = new Set(["events.subscribe", "events.unsubscribe"]);

function unmarked(
  source: string,
  path: string,
  stagedReaders: ReadonlySet<string>,
  foregroundReader?: string,
) {
  const tree = parseAst(
    source,
    { lang: path.endsWith(".tsx") ? "tsx" : "ts" },
    path,
  );
  const bindings = new Map<string, unknown>();
  const methods = new Map<string, unknown>();
  const handlers: unknown[] = [];
  const requests = new Set<Node>();
  walk(tree, (item) => {
    if (
      item.type === "FunctionDeclaration" ||
      item.type === "VariableDeclarator"
    ) {
      const id = name(item.id);
      if (id)
        bindings.set(
          id,
          item.type === "FunctionDeclaration" ? item.body : item.init,
        );
    } else if (item.type === "Property" && item.method) {
      const id = name(item.key);
      if (id) methods.set(id, item.value);
    }
    if (item.type !== "CallExpression") return;
    if (member(item.callee) === "onEvent") handlers.push(args(item)[0]);
    if (member(item.callee) === "request" && stagedReaders.has(operation(item)))
      requests.add(item);
  });
  // These calls are made by a person's paging or save action.
  // A call reachable from onEvent is still checked by the walk below.
  if (foregroundReader)
    walk(
      bindings.get(foregroundReader) ?? methods.get(foregroundReader),
      (item) => requests.delete(item),
    );
  const followed = new Set<unknown>();
  const follow = (value: unknown) => {
    const id = name(value);
    const root = id ? bindings.get(id) : value;
    if (followed.has(root)) return;
    followed.add(root);
    walk(root, (item) => {
      if (item.type !== "CallExpression") return;
      if (member(item.callee) === "request") requests.add(item);
      else if (name(item.callee)) follow(item.callee);
    });
  };
  for (const handler of handlers) follow(handler);
  return [...requests]
    .filter(
      (call) =>
        !subscriptions.has(operation(call)) && !background(call, source),
    )
    .map(
      (call) =>
        `${path}:${source.slice(0, Number(call.start)).split("\n").length} ${operation(call)}`,
    );
}

// These readers receive events through a version signal, a pacer callback or
// an interface method, so the call is outside the lexical event handler.
const staged: Record<string, readonly string[]> = {
  "core/BranchPicker.tsx": ["project.branches"],
  "core/ProjectRun.tsx": ["project.run.show"],
  "core/settings-preferences.ts": ["settings.get"],
  "data/core-usage.ts": [
    "usage.limits",
    "usage.spend",
    "usage.models",
    "account.read_limits",
  ],
  "dialogue/ManagedComposer.tsx": ["dialogue.turn"],
  "dialogue/reader.ts": ["dialogue.read"],
  "terminal/AnswerStrip.tsx": ["agent.question"],
  "overview/task-changes-client.ts": [
    "task.list",
    "task.get",
    "merge.check",
    "task.diff",
  ],
  "team/OwnerPages.tsx": [
    "proposal.list",
    "decision.list",
    "project.run.show",
    "project.ci",
    "role.list",
    "terminal.list",
  ],
  "team/core-team-source.ts": [
    "sprint.list",
    "strictness.get",
    "task.policy.get",
  ],
  "team/task-actions-core.ts": ["task.get", "merge.check"],
  "waiting/project-reads.ts": [
    "proposal.list",
    "mail.list",
    "task.list",
    "strictness.get",
  ],
};

it("treats an unmarked request as foreground and rejects one added to an event handler", () => {
  const newReader = `const refresh = () => client.request("terminal.list", {});
    client.onEvent(() => { if (visible()) void refresh(); });`;
  expect(unmarked(newReader, "new-reader.ts", new Set())).toEqual([
    "new-reader.ts:1 terminal.list",
  ]);
  expect(
    unmarked(
      newReader.replace("{}", "{}, undefined, { background: true }"),
      "new-reader.ts",
      new Set(),
    ),
  ).toEqual([]);
});

it("marks reads reached from subscriptions and staged event callbacks as background", () => {
  const src = fileURLToPath(new URL("../", import.meta.url));
  const failures: string[] = [];
  const unseen = new Set(Object.keys(staged));
  const foreground: Record<string, string> = {
    "dialogue/reader.ts": "loadOlder",
    "team/core-team-source.ts": "setPolicy",
  };
  for (const entry of readdirSync(src, { recursive: true, encoding: "utf8" })) {
    if (typeof entry !== "string") continue;
    const path = entry.replaceAll("\\", "/");
    if (
      !/\.tsx?$/.test(path) ||
      /(?:\.test\.|\.generated\.|\.d\.ts$)/.test(path)
    )
      continue;
    const source = readFileSync(join(src, path), "utf8");
    unseen.delete(path);
    if (staged[path] || /\.onEvent\s*\(/.test(source))
      failures.push(
        ...unmarked(source, path, new Set(staged[path]), foreground[path]),
      );
  }
  expect([...unseen]).toEqual([]);
  expect(failures).toEqual([]);
});
