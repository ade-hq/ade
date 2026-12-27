import { createRoot, createSignal, flush } from "solid-js";
import { expect, test, vi } from "vitest";
import { CoreError, type CoreClient } from "../ipc/client";
import { HELD_LIMIT, createDialogue } from "./reader";
import type { Block, Item } from "./feed";

/** A session file of one-item lines, ten bytes each, served as `dialogue.read` does. */
class FakeFile {
  session = "s1";
  /** The record does not exist yet. */
  missing = false;
  onRead: (() => void) | undefined;
  lines: string[] = [];
  requests: { after?: number; before?: number; limit?: number }[] = [];

  add(count: number, label = "line") {
    for (let index = 0; index < count; index += 1) {
      this.lines.push(`${label} ${this.lines.length}`);
    }
  }

  private item(index: number): Item {
    return {
      kind: "message",
      offset: index * 10,
      n: 0,
      role: "assistant",
      text: this.lines[index] ?? "",
      truncated: false,
    };
  }

  read(args: { after?: number; before?: number; limit?: number }) {
    this.requests.push(args);
    this.onRead?.();
    if (this.missing) {
      return {
        state: "unavailable",
        client: "claude_code",
        reason: "file_missing",
      };
    }
    const size = this.lines.length * 10;
    const limit = args.limit ?? 50;
    const wire = (from: number, to: number) => ({
      state: "available",
      client: "claude_code",
      session_id: this.session,
      generation: 1,
      items: Array.from({ length: to - from }, (_, index) =>
        this.item(from + index),
      ),
      start: from * 10,
      end: to * 10,
      size,
      older: from > 0,
      more: false,
    });
    if (args.after !== undefined) {
      if (args.after > size) throw expired();
      const from = args.after / 10;
      const to = Math.min(this.lines.length, from + limit);
      return { ...wire(from, to), more: to < this.lines.length };
    }
    if (args.before !== undefined && args.before > size) throw expired();
    const to = (args.before ?? size) / 10;
    return wire(Math.max(0, to - limit), to);
  }
}

function expired() {
  return new CoreError({
    code: "cursor_expired",
    message: "The record is shorter than the offset",
    retryable: false,
    admitted: false,
    details: {},
  });
}

function mount(
  file: FakeFile,
  options: { atEnd?: () => boolean; answered?: () => Promise<void> } = {},
) {
  const client = {
    request: async (_op: string, args: object) => {
      const page = file.read(args);
      await options.answered?.();
      return page;
    },
  } as unknown as CoreClient;
  return createRoot((dispose) => {
    const [grown, setGrown] = createSignal<unknown>(undefined);
    const [nudge, setNudge] = createSignal<unknown>(0);
    const [reread, setReread] = createSignal<unknown>(0);
    const dialogue = createDialogue({
      client: () => client,
      terminalId: () => "t1",
      grown,
      nudge,
      reread,
      atEnd: options.atEnd ?? (() => true),
    });
    return { dialogue, setGrown, setNudge, setReread, dispose };
  });
}

const texts = (blocks: readonly Block[]) =>
  blocks.map((block) => (block.kind === "message" ? block.text : ""));

async function until(check: () => void) {
  await vi.waitFor(() => {
    flush();
    check();
  });
}

test("following a record past the cap drops the oldest blocks and keeps the start right", async () => {
  const file = new FakeFile();
  file.add(10);
  const { dialogue, setGrown, dispose } = mount(file);
  flush();
  await until(() => expect(dialogue.feed.blocks()).toHaveLength(10));

  file.add(HELD_LIMIT + 60, "later");
  setGrown({ size: file.lines.length * 10 });
  flush();
  await until(() =>
    expect(texts(dialogue.feed.blocks()).at(-1)).toBe(file.lines.at(-1)),
  );
  const held = dialogue.feed.blocks();
  expect(held.length).toBeLessThanOrEqual(HELD_LIMIT);
  expect(held.length).toBeGreaterThan(HELD_LIMIT - 10);
  expect(texts(held)[0]).not.toBe("line 0");
  expect(dialogue.older()).toBe(true);

  // The older read starts where the held part does.
  const first = held[0];
  if (!first) throw new Error("no block held");
  await dialogue.loadOlder();
  expect(file.requests.at(-1)?.before).toBe(first.offset);
  dispose();
});

test("an older page that the file no longer has starts over from the newest page", async () => {
  const file = new FakeFile();
  file.add(200);
  const { dialogue, dispose } = mount(file);
  flush();
  await until(() => expect(dialogue.feed.blocks()).toHaveLength(50));
  expect(dialogue.older()).toBe(true);

  // The record is replaced by a shorter one below the offset the reader holds.
  file.lines = [];
  file.add(30, "fresh");
  await dialogue.loadOlder();
  await until(() => expect(dialogue.feed.blocks()).toHaveLength(30));
  expect(texts(dialogue.feed.blocks())[0]).toBe("fresh 0");
  expect(dialogue.older()).toBe(false);
  dispose();
});

test("a session that changes while the owner reads older pages is applied", async () => {
  const file = new FakeFile();
  file.add(900);
  const { dialogue, setNudge, dispose } = mount(file);
  flush();
  await until(() => expect(dialogue.feed.blocks()).toHaveLength(50));
  // Older pages until the newest blocks were dropped to make room.
  for (let step = 0; step < 13 && dialogue.atLatest(); step += 1) {
    await dialogue.loadOlder();
    flush();
  }
  await until(() => expect(dialogue.atLatest()).toBe(false));

  file.session = "s2";
  file.lines = [];
  file.add(5, "new session");
  setNudge("changed");
  flush();
  await until(() => expect(dialogue.feed.blocks()).toHaveLength(5));
  expect(texts(dialogue.feed.blocks())[0]).toBe("new session 0");
  expect(dialogue.atLatest()).toBe(true);
  dispose();
});

test("events taken up again after a gap read what the journal lost", async () => {
  const file = new FakeFile();
  file.add(5);
  const { dialogue, setNudge, dispose } = mount(file);
  flush();
  await until(() => expect(dialogue.feed.blocks()).toHaveLength(5));

  // A line was appended while no event reached the view: nothing says so but the
  // gap itself.
  file.add(1, "missed");
  setNudge("resync 1");
  flush();
  await until(() => expect(dialogue.feed.blocks()).toHaveLength(6));
  expect(texts(dialogue.feed.blocks()).at(-1)).toBe("missed 5");
  dispose();
});

test("growth that is told while the newest page loads is read after it", async () => {
  const file = new FakeFile();
  file.add(3);
  let answer = () => {};
  const { dialogue, setGrown, dispose } = mount(file, {
    // The page is of before the growth, and its answer comes after the event.
    answered: () => new Promise<void>((done) => (answer = done)),
  });
  flush();
  await until(() => expect(file.requests).toHaveLength(1));
  file.add(1, "later");
  setGrown({ size: file.lines.length * 10 });
  flush();
  expect(file.requests, "the first page is still awaited").toHaveLength(1);
  answer();
  await until(() => expect(file.requests).toHaveLength(2));
  answer();
  await until(() =>
    expect(texts(dialogue.feed.blocks())).toEqual([
      "line 0",
      "line 1",
      "line 2",
      "later 3",
    ]),
  );
  expect(file.requests, "one read more, from the end held").toHaveLength(2);
  expect(file.requests.at(-1)?.after).toBe(30);
  dispose();
});

test("a stream of growth under one read gives one read more", async () => {
  const file = new FakeFile();
  file.add(3);
  let answer = () => {};
  const { dialogue, setGrown, dispose } = mount(file, {
    answered: () => new Promise<void>((done) => (answer = done)),
  });
  flush();
  await until(() => expect(file.requests).toHaveLength(1));
  for (let event = 0; event < 100; event += 1) {
    file.add(1, "later");
    setGrown({ size: file.lines.length * 10 });
    flush();
  }
  answer();
  await until(() => expect(file.requests).toHaveLength(2));
  answer();
  await until(() => expect(dialogue.feed.blocks()).toHaveLength(103));
  await new Promise<void>((done) => setTimeout(done, 20));
  flush();
  expect(file.requests, "the reading ends with the stream").toHaveLength(2);
  dispose();
});

test("a record that comes while its absence is answered is read after it", async () => {
  const file = new FakeFile();
  file.add(3);
  file.missing = true;
  let answer = () => {};
  const { dialogue, setGrown, dispose } = mount(file, {
    answered: () => new Promise<void>((done) => (answer = done)),
  });
  flush();
  await until(() => expect(file.requests).toHaveLength(1));
  file.missing = false;
  setGrown({ size: file.lines.length * 10 });
  flush();
  answer();
  await until(() => expect(file.requests).toHaveLength(2));
  answer();
  await until(() => expect(dialogue.state().phase).toBe("ready"));
  expect(dialogue.feed.blocks()).toHaveLength(3);
  dispose();
});

test("a record that grows while the owner reads above the end keeps the cap and the place read", async () => {
  const file = new FakeFile();
  file.add(10);
  const { dialogue, setGrown, dispose } = mount(file, { atEnd: () => false });
  flush();
  await until(() => expect(dialogue.feed.blocks()).toHaveLength(10));

  file.add(HELD_LIMIT + 60, "later");
  setGrown({ size: file.lines.length * 10 });
  flush();
  await until(() => expect(dialogue.atLatest()).toBe(false));
  const held = dialogue.feed.blocks();
  expect(held.length).toBeLessThanOrEqual(HELD_LIMIT);
  // What the owner reads, at the top, did not move.
  expect(texts(held)[0]).toBe("line 0");
  dispose();
});

test("a long catch-up never holds more than the cap and one page", async () => {
  const file = new FakeFile();
  file.add(10);
  const { dialogue, setGrown, dispose } = mount(file);
  flush();
  await until(() => expect(dialogue.feed.blocks()).toHaveLength(10));

  let peak = 0;
  file.onRead = () => {
    flush();
    peak = Math.max(peak, dialogue.feed.blocks().length);
  };
  file.add(1_500, "later");
  setGrown({ size: file.lines.length * 10 });
  flush();
  await until(() =>
    expect(texts(dialogue.feed.blocks()).at(-1)).toBe(file.lines.at(-1)),
  );
  // The follow page is 200 items: the most held is the cap and one page.
  expect(peak).toBeLessThanOrEqual(HELD_LIMIT + 200);
  expect(dialogue.feed.blocks().length).toBeLessThanOrEqual(HELD_LIMIT);
  dispose();
});

test("a state installed afresh reads the newest page even when the session is the same", async () => {
  const file = new FakeFile();
  file.add(900);
  const { dialogue, setReread, dispose } = mount(file);
  flush();
  await until(() => expect(dialogue.feed.blocks()).toHaveLength(50));
  for (let step = 0; step < 13 && dialogue.atLatest(); step += 1) {
    await dialogue.loadOlder();
    flush();
  }
  await until(() => expect(dialogue.atLatest()).toBe(false));

  // A turn was appended while no event reached the view, then the journal
  // expired and the core's state was installed again. The session is the same.
  file.add(1, "missed");
  setReread(1);
  flush();
  await until(() => expect(dialogue.atLatest()).toBe(true));
  expect(texts(dialogue.feed.blocks()).at(-1)).toBe("missed 900");
  dispose();
});

test("growth while the file was missing reads it once it exists", async () => {
  const file = new FakeFile();
  file.add(3);
  file.missing = true;
  const { dialogue, setGrown, dispose } = mount(file);
  flush();
  await until(() => expect(dialogue.state().phase).toBe("unavailable"));

  // The file is created; nothing about the agent changes but its growth.
  file.missing = false;
  setGrown({ size: file.lines.length * 10 });
  flush();
  await until(() => expect(dialogue.state().phase).toBe("ready"));
  expect(dialogue.feed.blocks()).toHaveLength(3);
  dispose();
});
