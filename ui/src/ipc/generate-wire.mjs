// node ui/src/ipc/generate-wire.mjs [--check]
import { readFile, writeFile } from "node:fs/promises";
import { fileURLToPath } from "node:url";
import { format, resolveConfig } from "prettier";
import { SyntaxKind, TokenFlags } from "typescript/unstable/ast";
import * as ts from "typescript/unstable/ast/factory";
import { API } from "typescript/unstable/sync";

const families = [
  "common",
  "envelope",
  "events",
  "session",
  "projects",
  "worktrees",
  "terminals",
  "lan",
  "remote",
  "agents",
  "accounts",
  "usage",
  "local_models",
  "search",
  "control",
  "tasks",
  "meetings",
  "pick",
  "pick-policy",
  "owner-pages",
  "speech",
];
const directory = new URL("../../../contracts/core-ipc/", import.meta.url);
const schemas = Object.fromEntries(
  await Promise.all(
    families.map(async (family) => [
      family,
      JSON.parse(
        await readFile(
          new URL(
            family === "owner-pages"
              ? "planned/owner-pages.schema.json"
              : `${family}.schema.json`,
            directory,
          ),
          "utf8",
        ),
      ).$defs,
    ]),
  ),
);

// The page handles refusal waits through refused_starts. The frame decoder removes
// their duplicate waits entry before legacy terminal wait consumers receive it.
schemas.common.Terminal.properties.waits = { $ref: "#/$defs/Waits" };

const definitions = new Map();
const pending = new Set();
const keyword = ts.createKeywordTypeNode;
const identifier = ts.createIdentifier;
const token = ts.createToken;
const reference = (name, args) =>
  ts.createTypeReferenceNode(identifier(name), args);
const string = (value) => ts.createStringLiteral(value, TokenFlags.None);
const kinds = {
  string: SyntaxKind.StringKeyword,
  number: SyntaxKind.NumberKeyword,
  integer: SyntaxKind.NumberKeyword,
  boolean: SyntaxKind.BooleanKeyword,
};
const unknown = () => keyword(SyntaxKind.UnknownKeyword);

function literal(value) {
  if (value === null)
    return ts.createLiteralTypeNode(token(SyntaxKind.NullKeyword));
  if (typeof value === "boolean")
    return ts.createLiteralTypeNode(
      token(value ? SyntaxKind.TrueKeyword : SyntaxKind.FalseKeyword),
    );
  if (typeof value === "number")
    return ts.createLiteralTypeNode(
      ts.createNumericLiteral(String(value), TokenFlags.None),
    );
  if (typeof value === "string") return ts.createLiteralTypeNode(string(value));
  throw new Error(`Unsupported schema literal ${JSON.stringify(value)}`);
}

function named(family, name) {
  const alias = `${family[0].toUpperCase()}${family.slice(1).replaceAll("-", "_")}_${name}`;
  if (!definitions.has(alias)) {
    const schema = schemas[family]?.[name];
    if (schema === undefined)
      throw new Error(`Missing schema ${family}#${name}`);
    definitions.set(alias, { family, schema });
    pending.add(alias);
  }
  return reference(alias);
}

function typeObject(entries, required = Object.keys(entries)) {
  return ts.createTypeLiteralNode(
    Object.entries(entries).map(([name, type]) =>
      ts.createPropertySignatureDeclaration(
        undefined,
        /^[A-Za-z_]\w*$/.test(name) ? identifier(name) : string(name),
        required.includes(name) ? undefined : token(SyntaxKind.QuestionToken),
        type,
        undefined,
      ),
    ),
  );
}

function byType(type, schema, family) {
  if (type in kinds) return keyword(kinds[type]);
  if (type === "null") return literal(null);
  if (type === "array") {
    if (Array.isArray(schema.items))
      throw new Error("Tuple schemas need an explicit generator mapping");
    return ts.createArrayTypeNode(
      schema.items ? toType(schema.items, family) : unknown(),
    );
  }
  if (type === "object") {
    if (schema.properties && Object.keys(schema.properties).length)
      return typeObject(
        Object.fromEntries(
          Object.entries(schema.properties).map(([key, property]) => [
            key,
            toType(property, family),
          ]),
        ),
        schema.required ?? [],
      );
    const item =
      schema.additionalProperties === false || schema.maxProperties === 0
        ? keyword(SyntaxKind.NeverKeyword)
        : schema.additionalProperties
          ? toType(schema.additionalProperties, family)
          : unknown();
    return reference("Record", [keyword(SyntaxKind.StringKeyword), item]);
  }
  throw new Error(`Unsupported schema type ${type}`);
}

// Structural types describe wire values. Lengths, patterns, dependent fields
// and other value constraints remain the core validator's responsibility.
function toType(schema, family) {
  if (schema === false) return keyword(SyntaxKind.NeverKeyword);
  if (schema === true) return unknown();
  const parts = [];
  if (schema.$ref) {
    const match = /^(?:([\w-]+)\.schema\.json)?#\/\$defs\/(\w+)$/.exec(
      schema.$ref,
    );
    if (!match) throw new Error(`Unsupported schema reference ${schema.$ref}`);
    parts.push(named(match[1] || family, match[2]));
  }
  if ("const" in schema) parts.push(literal(schema.const));
  if (schema.enum) parts.push(ts.createUnionTypeNode(schema.enum.map(literal)));
  if (schema.properties) parts.push(byType("object", schema, family));
  else if (Array.isArray(schema.type))
    parts.push(
      ts.createUnionTypeNode(
        schema.type.map((type) => byType(type, schema, family)),
      ),
    );
  else if (schema.type) parts.push(byType(schema.type, schema, family));

  if (schema.allOf)
    parts.push(...schema.allOf.map((part) => toType(part, family)));
  for (const alternatives of [schema.oneOf, schema.anyOf]) {
    if (alternatives)
      parts.push(
        ts.createUnionTypeNode(
          alternatives.map((part) => toType(part, family)),
        ),
      );
  }
  if (parts.length === 0) return unknown();
  return parts.length === 1 ? parts[0] : ts.createIntersectionTypeNode(parts);
}

function declaration(name, type) {
  return ts.createTypeAliasDeclaration(
    [token(SyntaxKind.ExportKeyword)],
    identifier(name),
    undefined,
    type,
  );
}

const operations = {};
for (const family of [
  "session",
  "projects",
  "worktrees",
  "terminals",
  "lan",
  "remote",
  "agents",
  "accounts",
  "usage",
  "local_models",
  "search",
  "control",
  "tasks",
  "meetings",
  "pick",
  "owner-pages",
  "speech",
]) {
  for (const [name, request] of Object.entries(schemas[family])) {
    if (
      !name.endsWith("_request") ||
      (family === "owner-pages" && name === "subscribe_request")
    )
      continue;
    const response = schemas[family][name.replace(/_request$/, "_response")];
    const resultName = /^hold_(set|lift)_request$/.test(name)
      ? "hold_write_result"
      : name.replace(/_request$/, "_result");
    operations[request.properties.op.const] = typeObject({
      args: toType(request.properties.args, family),
      result:
        response?.$ref === "envelope.schema.json#/$defs/error_response_v1"
          ? keyword(SyntaxKind.NeverKeyword)
          : response
            ? toType(response.properties.result, family)
            : named(family, resultName),
      idempotent: literal(request.required?.includes("op_id") ?? false),
    });
  }
}

const wire = declaration(
  "Wire",
  typeObject({
    operations: typeObject(operations),
    hello: named("session", "hello"),
    welcome: named("session", "welcome"),
    bye: named("session", "bye"),
    ack: toType(schemas.terminals.ack_ntf.properties.args, "terminals"),
    adapterReport: toType(schemas.agents.report_ntf.properties.args, "agents"),
    error: named("common", "Error"),
    errorCode: named("common", "ErrorCode"),
    cursor: named("common", "Cursor"),
    topic: named("common", "Topic"),
    size: named("common", "Size"),
    streamEvent: named("events", "stream_event"),
    subscriptionEvent: ts.createUnionTypeNode([
      named("events", "subscription_event"),
      named("owner-pages", "changed_event"),
    ]),
    lagged: named("events", "events_lagged"),
  }),
);
const nodes = [wire];
const emitted = new Set();
function emitPending() {
  // The set's iterator also visits any refs discovered in this definition.
  for (const alias of pending) {
    if (emitted.has(alias)) continue;
    emitted.add(alias);
    const { schema, family } = definitions.get(alias);
    nodes.push(declaration(alias, toType(schema, family)));
  }
}
emitPending();
// Every common definition becomes a type, also one no message refers to yet,
// such as the value types and the *_args and *_result definitions of a contract
// whose request schemas come with a later core card. They follow the referenced
// definitions, so the declarations above keep their order.
for (const name of Object.keys(schemas.common)) named("common", name);
emitPending();

const api = new API();
try {
  const config = fileURLToPath(new URL("../../tsconfig.json", import.meta.url));
  const snapshot = api.updateSnapshot({ openProjects: [config] });
  try {
    const project = snapshot.getProject(config);
    if (!project)
      throw new Error("Could not open the UI TypeScript configuration");
    const destination = new URL("./wire.generated.ts", import.meta.url);
    const source = [
      "// Generated by generate-wire.mjs from contracts/core-ipc/*.schema.json.",
      ...nodes.map((node) => project.emitter.printNode(node)),
    ].join("\n\n");
    const generated = await format(source, {
      ...(await resolveConfig(destination.pathname)),
      parser: "typescript",
    });
    if (process.argv.includes("--check")) {
      if ((await readFile(destination, "utf8")) !== generated)
        throw new Error("Regenerate ui/src/ipc/wire.generated.ts");
    } else {
      await writeFile(destination, generated);
    }
  } finally {
    snapshot.dispose();
  }
} finally {
  api.close();
}
