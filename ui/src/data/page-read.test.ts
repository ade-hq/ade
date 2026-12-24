// ADE-665: a refused read looked like an empty answer, so a role had no account to move to.
import { expect, test } from "vitest";
import { ClosedHere, CoreError, RequestLost, deferred } from "../ipc/client";
import { createPageRead } from "./page-read";

const refusal = new CoreError({
  code: "internal",
  message: "the read failed",
  retryable: false,
  admitted: false,
  details: {},
} as ConstructorParameters<typeof CoreError>[0]);
const refused = () => Promise.reject<string[]>(refusal);

test("a refusal is no empty answer, and the next answer ends it", async () => {
  const read = createPageRead<string[]>();
  expect(await read("codex", refused)).toEqual({
    of: "codex",
    failed: refusal,
  });
  expect(await read("codex", async () => [])).toEqual({
    of: "codex",
    value: [],
  });
});

test("a refusal leaves the answer before it, but only to the same question", async () => {
  const read = createPageRead<string[]>();
  await read("codex", async () => ["first"]);
  expect(await read("codex", refused)).toEqual({
    of: "codex",
    value: ["first"],
    failed: refusal,
  });
  expect(await read("claude_code", refused)).toEqual({
    of: "claude_code",
    failed: refusal,
  });
});

test.each([
  ["this page closed the connection", new ClosedHere("closed", true)],
  ["it was closed before the request", new ClosedHere("closed")],
  ["the connection ended by itself", new RequestLost("lost", true)],
])("the last answer stands when %s", async (_, error) => {
  const read = createPageRead<string[]>();
  const lost = () => Promise.reject<string[]>(error);
  // Nothing was read yet: neither an empty answer nor a refusal.
  expect(await read("codex", lost)).toEqual({ of: "codex" });
  const answer = await read("codex", async () => ["first"]);
  expect(await read("codex", lost)).toBe(answer);
  expect(await read("codex", undefined)).toBe(answer);
});

test("a late refusal does not come back over a newer answer", async () => {
  const read = createPageRead<string[]>();
  const slow = deferred<string[]>();
  const early = read("codex", () => slow.promise);
  const answer = await read("codex", async () => ["new"]);
  slow.reject(refusal);
  await early;
  expect(await read("codex", undefined)).toBe(answer);
});
