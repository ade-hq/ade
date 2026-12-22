// ADE-453: a permission request names what it will do, and whatever the main
// field leaves out is named beside it.
import { expect, test } from "vitest";
import { approvalInput } from "./approval-input";

test("a shell tool shows its command whole", () => {
  const command = `printf '%s\\n' "${"long ".repeat(400)}" && echo "done"`;
  expect(approvalInput("Bash", JSON.stringify({ command }))).toEqual({
    main: command,
    others: [],
  });
});

test("the fields beside the main one are named", () => {
  expect(
    approvalInput(
      "Edit",
      JSON.stringify({ file_path: "a.md", old_string: "", new_string: "b" }),
    ),
  ).toEqual({ main: "a.md", others: ["old_string", "new_string"] });
});

test("an input that cannot be read whole stays as it came", () => {
  const whole = JSON.stringify({ command: "npm run build" });
  for (const input of [
    whole.slice(0, -4),
    "npm run build",
    '"npm run build"',
    "null",
    '["npm"]',
    '{"command":""}',
    '{"command":["npm","run"]}',
    '{"description":"Builds"}',
  ])
    expect(approvalInput("Bash", input), input).toBeNull();
  expect(approvalInput("mcp__shop__order", whole)).toBeNull();
});
