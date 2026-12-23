// ADE-453: a permission request names what it will do, whatever the main field
// leaves out is shown beside it, and a request that cannot be allowed says why.
import { expect, test } from "vitest";
import { catalogs } from "../strings";
import {
  approvalInput,
  approvalRefusal,
  blankSigns,
  leavesSandbox,
  outlinedInput,
  sizeShown,
} from "./approval-input";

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
      { name: "new_string", value: "" },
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

// ADE-467
test("a cut request reads by the starts of its fields", () => {
  expect(
    outlinedInput("Write", [
      { name: "content", text: "Заметка", bytes: 40_000 },
      { name: "file_path", text: "notes.md", bytes: 8 },
    ]),
  ).toEqual({
    main: "notes.md",
    others: [{ name: "content", value: "Заметка", bytes: 40_000 }],
  });
  // Fourteen bytes in seven letters: the size counts bytes, so this is whole.
  expect(
    outlinedInput("Bash", [{ name: "command", text: "Заметка", bytes: 14 }]),
  ).toEqual({ main: "Заметка", others: [] });
  expect(
    outlinedInput("Bash", [{ name: "command", text: "Заметка", bytes: 15 }]),
  ).toEqual({ main: "Заметка", mainBytes: 15, others: [] });
  expect(approvalRefusal("Write", '{"content":"', true)).toBe("limit");
  expect(approvalRefusal("AskUserQuestion", '{"questions":', true)).toBe(
    "question",
  );
});

test("a command leaves the sandbox only where its flag is on", () => {
  const says = (flags: object) => {
    const input = approvalInput(
      "Bash",
      JSON.stringify({ command: "npm ci", ...flags }),
    );
    return input !== null && leavesSandbox(input);
  };
  expect(says({ dangerouslyDisableSandbox: true })).toBe(true);
  expect(says({ dangerouslyDisableSandbox: "true" })).toBe(true);
  expect(says({ dangerouslyDisableSandbox: false })).toBe(false);
  expect(says({})).toBe(false);
  expect(says({ description: "dangerouslyDisableSandbox" })).toBe(false);
  expect(
    leavesSandbox(
      outlinedInput("Bash", [
        { name: "command", text: "npm ci", bytes: 40_000 },
        { name: "dangerouslyDisableSandbox", text: "true", bytes: 4 },
      ]),
    ),
  ).toBe(true);
});

test("blanks of different kinds have different signs", () => {
  expect(blankSigns(" \t\n").signs).toBe("·→↵");
  expect(blankSigns("\r\n").signs).toBe("␍↵");
  expect(blankSigns("\u00a0\u2003")).toEqual({
    signs: "▯▯",
    counts: [{ kind: "other", sign: "▯", count: 2 }],
  });
  expect(blankSigns("  \n ").counts).toEqual([
    { kind: "space", sign: "·", count: 3 },
    { kind: "line", sign: "↵", count: 1 },
  ]);
});

test("a size over the limit never reads as the limit", () => {
  for (const { size } of [catalogs.ru.handover, catalogs.en.handover]) {
    const limit = size(1024 ** 2);
    expect(size(sizeShown(1024 ** 2))).toBe(limit);
    expect(size(sizeShown(1024 ** 2 + 1))).not.toBe(limit);
  }
  expect(catalogs.ru.handover.size(sizeShown(1024 ** 2 + 1))).toBe("1,1 МБ");
  expect(catalogs.ru.handover.size(sizeShown(2 * 1024 ** 2))).toBe("2 МБ");
  expect(sizeShown(20_480)).toBe(20_480);
});
