// What a permission request asks to do, in the words of its own input
// (adapters.md 13.6). The core sends the tool's input as JSON text, cut at
// 16 384 characters.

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

export type ApprovalInput = {
  /** The main field's text, whole. */
  main: string;
  /** The names of the fields that `main` leaves out. */
  others: readonly string[];
};

/**
 * The main field of a request, or null where the input is to be shown as it
 * came: not a JSON object, cut before its end, or of a tool with no main field.
 */
export function approvalInput(
  tool: string,
  input: string,
): ApprovalInput | null {
  const field = mainFields.get(tool);
  if (!field) return null;
  let parsed: unknown;
  try {
    parsed = JSON.parse(input);
  } catch {
    return null;
  }
  if (typeof parsed !== "object" || parsed === null) return null;
  const entries: [string, unknown][] = Object.entries(parsed);
  const main = entries.find(([name]) => name === field)?.[1];
  if (typeof main !== "string" || !main.trim()) return null;
  return {
    main,
    others: entries.map(([name]) => name).filter((name) => name !== field),
  };
}
