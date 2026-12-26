// One model's own week does not speak for the account (docs/contracts/usage.md 2.3, ADE-881).
import { describe, expect, test } from "vitest";
import type { Common_UsageLimitWindow } from "../ipc/wire.generated";
import { pressure, worstWindow } from "../overview/limit-rings";
import { strings } from "../strings";
import { leadingWindow, modelsUsedUp } from "./leading-window";
import {
  classWindow,
  modelsUsedUpText,
  rowWindow,
  type Reading,
} from "./texts";
import type { LimitsAccount } from "./usage-source";

const at = "2026-12-26T05:00:00.000Z";

const week = (
  name: string,
  percent: number | null,
  fields: Partial<Common_UsageLimitWindow> = {},
): Common_UsageLimitWindow => ({
  name,
  class: "week",
  used_percent: percent,
  reached: percent === 100,
  resets_at: at,
  window_minutes: 10_080,
  state: "current",
  ends_at: at,
  ends_by: "reset",
  ...fields,
});

const common = week("seven_day", 30);
const fable = week("seven_day_scoped.1", 100, { model: "Fable" });
const apps = week("seven_day_oauth_apps", 100);

const reading = (
  windows: Common_UsageLimitWindow[],
  headline: string | null = null,
): Reading => ({
  state: "fresh",
  source: "claude_usage_control",
  read_at: at,
  completeness: "complete",
  headline,
  windows,
});

const account = (windows: Common_UsageLimitWindow[]): LimitsAccount => ({
  account_id: "a",
  client: "claude_code",
  label: "a",
  kind: "subscription",
  is_default: false,
  sign_in: "signed_in",
  reading: reading(windows),
  projects: [],
});

const named = (windows: Common_UsageLimitWindow[]) =>
  leadingWindow(windows)?.name;

describe("the window that speaks for an account", () => {
  test("is one of all models before the used-up week of one", () => {
    expect(named([fable, common])).toBe("seven_day");
    const session = week("five_hour", 60, { class: "five_hour" });
    expect(named([fable, common, session])).toBe("five_hour");
    // The vendor can leave out which model it is.
    expect(named([week("seven_day_scoped.2", 100), common])).toBe("seven_day");
  });

  test("is the week of one model where no other says anything", () => {
    expect(named([fable])).toBe(fable.name);
    expect(named([week("seven_day", null), fable])).toBe(fable.name);
    expect(named([week("seven_day", 80, { state: "reset" }), fable])).toBe(
      fable.name,
    );
  });

  test("is never the week of the connected apps", () => {
    expect(named([apps, common])).toBe("seven_day");
    expect(leadingWindow([apps])).toBeNull();
    expect(rowWindow(reading([apps, common]))?.name).toBe("seven_day");
    expect(rowWindow(reading([apps]))).toBeNull();
  });

  test("is the first of two that are used alike", () => {
    expect(named([week("a", 40), week("b", 40)])).toBe("a");
  });

  test("leads the phone's row also where an old core names another one, or none", () => {
    for (const headline of [fable.name, apps.name, "gone", null])
      expect(rowWindow(reading([fable, apps, common], headline))?.name).toBe(
        "seven_day",
      );
    // Where the others say nothing, the week of one model leads, with its name.
    expect(rowWindow(reading([apps, fable], apps.name))?.name).toBe(fable.name);
  });

  test("gives the week's column and the project's card the same answer", () => {
    expect(classWindow(reading([fable, common]), "week")?.name).toBe(
      "seven_day",
    );
    expect(worstWindow(account([fable, common]))?.name).toBe("seven_day");
    expect(pressure(account([fable, common]))).toBe(
      pressure(account([common])),
    );
  });
});

describe("the models that have used up their own week", () => {
  const used = strings.usage.limits.modelUsedUp;

  test("are named by the vendor's name, each once", () => {
    const opus = week("seven_day_scoped.2", 100, { model: "Opus" });
    expect(modelsUsedUp([common, fable, opus, fable])).toEqual([
      "Fable",
      "Opus",
    ]);
    expect(modelsUsedUpText(reading([common, fable]), [common])).toBe(
      used("Fable"),
    );
  });

  test("are none without a name, before the end and after the reset", () => {
    for (const other of [
      week("seven_day_scoped.1", 100),
      { ...fable, reached: false, used_percent: 95 },
      { ...fable, state: "reset" as const },
      apps,
    ])
      expect(modelsUsedUp([common, other])).toEqual([]);
  });

  test("are not named again where their window is shown", () => {
    expect(modelsUsedUpText(reading([fable]), [fable])).toBeNull();
  });

  test("are not named while a limit of all models is used up", () => {
    expect(modelsUsedUp([week("seven_day", 100), fable])).toEqual([]);
  });
});
