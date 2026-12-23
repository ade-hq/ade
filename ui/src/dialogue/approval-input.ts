// What a permission request asks to do, in the words of its own input
// (adapters.md 13.6). The core sends the tool's input as JSON text with its
// names in alphabetical order, cut at 16 384 characters.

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

export type ApprovalField = { name: string; value: string };

export type ApprovalInput = {
  /** The main field's text, whole; null where the tool has none. */
  main: string | null;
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
  const field = mainFields.get(tool);
  const value = fields.find(([name]) => name === field)?.[1];
  const main = typeof value === "string" && value.trim() ? value : null;
  const others = fields
    .filter(([name]) => main === null || name !== field)
    .map(([name, value]) => ({ name, value: readable(value) }));
  // An edit reads as what is replaced, then what replaces it.
  const old = others.findIndex(({ name }) => name === "old_string");
  const next = others.findIndex(({ name }) => name === "new_string");
  if (next !== -1 && old > next)
    others.splice(next, 0, ...others.splice(old, 1));
  return { main, others };
}

/** Claude Code's own question to the person, which is no permission. */
export const asksQuestion = (tool: string) => tool === "AskUserQuestion";

/**
 * Why a request with `can_allow` false cannot be allowed: it asks a question,
 * or it is too large. The core limits its bytes and cuts it by characters, so
 * a large one may still have arrived whole.
 */
export function approvalRefusal(
  tool: string,
  input: string,
): "question" | "large" | "cut" {
  if (asksQuestion(tool)) return "question";
  return fieldsOf(input) ? "large" : "cut";
}
