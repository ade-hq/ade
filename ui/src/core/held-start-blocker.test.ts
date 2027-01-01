// ADE-1230: a held Codex start that waits for the policy file says so in its own row. The same code
// on a refused first Start keeps the line it had, since nothing waits there.
import { afterEach, expect, test, vi } from "vitest";
import type { ErrorTexts } from "./errors";

const WAITING =
  "The start is waiting: the model selection rules cannot be read. Fix them and it will go on by itself.";

async function load() {
  vi.resetModules();
  vi.stubGlobal("localStorage", {
    getItem: (key: string) => (key === "ade.ui.language.v1" ? "en" : null),
    setItem: () => undefined,
    removeItem: () => undefined,
  });
  const [errors, client] = await Promise.all([
    import("./errors"),
    import("../ipc/client"),
  ]);
  const found: unknown = Reflect.get(errors, "heldStartText");
  const rowTexts =
    typeof found === "function" ? (found as ErrorTexts) : undefined;
  const line = (texts?: ErrorTexts) =>
    errors.describeError(
      new client.CoreError({
        code: "conflict",
        message: "The account pick policy is invalid",
        retryable: true,
        admitted: false,
        details: { reason: "invalid_pick_policy" },
      }),
      true,
      texts,
    ).text;
  return { line, rowTexts };
}

afterEach(() => vi.unstubAllGlobals());

test("the held start's row says that the start waits", async () => {
  const { line, rowTexts } = await load();
  expect(line(rowTexts)).toBe(WAITING);
});

test("a refused first Start keeps the general line", async () => {
  const { line } = await load();
  expect(line()).not.toBe(WAITING);
  expect(line()).toBe("The state changed. Try again.");
});
