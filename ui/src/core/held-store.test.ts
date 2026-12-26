// ADE-918: what the person reads after the core has tried a press again beside a database that
// another program holds, and gave it up.
import { afterEach, expect, test, vi } from "vitest";

import type { CoreError } from "../ipc/client";

async function told(
  language: "ru" | "en",
  payload: Omit<CoreError["payload"], "admitted">,
) {
  vi.resetModules();
  vi.stubGlobal("localStorage", {
    getItem: (key: string) => (key === "ade.ui.language.v1" ? language : null),
    setItem: () => undefined,
    removeItem: () => undefined,
  });
  const [errors, client] = await Promise.all([
    import("./errors"),
    import("../ipc/client"),
  ]);
  return errors.describeError(
    new client.CoreError({ ...payload, admitted: false }),
  );
}

const said = (language: "ru" | "en", state: string, retryable = true) =>
  told(language, {
    code: "store_unavailable",
    message: "Another program holds the store",
    retryable,
    details: { state },
  });

afterEach(() => vi.unstubAllGlobals());

test.each([
  [
    "ru",
    "База данных adehq сейчас занята. Ничего не изменилось. Нажмите ещё раз.",
  ],
  [
    "en",
    "The adehq database is busy right now. Nothing has changed. Press again.",
  ],
] as const)(
  "a press that a held database refused, %s",
  async (language, words) => {
    const { text, detail } = await said(language, "locked");
    expect(text).toBe(words);
    // The words name the cause, so the core's own message is not repeated under them.
    expect(detail).not.toContain("Another program");
  },
);

test.each([
  [
    "ru",
    "Агент ещё останавливается и не получил ваш ответ. Нажмите ещё раз позже.",
  ],
  [
    "en",
    "The agent is still being stopped, so it did not get your answer. Press again later.",
  ],
] as const)(
  "an answer behind a stop that has not ended, %s",
  async (language, words) => {
    const { text } = await told(language, {
      code: "timeout",
      message: "The agent is still being stopped",
      retryable: true,
      details: { what: "stop", after_ms: 15_000 },
    });
    expect(text).toBe(words);
  },
);

test("a core without its database does not ask for another press", async () => {
  // Another cause, and a core that waits for a held database before it opens it.
  for (const [state, retryable] of [
    ["unavailable", true],
    ["locked", false],
  ] as const) {
    const { text } = await said("en", state, retryable);
    expect(text).toBe("The core store is unavailable");
  }
});
