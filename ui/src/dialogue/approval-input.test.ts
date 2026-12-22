// ADE-453: a permission request names what it will do, whatever the main field
// leaves out is shown beside it, and a request that cannot be allowed says why.
import { expect, test } from "vitest";
import { approvalInput, approvalRefusal } from "./approval-input";

test("a shell tool shows its command whole", () => {
  const command = `printf '%s\\n' "${"long ".repeat(400)}" && echo "done"`;
  expect(approvalInput("Bash", JSON.stringify({ command }))).toEqual({
    main: command,
    others: [],
  });
});

test("an edit reads as what is replaced, then what replaces it", () => {
  expect(
    approvalInput(
      "Edit",
      JSON.stringify({
        file_path: "a.md",
        new_string: "",
        old_string: "one\ntwo",
        replace_all: false,
      }),
    ),
  ).toEqual({
    main: "a.md",
    others: [
      { name: "old_string", value: "one\ntwo" },
      { name: "new_string", value: '""' },
      { name: "replace_all", value: "false" },
    ],
  });
});

test("an object without a main text shows all its fields", () => {
  expect(
    approvalInput("mcp__shop__order", '{"items":[1],"note":"Soon"}'),
  ).toEqual({
    main: null,
    others: [
      { name: "items", value: "[\n  1\n]" },
      { name: "note", value: "Soon" },
    ],
  });
  expect(approvalInput("Bash", '{"command":["npm"]}')).toEqual({
    main: null,
    others: [{ name: "command", value: '[\n  "npm"\n]' }],
  });
});

test("an input that is no object or was cut stays as it came", () => {
  for (const input of [
    JSON.stringify({ command: "npm run build" }).slice(0, -4),
    "npm run build",
    '"npm run build"',
    "null",
    '["npm"]',
    "{}",
  ])
    expect(approvalInput("Bash", input), input).toBeNull();
});

test("a request that cannot be allowed has one of three reasons", () => {
  const whole = JSON.stringify({ content: "Заметка. ".repeat(1_500) });
  expect(approvalRefusal("Write", whole)).toBe("large");
  expect(approvalRefusal("Write", whole.slice(0, -2))).toBe("cut");
  expect(approvalRefusal("AskUserQuestion", whole)).toBe("question");
});
