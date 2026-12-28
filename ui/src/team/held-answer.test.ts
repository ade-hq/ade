import { flush } from "solid-js";
import { expect, test } from "vitest";
import type { Common_Terminal } from "../ipc/wire.generated";
import { language, setLanguage } from "../strings";
import { answerWaits, createHeldAnswer } from "./held-answer";

const silent = "payer_unanswered:1:7";

test("only a line that stood there as the press began was read", () => {
  let line: string | undefined;
  const held = createHeldAnswer(
    () => ({ payer_unanswered: line }) as Common_Terminal,
  );
  const press = () => {
    held.begins(new Event("pointerdown"));
  };
  expect(held.shown(), "no line").toBeUndefined();
  line = silent;
  expect(held.shown(), "sent from the field").toBe(silent);
  press();
  expect(held.shown(), "it stood there").toBe(silent);
  line = undefined;
  press();
  line = silent;
  expect(held.shown(), "it came under the press").toBeUndefined();
  press();
  line = "payer_unanswered:1:8";
  expect(held.shown(), "another silence came").toBeUndefined();
  press();
  line = undefined;
  expect(held.shown(), "it went").toBeUndefined();
});

test("an answer that waits says why", () => {
  const previous = language();
  const since = "2026-12-28T00:00:00.000Z";
  try {
    setLanguage("en");
    flush();
    const says = (
      kept: "key" | "unknown" | "asking",
      held?: Parameters<typeof answerWaits>[0]["held"],
    ) => answerWaits({ kept, held }, "claude_code");
    const payer =
      "Your answer is saved. The agent gets it when you press “Continue” on its tab.";
    const key = {
      id: "payer:1:1",
      since,
      paid_elsewhere: { kind: "key" },
    } as const;
    expect(says("key", key)).toBe(payer);
    // A dialogue that was only brought back has no line of its own.
    expect(says("unknown")).toBe(payer);
    expect(says("asking")).toBe(
      "Your answer is saved and waiting: adehq is asking who pays for the agent’s work.",
    );
    expect(says("unknown", { id: silent, since })).toBe(
      "Your answer is saved. Claude Code does not say who is signed in. adehq will ask again. Letters and events for the agent are waiting.",
    );
    expect(says("unknown", { id: silent, since, signed_out: "nobody" })).toBe(
      "Your answer is saved. Nobody is signed in to the Claude Code account. Letters and events for the agent wait until you sign in.",
    );
  } finally {
    setLanguage(previous);
    flush();
  }
});
