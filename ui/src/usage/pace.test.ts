// The words of an account near its limits (docs/contracts/usage.md 2.8).
import { describe, expect, test } from "vitest";
import type {
  Common_UsageLimitWindow,
  Common_UsagePaceReason,
} from "../ipc/wire.generated";
import { strings } from "../strings";
import { paceText, roomText } from "./texts";

const words = strings.usage.limits.pace;
const at = "2026-12-12T05:00:00.000Z";

const week = (
  fields: Partial<Common_UsageLimitWindow> = {},
): Common_UsageLimitWindow => ({
  name: "seven_day",
  class: "week",
  used_percent: 92,
  reached: false,
  resets_at: at,
  window_minutes: 10_080,
  state: "current",
  ends_at: at,
  ends_by: "reset",
  ...fields,
});

const reason = (
  fields: Partial<Common_UsagePaceReason> = {},
): Common_UsagePaceReason => ({
  reason: "no_room",
  window: "seven_day",
  used_percent: 98,
  until: at,
  ...fields,
});

describe("the room for new agents", () => {
  test("is a percent, a trace of it, or none", () => {
    const { percentOf } = strings;
    expect(roomText(week({ room_percent: 38 }))).toBe(
      words.room(percentOf(38)),
    );
    expect(roomText(week({ room_percent: 0.4 }))).toBe(
      words.room(`< ${percentOf(1)}`),
    );
    expect(roomText(week({ room_percent: 0 }))).toBe(words.noRoom);
  });

  test("is not said by a core that does not know it", () => {
    expect(roomText(week())).toBeNull();
  });
});

describe("why an account is slowed down", () => {
  test("names the window as the lines above it do", () => {
    const { classes } = strings.usage.limits;
    const said = paceText(reason(), [week()]);
    expect(said).toBe(
      words.no_room(classes.week, strings.percentOf(98), words.until(at)),
    );
    const two = [week(), week({ name: "seven_day_scoped.1" })];
    expect(paceText(reason(), two)).toContain(`${classes.week} (seven_day)`);
    expect(paceText(reason({ window: "gone" }), two)).toMatch(/^gone: /);
  });

  test("speaks of the reset when its time is not known", () => {
    expect(paceText(reason({ until: null }), [week()])).toMatch(
      /до сброса лимита\.$|until the limit resets\.$/,
    );
  });

  test("gives both times of a weekly pace, or says nothing", () => {
    const pace = reason({ reason: "weekly_pace", runs_out_at: at });
    expect(paceText(pace, [week()])).toBe(words.weekly_pace(at, at));
    expect(paceText({ ...pace, until: null }, [week()])).toBeNull();
  });
});
