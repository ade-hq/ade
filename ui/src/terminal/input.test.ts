import { expect, it, vi } from "vitest";
import { CoreHarness } from "../ipc/fake/harness";
import { fixtureWelcome } from "../ipc/fake/core";
import { fromBase64, utf8, type Args } from "../ipc/wire";
import { InputWriter, type InputTarget } from "./input";

it("serializes paste chunks and keyboard input, then drops the tail of an ambiguous write", async () => {
  const core = new CoreHarness();
  const client = await core.connect({
    ...fixtureWelcome,
    limits: { ...fixtureWelcome.limits, max_input_bytes: 2 },
  });
  const writer = new InputWriter();
  const target = { stream: 1, generation: 1 };
  const current = () => true;
  const paste = writer.write(client, target, Uint8Array.of(1, 2, 3), current);
  const key = writer.write(client, target, Uint8Array.of(4), current);
  await vi.waitFor(() => expect(core.requests).toHaveLength(1));
  // The keyboard request cannot overtake any chunk of the paste.
  const first = core.requests[0];
  if (!first) throw new Error("No paste request");
  expect(fromBase64((first.args as Args<"terminal.input">).data)).toEqual(
    Uint8Array.of(1, 2),
  );
  core.onRequest = (request) => {
    const { data } = request.args as Args<"terminal.input">;
    core.reply(request, { written: fromBase64(data).length });
  };
  core.reply(first, { written: 2 });
  await Promise.all([paste, key]);
  expect(
    core.requests.map(({ args }) => [
      ...fromBase64((args as Args<"terminal.input">).data),
    ]),
  ).toEqual([[1, 2], [3], [4]]);

  core.onRequest = () => core.disconnect();
  await expect(
    writer.write(client, target, Uint8Array.of(5, 6, 7), current),
  ).rejects.toThrow("Connection interrupted");
  expect(core.requests).toHaveLength(4);
});

/** ADE-700: a writer whose first request, "a", still waits for its answer. */
async function slowLine(limits: Partial<typeof fixtureWelcome.limits> = {}) {
  const core = new CoreHarness();
  const client = await core.connect({
    ...fixtureWelcome,
    limits: { ...fixtureWelcome.limits, ...limits },
  });
  const writer = new InputWriter();
  const type = (
    text: string,
    isCurrent = () => true,
    target: InputTarget = { stream: 1, generation: 1 },
  ) => writer.write(client, target, utf8.encode(text), isCurrent);
  const textOf = ({ args }: (typeof core.requests)[number]) =>
    new TextDecoder().decode(fromBase64((args as Args<"terminal.input">).data));
  const accept = (request: (typeof core.requests)[number]) =>
    core.reply(request, { written: utf8.encode(textOf(request)).length });
  const first = type("a");
  await vi.waitFor(() => expect(core.requests).toHaveLength(1));
  return {
    core,
    writer,
    type,
    accept,
    first,
    sent: () => core.requests.map(textOf),
    /** The slow answer comes, and later requests are answered at once. */
    answer() {
      core.onRequest ??= accept;
      const [request] = core.requests;
      if (!request) throw new Error("No first request");
      accept(request);
    },
  };
}

it("sends what was typed during a slow answer in one request, and Enter by itself", async () => {
  const { writer, type, first, sent, answer } = await slowLine();
  // Typing, an input method and an emoji; a suggestion puts in a whole word.
  const text = [..."bc Привет, 你好 👋🏽", " suggestion", " é"];
  const typed = text.map((part) => type(part));
  const enter = type("\r");
  let drained = false;
  const drain = writer.drained().then(() => (drained = true));
  await new Promise((done) => setTimeout(done));
  expect(sent()).toEqual(["a"]);
  expect(drained).toBe(false);

  answer();
  await Promise.all([first, ...typed, enter, drain]);
  expect(sent()).toEqual(["a", text.join(""), "\r"]);
});

it("keeps keys and pastes in requests of their own, in order", async () => {
  const { writer, type, sent, answer } = await slowLine();
  const paste = "\x1b[200~one\rtwo\x1b[201~";
  const parts = ["b", "c", "\x7f", "d", "e", "\x1b[A", "\x1b[B", "f", "g"];
  for (const part of [...parts, paste, "h", "i", "\u0085", "j", "k"])
    void type(part);
  answer();
  await writer.drained();
  expect(sent()).toEqual([
    "a",
    "bc",
    "\x7f",
    "de",
    "\x1b[A",
    "\x1b[B",
    "fg",
    paste,
    "hi",
    "\u0085",
    "jk",
  ]);
});

it("splits waiting text at the size limits, between writes", async () => {
  const small = await slowLine({ max_input_bytes: 5, input_queue_bytes: 18 });
  // Two bytes each: a third letter would not fit whole.
  for (const letter of "жук") void small.type(letter);
  void small.type("longer");
  void small.type("b");
  void small.type("c");
  await expect(small.type("dddd")).rejects.toThrow("queue is full");
  small.answer();
  await small.writer.drained();
  expect(small.sent()).toEqual(["a", "жу", "к", "longe", "r", "bc"]);
  // Joined writes gave all their room in the queue back.
  await small.type("d".repeat(18));

  const max_frame_bytes = 150;
  const narrow = await slowLine({ max_frame_bytes });
  const text = "0123456789".repeat(5);
  for (const digit of text) void narrow.type(digit);
  narrow.answer();
  await narrow.writer.drained();
  expect(narrow.sent().join("")).toBe(`a${text}`);
  expect(narrow.core.requests.length).toBeLessThan(10);
  for (const request of narrow.core.requests)
    expect(
      JSON.stringify({ ...request, id: 0xffff_ffff }).length,
    ).toBeLessThanOrEqual(max_frame_bytes);
});

it.each(["refused", "cut short", "lost"] as const)(
  "tells every joined write that its request was %s, and sends nothing twice",
  async (how) => {
    const { core, writer, type, accept, first, sent, answer } =
      await slowLine();
    const joined = ["b", "c", "d"].map((letter) => type(letter));
    const enter = type("\r");
    core.onRequest = (request) => {
      if (sent().length !== 2) accept(request);
      else if (how === "lost") core.disconnect();
      else if (how === "cut short") core.reply(request, { written: 1 });
      else
        core.refuse(request, {
          code: "pty_io",
          message: "PTY write failed",
          retryable: false,
          admitted: false,
          details: { platform_code: "io", written: 1 },
        });
    };
    const outcomes = Promise.allSettled([...joined, enter]);
    answer();
    await first;
    const [b, c, d, last] = await outcomes;
    expect(b).toMatchObject({ status: "rejected" });
    expect([c, d]).toEqual([b, b]);
    await writer.drained();
    // Enter was never in that request: it goes if there is still a connection.
    expect(last?.status).toBe(how === "lost" ? "rejected" : "fulfilled");
    expect(sent()).toEqual(["a", "bcd", ...(how === "lost" ? [] : ["\r"])]);
  },
);

it("asks each joined write whether its target still stands", async () => {
  const { core, writer, type, answer } = await slowLine();
  const stale = expect(type("b", () => false)).rejects.toThrow(
    "Terminal input target changed",
  );
  const kept = [type("c"), type("d")];
  const next = { stream: 2, generation: 1 };
  const other = ["e", "f"].map((letter) => type(letter, undefined, next));
  answer();
  await Promise.all([stale, ...kept, ...other]);
  await writer.drained();
  expect(core.requests.slice(1).map(({ args }) => args)).toEqual([
    { stream: 1, expect_generation: 1, data: btoa("cd") },
    { stream: 2, expect_generation: 1, data: btoa("ef") },
  ]);
});
