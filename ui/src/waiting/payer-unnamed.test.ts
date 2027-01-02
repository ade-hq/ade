// A payer with no file and no variable to name (docs/contracts/waiting.md 1): Claude Code names a
// token, and no settings name one.
import { flush } from "solid-js";
import { expect, test } from "vitest";
import type { Common_Waits } from "../ipc/wire.generated";
import { language, setLanguage } from "../strings";
import { waitReason } from "./agent-wait";

const unknown = {
  ru: "Не удалось подтвердить, что работа спишется с подписки. adehq сам агента не запускает. Запустите его сами.",
  en: "Could not confirm that this work is paid by the subscription. adehq does not start the agent itself. Start it yourself.",
};

test("a payer that nobody can name is told as unknown, not as a key or a cost", () => {
  const before = language();
  try {
    for (const now of ["ru", "en"] as const) {
      setLanguage(now);
      flush();
      for (const obstacle of ["metered", undefined] as const) {
        const wait: Common_Waits = {
          id: "wait",
          reason: "limit_reset",
          since: "2026-12-27T06:00:00.000Z",
          paid_elsewhere: { kind: "way" },
          ...(obstacle && { obstacle }),
        };
        expect(waitReason(wait, "claude_code")).toBe(unknown[now]);
      }
    }
  } finally {
    setLanguage(before);
    flush();
  }
});
