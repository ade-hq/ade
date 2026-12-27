// The words of an account near its limits (docs/contracts/usage.md 2.8).
import { describe, expect, test } from "vitest";
import type {
  Common_UsageLimitWindow,
  Common_UsagePaceReason,
} from "../ipc/wire.generated";
import { strings } from "../strings";
import { paceText, roomText } from "./texts";
import type { LimitsAccount } from "./usage-source";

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

const account = (
  reasons: Common_UsagePaceReason[] = [],
  ceiling?: number,
): Pick<LimitsAccount, "pace" | "ceiling"> => ({
  pace: { mode: "slowed", reasons },
  ...(ceiling === undefined
    ? {}
    : {
        ceiling: {
          limit_percent: ceiling,
          gate: {
            state: "under",
            percent: null,
            window: null,
            resets_at: null,
          },
          basis: "observed",
          inferred_end: false,
        },
      }),
});

describe("the room for new agents", () => {
  const { percentOf } = strings;
  const trace = words.room(`< ${percentOf(1)}`);

  test("is a percent or a trace of it, down to the bound itself", () => {
    const said = (room_percent: number) =>
      roomText(week({ room_percent }), account());
    expect(said(38)).toBe(words.room(percentOf(38)));
    expect(said(0.4)).toBe(trace);
    expect(said(0)).toBe(trace);
  });

  test("is none only where no agent can start", () => {
    const full = week({ room_percent: 0 });
    for (const code of [
      "no_room",
      "reserve_reached",
      "new_worker_room",
    ] as const)
      expect(roomText(full, account([reason({ reason: code })]))).toBe(
        words.noRoom,
      );
    expect(roomText(full, account([reason({ window: "five_hour" })]))).toBe(
      trace,
    );
    expect(
      roomText(full, account([reason({ reason: "high_risk_margin" })])),
    ).toBe(trace);
    // The ceiling stops starts at its bound and is no reason of the pace.
    expect(roomText(full, account([], 92))).toBe(words.noRoom);
    expect(roomText(full, account([], 93))).toBe(trace);
  });

  test("is none at the vendor's own end, where full mode has no reasons", () => {
    const said = (fields: Partial<Common_UsageLimitWindow>) =>
      roomText(week(fields), {
        pace: { mode: "full", until: at, reasons: [] },
      });
    expect(said({ used_percent: 100, room_percent: 0 })).toBe(words.noRoom);
    expect(said({ reached: true, room_percent: 0 })).toBe(words.noRoom);
    expect(said({ used_percent: 99.9, room_percent: 0.1 })).toBe(trace);
  });

  test("is not said by a core that does not know it", () => {
    expect(roomText(week(), {})).toBeNull();
  });
});

describe("why an account is slowed down", () => {
  test("names the window as the lines above it do", () => {
    const { classes, mainLimit, names } = strings.usage.limits;
    const said = paceText(reason(), [week()]);
    expect(said).toBe(
      words.no_room(
        classes.week,
        strings.quota.left(2),
        words.until(at),
        words.here,
      ),
    );
    const two = [week(), week({ name: "seven_day_scoped.1" })];
    expect(paceText(reason(), two)).toContain(`${classes.week} (${mainLimit})`);
    expect(paceText(reason({ window: "gone" }), two)).toContain(
      `${names.other}: `,
    );
  });

  test("names the group and its models for a window of one group", () => {
    const group = { name: "Gemini Models.weekly" };
    const said = paceText(reason({ window: group.name, some_models: true }), [
      week(group),
    ]);
    expect(said).toMatch(/^\S+ \(Gemini\): /);
    expect(said).toContain(words.onTheseModels);
    for (const code of [
      "no_room",
      "reserve_reached",
      "new_worker_room",
      "high_risk_margin",
    ] as const) {
      const said = (some: Partial<Common_UsagePaceReason>) =>
        paceText(reason({ reason: code, ...some }), [week()]);
      expect(said({ some_models: true })).toContain(words.onTheseModels);
      expect(said({ some_models: true })).not.toContain(` ${words.here} `);
      expect(said({})).toContain(` ${words.here} `);
    }
  });

  test.each(["reserve_reached", "new_worker_room"] as const)(
    "a spent window says there is no room instead of announcing a reserve (%s)",
    (code) => {
      expect(
        paceText(reason({ reason: code, used_percent: 100 }), [week()]),
      ).toBe(
        words.no_room(
          strings.usage.limits.classes.week,
          strings.quota.left(0),
          words.until(at),
          words.here,
        ),
      );
    },
  );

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
