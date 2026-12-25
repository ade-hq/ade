import { flush } from "solid-js";
import { expect, test } from "vitest";
import { createFeed, noticeRows, pasteParts, type Item } from "./feed";

const message = (offset: number, text: string, n = 0): Item => ({
  kind: "message",
  offset,
  n,
  role: "user",
  text,
  truncated: false,
});
const call = (offset: number, id: string): Item => ({
  kind: "tool_call",
  offset,
  n: 0,
  call_id: id,
  name: "Bash",
  summary: "npm test",
});
const result = (offset: number, id: string, failed = false): Item => ({
  kind: "tool_result",
  offset,
  n: 0,
  call_id: id,
  text: failed ? "1 failed" : "ok",
  truncated: false,
  is_error: failed,
});

test("a result settles its call in place and adds no block", () => {
  const feed = createFeed();
  feed.reset([message(0, "run it"), call(10, "a")]);
  flush();
  const before = feed.blocks();
  const tool = before[1];
  expect(tool?.kind).toBe("tool");
  if (tool?.kind !== "tool") return;
  expect(tool.result()).toBeUndefined();
  feed.append([result(20, "a", true)]);
  flush();
  expect(feed.blocks()).toHaveLength(2);
  expect(tool.result()).toEqual({
    text: "1 failed",
    truncated: false,
    isError: true,
  });
});

test("the person's /compact stands above what it did and stays with it", () => {
  const compaction = (offset: number): Item => ({
    kind: "compaction",
    offset,
    n: 0,
    text: "What was said so far",
    truncated: false,
  });
  const feed = createFeed();
  feed.reset([
    message(0, "one"),
    compaction(10),
    message(20, "/compact keep the plan"),
    message(30, "two"),
    compaction(40),
    message(50, "/compaction is what?"),
  ]);
  flush();
  const shown = feed
    .blocks()
    .map((block) => ("text" in block ? block.text : block.kind));
  expect(shown).toEqual([
    "one",
    "/compact keep the plan",
    "What was said so far",
    "two",
    "What was said so far",
    "/compaction is what?",
  ]);
  // A trim that meets the pair drops both and reads on from the first.
  expect(feed.trimOldest(4)).toBe(30);
});

test("an append keeps every block it already had", () => {
  const feed = createFeed();
  feed.reset([message(0, "one"), message(10, "two")]);
  flush();
  const before = feed.blocks();
  feed.append([message(20, "three")]);
  flush();
  const after = feed.blocks();
  expect(after).toHaveLength(3);
  expect(after[0]).toBe(before[0]);
  expect(after[1]).toBe(before[1]);
  expect(feed.change()).toEqual({ kind: "append", count: 1 });
});

test("an older page takes the result that waited without its call", () => {
  const feed = createFeed();
  feed.reset([result(20, "a"), message(30, "later")]);
  flush();
  expect(feed.blocks().map((block) => block.kind)).toEqual([
    "result",
    "message",
  ]);
  feed.prepend([message(0, "first"), call(10, "a")]);
  flush();
  const kinds = feed.blocks().map((block) => block.kind);
  expect(kinds).toEqual(["message", "tool", "message"]);
  const tool = feed.blocks()[1];
  if (tool?.kind !== "tool") throw new Error("a tool block");
  expect(tool.result()?.text).toBe("ok");
  expect(feed.change().kind).toBe("prepend");
});

test("trimming cuts at a line's edge and says where the held part ends", () => {
  const feed = createFeed();
  feed.reset([
    message(0, "a"),
    message(10, "b"),
    message(10, "b2", 1),
    message(20, "c"),
    message(30, "d"),
  ]);
  flush();
  expect(feed.trimNewest(10)).toBeNull();
  // Two blocks would cut the line at 10 in two: the cut moves past it.
  expect(feed.trimNewest(2)).toBe(20);
  flush();
  expect(feed.blocks().map((block) => block.key)).toEqual([
    "0.0",
    "10.0",
    "10.1",
  ]);
});

test("trimming the oldest blocks keeps a line whole and reports where the held part starts", () => {
  const feed = createFeed();
  feed.reset([
    message(0, "a"),
    message(10, "b"),
    message(10, "c", 1),
    message(20, "d"),
    call(30, "x"),
    result(40, "x"),
  ]);
  flush();
  expect(feed.trimOldest(10)).toBeNull();
  // Three blocks would cut the line at 10 in two: the cut moves past it.
  expect(feed.trimOldest(3)).toBe(20);
  flush();
  expect(feed.blocks().map((block) => block.key)).toEqual(["20.0", "30.0"]);
  // The call that stayed still takes its result in place.
  const tool = feed.blocks()[1];
  if (tool?.kind !== "tool") throw new Error("expected the call");
  expect(tool.result()).toEqual({
    text: "ok",
    truncated: false,
    isError: false,
  });
});

test("keys are unique and in file order", () => {
  const feed = createFeed();
  feed.reset([message(0, "a"), message(0, "b", 1), message(5, "c")]);
  flush();
  expect(feed.blocks().map((block) => block.key)).toEqual([
    "0.0",
    "0.1",
    "5.0",
  ]);
});

test("the same notice in a row is one line with its number", () => {
  const note = (
    offset: number,
    notice: "task_update" | "command_ended",
  ): Item => ({ kind: "notice", offset, n: 0, at: `at-${offset}`, notice });
  const feed = createFeed();
  feed.reset([
    message(0, "run it"),
    note(10, "task_update"),
    note(20, "task_update"),
    note(30, "command_ended"),
    note(40, "task_update"),
  ]);
  flush();
  /** Each block by its kind, a notice by the number its line stands for. */
  const lines = () => {
    const rows = noticeRows(feed.blocks());
    return feed
      .blocks()
      .map((block) =>
        block.kind === "notice" ? rows.get(block)?.count : block.kind,
      );
  };
  expect(lines()).toEqual(["message", 2, 0, 1, 1]);

  // One more raises the number of the line that stands, with the last one's time.
  feed.append([note(50, "task_update")]);
  flush();
  expect(lines()).toEqual(["message", 2, 0, 1, 2, 0]);
  const last = feed.blocks()[4]!;
  expect(noticeRows(feed.blocks()).get(last)?.at).toBe("at-50");

  // Words between two of them end the row.
  feed.append([message(60, "stop"), note(70, "task_update")]);
  flush();
  expect(lines()).toEqual(["message", 2, 0, 1, 2, 0, "message", 1]);
});

test("a message splits into typed words and pastes, each on its own", () => {
  const split = (text: string, ...places: [number, number][]) =>
    pasteParts(
      text,
      places.map(([start, end]) => ({ start, end })),
    ).map((part) => [part.pasted ? "paste" : "typed", part.text]);
  expect(split("See:\nlog\nWhy?", [5, 8])).toEqual([
    ["typed", "See:"],
    ["paste", "log"],
    ["typed", "Why?"],
  ]);
  expect(split("one\ntwo", [0, 3], [4, 7])).toEqual([
    ["paste", "one"],
    ["paste", "two"],
  ]);
  // The line breaks of the paste and of the typed words stay; the joint does not.
  expect(split("a\n\n\nx\n\n\nb", [3, 6])).toEqual([
    ["typed", "a\n"],
    ["paste", "\nx\n"],
    ["typed", "\nb"],
  ]);
});
