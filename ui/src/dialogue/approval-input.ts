// What a permission request asks to do, in the words of its own input
// (adapters.md 13.6). The core sends the tool's input as JSON text with its
// names in alphabetical order. A text over 16 384 bytes comes cut, with the
// start of every field beside it.
import type { Result } from "../ipc/wire";

export type Approval = NonNullable<Result<"dialogue.turn">["approval"]>;

/** The field that says what each tool of Claude Code will do. */
const mainFields: ReadonlyMap<string, string> = new Map([
  ["Bash", "command"],
  ["PowerShell", "command"],
  ["Monitor", "command"],
  ["Read", "file_path"],
  ["Write", "file_path"],
  ["Edit", "file_path"],
  ["MultiEdit", "file_path"],
  ["NotebookEdit", "notebook_path"],
  ["Glob", "pattern"],
  ["Grep", "pattern"],
  ["WebFetch", "url"],
  ["WebSearch", "query"],
  ["Agent", "prompt"],
  ["Task", "prompt"],
  ["Skill", "skill"],
]);

export type ApprovalField = {
  name: string;
  value: string;
  /** The whole text's size, where `value` is only its start. */
  bytes?: number;
};

export type ApprovalInput = {
  /** The main field's text; null where the tool has none. */
  main: string | null;
  /** The main field's whole size, where `main` is only its start. */
  mainBytes?: number;
  /** The fields that `main` leaves out. */
  others: readonly ApprovalField[];
};

/** The input's fields, or null where it is no JSON object or was cut. */
function fieldsOf(input: string): [string, unknown][] | null {
  let parsed: unknown;
  try {
    parsed = JSON.parse(input);
  } catch {
    return null;
  }
  if (typeof parsed !== "object" || parsed === null || Array.isArray(parsed))
    return null;
  return Object.entries(parsed);
}

/** A text as it is, an empty one too; anything else as readable JSON. */
const readable = (value: unknown) =>
  typeof value === "string" ? value : JSON.stringify(value, null, 2);

/** The request by its fields, or null where it is to be shown as it came. */
export function approvalInput(
  tool: string,
  input: string,
): ApprovalInput | null {
  const fields = fieldsOf(input);
  if (!fields?.length) return null;
  const main = fields.find(([name]) => name === mainFields.get(tool))?.[1];
  return arranged(
    typeof main === "string" ? mainFields.get(tool) : undefined,
    fields.map(([name, value]) => ({ name, value: readable(value) })),
  );
}

export const byteLength = (text: string) =>
  new TextEncoder().encode(text).length;

const MEBIBYTE = 1024 ** 2;

/**
 * The size to show: over the 1 MiB a request may have, it is rounded up to a
 * tenth, so it never reads as the limit itself.
 */
export const sizeShown = (bytes: number) =>
  bytes > MEBIBYTE
    ? (Math.ceil((bytes / MEBIBYTE) * 10) / 10) * MEBIBYTE
    : bytes;

/** A cut request by the starts of its fields, before its whole text is here. */
export function outlinedInput(
  tool: string,
  fields: NonNullable<Approval["fields"]>,
): ApprovalInput {
  return arranged(
    mainFields.get(tool),
    fields.map(({ name, text, bytes }) => ({
      name,
      value: text,
      ...(bytes > byteLength(text) ? { bytes } : {}),
    })),
  );
}

function arranged(
  field: string | undefined,
  fields: readonly ApprovalField[],
): ApprovalInput {
  const main = fields.find(({ name, value }) => name === field && value.trim());
  const others = fields.filter((item) => item !== main);
  // An edit reads as what is replaced, then what replaces it.
  const old = others.findIndex(({ name }) => name === "old_string");
  const next = others.findIndex(({ name }) => name === "new_string");
  if (next !== -1 && old > next)
    others.splice(next, 0, ...others.splice(old, 1));
  return {
    main: main?.value ?? null,
    ...(main?.bytes === undefined ? {} : { mainBytes: main.bytes }),
    others,
  };
}

/** The text "true" counts too: a warning too many costs less than a missed one. */
export const leavesSandbox = (input: ApprovalInput) =>
  input.others.some(
    ({ name, value }) =>
      name === "dangerouslyDisableSandbox" && value === "true",
  );

const signs = [
  ["space", " ", "·"],
  ["tab", "\t", "→"],
  ["line", "\n", "↵"],
  ["return", "\r", "␍"],
] as const;
export type BlankKind = (typeof signs)[number][0] | "other";
export type BlankCount = { kind: BlankKind; sign: string; count: number };

/** A text of blanks by signs that can be seen, and how many there are of each. */
export function blankSigns(value: string): {
  signs: string;
  counts: readonly BlankCount[];
} {
  const counts = new Map<BlankKind, BlankCount>();
  let shown = "";
  for (const blank of value) {
    const [kind, , sign] = signs.find(([, text]) => text === blank) ?? [
      "other" as const,
      blank,
      "▯",
    ];
    shown += sign;
    counts.set(kind, {
      kind,
      sign,
      count: (counts.get(kind)?.count ?? 0) + 1,
    });
  }
  return { signs: shown, counts: [...counts.values()] };
}

/** Claude Code's own question to the person, which is no permission. */
export const asksQuestion = (tool: string) => tool === "AskUserQuestion";

/**
 * Why a request that can only be denied cannot be allowed. `question`, `large`
 * and `cut` speak for a core that gives a request no other way, by an older
 * version of it or by a question it cannot read; `limit` for a request over
 * the size the core keeps.
 */
export function approvalRefusal(
  tool: string,
  input: string,
  outlined = false,
): "question" | "large" | "cut" | "limit" {
  if (asksQuestion(tool)) return "question";
  if (outlined) return "limit";
  return fieldsOf(input) ? "large" : "cut";
}
