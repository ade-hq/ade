// The header of an agent goes by the windows that count for it (docs/contracts/accounts.md 4.4,
// ADE-881): the core names its models with the tab, and the page compares no model names itself.
import { expect, test } from "vitest";
import type { Common_Account } from "../ipc/wire.generated";
import { strings } from "../strings";
import { accountLimitLabel } from "./RoleTabHeader";

const now = Date.parse("2026-12-26T06:00:00.000Z");
const reset = new Date(now + 3_600_000).toISOString();

const window = (name: string, percent: number, model?: string) => ({
  name,
  ...(model ? { model } : {}),
  used_percent: percent,
  resets_at: reset,
  window_minutes: 10_080,
  reached: percent === 100,
});

const account = {
  limits: {
    source: "claude_usage_control",
    read_at: new Date(now).toISOString(),
    verdict: "full",
    windows: [
      window("seven_day", 30),
      window("seven_day_scoped.1", 95, "Fable"),
      window("seven_day_oauth_apps", 100),
    ],
  },
} as unknown as Common_Account;

test("an agent shows the fullest of the common windows and its own model's", () => {
  const { percentOf } = strings;
  expect(accountLimitLabel(account, now, ["Fable"])).toEqual({
    short: `Fable ${percentOf(95)}`,
    full: `${strings.usage.limits.classes.week} (Fable) ${percentOf(95)}`,
  });
  const common = { short: percentOf(30) };
  expect(accountLimitLabel(account, now, ["Opus"])).toEqual(common);
  // The core cannot tell the model.
  expect(accountLimitLabel(account, now)).toEqual(common);
  // A common window that is as full stands without a name.
  const even = structuredClone(account);
  even.limits!.windows[0]!.used_percent = 95;
  expect(accountLimitLabel(even, now, ["Fable"])).toEqual({
    short: percentOf(95),
  });
  expect(accountLimitLabel(account, now + 7_200_000, ["Fable"])).toBe(
    undefined,
  );
});
