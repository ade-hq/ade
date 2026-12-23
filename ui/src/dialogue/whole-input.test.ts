// ADE-467: a cut request is read whole in parts, and only a whole one counts.
import { expect, test } from "vitest";
import { CoreError } from "../ipc/client";
import { byteLength } from "./approval-input";
import {
  keepRequest,
  keptRequest,
  loadWhole,
  nothingLoaded,
  type Loaded,
  type ReadPart,
} from "./whole-input";

const whole = "Заметка о сверке. ".repeat(20);
const bytes = byteLength(whole);

/** Gives the text in parts of `letters` characters, by byte offsets. */
const parts =
  (letters: number, id = "request-1"): ReadPart =>
  (offset) => {
    const before = new TextDecoder().decode(
      new TextEncoder().encode(whole).subarray(0, offset),
    ).length;
    const text = whole.slice(before, before + letters);
    const next = offset + byteLength(text);
    return Promise.resolve({
      request_id: id,
      offset,
      text,
      next: next < bytes ? next : null,
    });
  };

const refusal = (reason: string) =>
  new CoreError({
    code: "conflict",
    message: "fixture",
    retryable: true,
    admitted: false,
    details: { reason },
  });

test("the parts make the whole text, and a break goes on from where it was", async () => {
  let loaded: Loaded = nothingLoaded;
  let calls = 0;
  const load = (read: ReadPart) =>
    loadWhole(
      read,
      "request-1",
      bytes,
      loaded,
      () => true,
      (next) => (loaded = next),
    );
  const breaks: ReadPart = (offset) =>
    ++calls > 2 ? Promise.reject(new Error("dropped")) : parts(50)(offset);
  expect(await load(breaks)).toBe("failed");
  expect(loaded.text).toBe(whole.slice(0, 100));
  expect(loaded.next).toBe(byteLength(whole.slice(0, 100)));
  expect(await load(parts(50))).toBe("whole");
  expect(loaded).toEqual({ text: whole, next: null });
});

test("a request that ended, left the page or is another one is not whole", async () => {
  const seen: Loaded[] = [];
  const load = (read: ReadPart, shown = () => true, size = bytes) =>
    loadWhole(read, "request-1", size, nothingLoaded, shown, (next) =>
      seen.push(next),
    );
  expect(await load(() => Promise.reject(refusal("approval_changed")))).toBe(
    "ended",
  );
  expect(await load(() => Promise.reject(refusal("turn_changed")))).toBe(
    "failed",
  );
  expect(await load(parts(50), () => false)).toBe("left");
  expect(await load(parts(50, "request-2"))).toBe("failed");
  expect(await load(() => Promise.resolve(undefined))).toBe("failed");
  expect(seen).toEqual([]);
  // A text of another size is not the one asked about: it is read anew.
  expect(await load(parts(1000), () => true, bytes + 1)).toBe("failed");
  expect(seen).toEqual([nothingLoaded]);
});

test("a card that left the page finds its text and its answers", () => {
  const loaded = { text: "{", next: 1 };
  keepRequest("first", { loaded });
  keepRequest("first", { opened: true });
  expect(keptRequest("first")).toEqual({ loaded, opened: true, answers: null });
  for (let id = 0; id < 16; id++)
    keepRequest(`later-${String(id)}`, { opened: true });
  expect(keptRequest("first").opened).toBe(false);
});

test("an answer stays while there is a card that holds only its text", () => {
  const typed = [{ choices: [], ownChosen: true, own: "Paylane" }];
  const chosen = [{ choices: [1], ownChosen: false, own: "" }];
  const loaded = { text: "{", next: 1 };
  keepRequest("typed", { answers: typed });
  keepRequest("chosen", { answers: chosen });
  // An answer that was taken back holds nothing to lose.
  keepRequest("empty", {
    answers: [{ choices: [], ownChosen: false, own: "" }],
  });
  for (let id = 0; id < 40; id++) keepRequest(`text-${String(id)}`, { loaded });
  expect(keptRequest("typed").answers).toEqual(typed);
  expect(keptRequest("chosen").answers).toEqual(chosen);
  expect(keptRequest("empty").answers).toBeNull();
  // Fourteen texts fit beside the two answers, the newest ones.
  expect(keptRequest("text-25").loaded).toEqual(nothingLoaded);
  expect(keptRequest("text-26").loaded).toEqual(loaded);

  // Only among answers does the oldest go.
  for (let id = 0; id < 15; id++)
    keepRequest(`answer-${String(id)}`, { answers: chosen });
  expect(keptRequest("typed").answers).toBeNull();
  expect(keptRequest("chosen").answers).toEqual(chosen);
  keepRequest("late-text", { loaded });
  expect(keptRequest("chosen").answers).toEqual(chosen);
  expect(keptRequest("late-text").loaded).toEqual(nothingLoaded);
});
