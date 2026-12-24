// Finds the place that the core's diagnostic means in the text of a damaged file.
import { parseTree, type Node, type ParseError } from "jsonc-parser";

export type DocumentPlace = {
  /** The marked part of the text. */
  offset: number;
  length: number;
  /** Both from 1. */
  line: number;
  column: number;
  /** The same place inside its line, which is cut to a short quote. */
  before: string;
  marked: string;
  after: string;
};

type Span = { offset: number; length: number };

/** Files of earlier versions are one long line. */
const QUOTE = 24;

/** No place is better than a wrong one: the text may not have the field, or hold no error here. */
export function documentPlace(
  text: string,
  reason: string,
  pointer: string,
): DocumentPlace | undefined {
  const errors: ParseError[] = [];
  // As strict as the core, which takes no comments and no trailing commas.
  const root = parseTree(text, errors, {
    disallowComments: true,
    allowTrailingComma: false,
  });
  const span =
    reason === "malformed_json"
      ? syntaxError(text, errors[0])
      : fieldAt(root, pointer, reason);
  return quoted(text, { offset: 0, length: span ? 1 : 2 });
}

function syntaxError(text: string, error?: ParseError): Span | undefined {
  const end = text.trimEnd().length;
  if (!error || !end) return;
  // Something is missing at the end of the file.
  if (error.offset >= end) return { offset: end - 1, length: 1 };
  // The parser reports a comma too many at the bracket that follows it.
  const before = text.slice(0, error.offset).trimEnd();
  if (/[}\]]/.test(text.charAt(error.offset)) && before.endsWith(","))
    return { offset: before.length - 1, length: 1 };
  return error;
}

function fieldAt(
  root: Node | undefined,
  pointer: string,
  reason: string,
): Span | undefined {
  if (!root || !pointer.startsWith("/")) return;
  const keys = pointer
    .slice(1)
    .split("/")
    .map((key) => key.replaceAll("~1", "/").replaceAll("~0", "~"));
  let value: Node | undefined = root;
  let name: Node | undefined;
  for (const [index, key] of keys.entries()) {
    const children: Node[] = value?.children ?? [];
    if (value?.type === "array") {
      name = undefined;
      value = /^\d+$/.test(key) ? children[Number(key)] : undefined;
    } else if (value?.type === "object") {
      const same = children.filter(
        (field) => field.children?.[0]?.value === key,
      );
      // The core stops at the second of two equal names.
      const second = reason === "duplicate_key" && index === keys.length - 1;
      const field = same[second ? 1 : 0];
      name = field?.children?.[0];
      value = field?.children?.[1];
    } else return;
  }
  return reason === "duplicate_key" || reason === "unknown_field"
    ? name
    : value;
}

function quoted(text: string, span: Span): DocumentPlace {
  const start = text.lastIndexOf("\n", span.offset - 1) + 1;
  const newline = text.indexOf("\n", span.offset);
  const end = newline === -1 ? text.length : newline;
  const length = Math.min(span.length, end - span.offset, QUOTE);
  const from = Math.max(start, span.offset - QUOTE);
  const to = Math.min(end, span.offset + length + QUOTE);
  return {
    offset: span.offset,
    length,
    line: text.slice(0, start).split("\n").length,
    column: Array.from(text.slice(start, span.offset)).length + 1,
    before:
      (from > start ? "…" : "") + text.slice(from, span.offset).trimStart(),
    marked: text.slice(span.offset, span.offset + length),
    after: text.slice(span.offset + length, to) + (to < end ? "…" : ""),
  };
}
