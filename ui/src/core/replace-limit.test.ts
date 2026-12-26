// The line of an account in the replace form names the model where only that model's own week has a
// number (docs/contracts/usage.md 2.3, ADE-881).
import { flush } from "solid-js";
import { afterEach, expect, test } from "vitest";
import type { Common_Account } from "../ipc/wire.generated";
import { language, setLanguage } from "../strings";
import { limitLine } from "./HandoverPanel";

const now = Date.parse("2026-12-26T06:00:00.000Z");
const before = language();
afterEach(() => {
  setLanguage(before);
  flush();
});

const account = (
  common: number | null,
  scoped: number | null,
  model?: string,
) =>
  ({
    limits: {
      source: "claude_usage_control",
      read_at: new Date(now).toISOString(),
      verdict: "room",
      windows: [
        ["seven_day", common] as const,
        ["seven_day_scoped.1", scoped, model] as const,
      ].map(([name, used_percent, model]) => ({
        name,
        ...(model ? { model } : {}),
        used_percent,
        resets_at: new Date(now + 3_600_000).toISOString(),
        window_minutes: 10_080,
        reached: used_percent === 100,
      })),
    },
  }) as unknown as Common_Account;

test.each([
  ["ru", "Лимит: 30\u00a0%", "Лимит: Fable 95\u00a0%"],
  ["en", "Limit: 30%", "Limit: Fable 95%"],
] as const)(
  "a percentage of one model has its name, in %s",
  (chosen, common, fable) => {
    setLanguage(chosen);
    flush();
    expect(limitLine(account(30, 95, "Fable"), now)).toBe(common);
    expect(limitLine(account(null, 95, "Fable"), now)).toBe(fable);
    // The vendor can leave out which model it is: then the number is nobody's.
    expect(limitLine(account(null, 95), now)).toBeUndefined();
  },
);
