// «Лимиты проекта» as chosen in ADE-201 and brought in by ADE-206: the
// account nearest a stop comes first, a ring's colour follows the PM's
// thresholds (70 % and 90 %, or spent), and the time left to a reset is short
// and never breaks across lines.
import { describe, expect, test } from "vitest";
import { demoLedgerOf } from "../data/demo-usage-fixtures";
import type { Common_UsageLimitWindow } from "../ipc/wire.generated";
import { strings } from "../strings";
import type { Reading } from "../usage/texts";
import type { LimitsAccount } from "../usage/usage-source";
import {
  accountWindows,
  pressure,
  ringLevel,
  ringLine,
  untilReset,
  windowRing,
  worstFirst,
} from "./limit-rings";

const at = "2026-12-14T12:00:00.000Z";
const now = Date.parse(at);
const minute = 60_000;

const window = (
  fields: Partial<Common_UsageLimitWindow> = {},
): Common_UsageLimitWindow => ({
  name: "primary",
  class: "five_hour",
  used_percent: 40,
  reached: false,
  resets_at: at,
  window_minutes: 300,
  state: "current",
  ends_at: at,
  ends_by: "reset",
  ...fields,
});

const reading = (
  windows: Common_UsageLimitWindow[],
  headline: string | null = null,
): Reading => ({
  state: "fresh",
  source: "codex_app_server",
  read_at: at,
  completeness: "complete",
  headline,
  windows,
});

const account = (id: string, state: Reading): LimitsAccount => ({
  account_id: id,
  client: "codex",
  label: id,
  kind: "subscription",
  is_default: false,
  sign_in: "signed_in",
  reading: state,
  projects: [],
});

const fiveHour = (percent: number | null, fields = {}) =>
  window({
    name: "primary",
    class: "five_hour",
    used_percent: percent,
    ...fields,
  });
const week = (percent: number | null, fields = {}) =>
  window({
    name: "secondary",
    class: "week",
    used_percent: percent,
    window_minutes: 10_080,
    ...fields,
  });

describe("the order of the accounts", () => {
  test("the most used current window comes first", () => {
    const calm = account("calm", reading([fiveHour(18), week(41)]));
    const busy = account("busy", reading([fiveHour(62), week(70)]));
    expect(worstFirst([calm, busy]).map((item) => item.account_id)).toEqual([
      "busy",
      "calm",
    ]);
  });

  test("a spent window comes before any percent", () => {
    const high = account("high", reading([fiveHour(99)]));
    const spent = account("spent", reading([week(null, { reached: true })]));
    expect(worstFirst([high, spent]).map((item) => item.account_id)).toEqual([
      "spent",
      "high",
    ]);
  });

  test("a window that was reset or ended does not count", () => {
    const stale = account("stale", reading([fiveHour(95, { state: "reset" })]));
    const live = account("live", reading([fiveHour(10)]));
    expect(pressure(stale)).toBe(-1);
    expect(worstFirst([stale, live]).map((item) => item.account_id)).toEqual([
      "live",
      "stale",
    ]);
  });

  test("accounts at the same level, or with nothing read, keep their order", () => {
    const first = account("first", reading([fiveHour(50)]));
    const second = account("second", reading([week(50)]));
    const empty = account("empty", { state: "none", why: "signed_out" });
    const unknown = account("unknown", reading([fiveHour(null)]));
    expect(
      worstFirst([empty, first, unknown, second]).map(
        (item) => item.account_id,
      ),
    ).toEqual(["first", "second", "empty", "unknown"]);
  });

  test("a row shows the 5 h and week windows, else the headline", () => {
    expect(accountWindows(reading([week(3), fiveHour(5)]))).toEqual([
      fiveHour(5),
      week(3),
    ]);
    const month = window({ name: "month", class: "other", used_percent: 7 });
    expect(accountWindows(reading([month], "month"))).toEqual([month]);
    expect(accountWindows({ state: "none", why: "signed_out" })).toEqual([]);
  });
});

describe("a ring's level", () => {
  test("green under 70 %, amber from 70 %, red from 90 %", () => {
    expect(ringLevel(false, 0)).toBe("calm");
    expect(ringLevel(false, 69)).toBe("calm");
    expect(ringLevel(false, 70)).toBe("warn");
    expect(ringLevel(false, 89)).toBe("warn");
    expect(ringLevel(false, 90)).toBe("danger");
    expect(ringLevel(false, 100)).toBe("danger");
  });

  test("red once spent, whatever the percent says", () => {
    expect(ringLevel(true, 12)).toBe("danger");
    expect(ringLevel(true, null)).toBe("danger");
  });

  test("no level without a percent", () => {
    expect(ringLevel(false, null)).toBe("none");
  });
});

describe("the time left to a reset", () => {
  const after = (minutes: number) =>
    untilReset(new Date(now + minutes * minute).toISOString(), now, "ru-RU");

  test("minutes, hours and minutes, days and hours, days", () => {
    expect(after(25)).toBe("25 мин");
    expect(after(170)).toBe("2 ч 50 мин");
    expect(after(52 * 60)).toBe("2 дн. 4 ч");
    expect(after(5 * 24 * 60)).toBe("5 дн.");
  });

  test("a few minutes over the hour, or no hours over the day, are left out", () => {
    expect(after(123)).toBe("2 ч");
    expect(after(48 * 60 + 20)).toBe("2 дн.");
  });

  test("hours never round up to a whole day of their own", () => {
    // 1 day 23 h 50 min is «2 дн.», not «1 дн. 24 ч».
    expect(after(24 * 60 + 23 * 60 + 50)).toBe("2 дн.");
  });

  test("beyond three days the nearest whole day", () => {
    expect(after(3 * 24 * 60 + 20 * 60)).toBe("4 дн.");
  });

  test("one line: no breaking space anywhere", () => {
    for (const minutes of [1, 59, 61, 170, 1439, 1441, 4000, 20_000])
      expect(after(minutes)).not.toMatch(/[ \t\n\r  ]/);
  });

  test("nothing once the time has come, or when it cannot be read", () => {
    expect(after(0)).toBeNull();
    expect(after(-30)).toBeNull();
    expect(untilReset("not a time", now, "ru-RU")).toBeNull();
  });
});

describe("the line under a ring", () => {
  const limits = strings.usage.limits;
  const later = new Date(now + 31 * 60 * minute).toISOString();

  test("a spent window says «исчерпан» with its reset, not a bare countdown", () => {
    // «Гранит» draws on codex-5, whose week is spent and resets in 31 h.
    const codex5 = demoLedgerOf("demo").accounts.find(
      (item) => item.label === "codex-5",
    );
    const rings = codex5 ? accountWindows(codex5.reading) : [];
    const spent = rings.find((item) => item.reached);
    if (!spent?.ends_at) throw new Error("codex-5 has no spent week");
    expect(ringLine(windowRing(spent, rings), Date.now())).toEqual({
      kind: "words",
      text: strings.usage.list([limits.reached, limits.resets(spent.ends_at)]),
    });
  });

  test.each([
    ["reset", limits.wasReset(at)],
    ["ended", limits.ended(at)],
  ] as const)("a spent window that %s has no current quota", (state, note) => {
    const old = fiveHour(100, { reached: true, state });
    const ring = windowRing(old, [old]);
    expect(ring).toMatchObject({
      percent: null,
      reached: false,
      resetsAt: null,
      note,
      end: null,
    });
    expect(ringLevel(ring.reached, ring.percent)).toBe("none");
  });

  test("a window that can still be used shows the time left alone", () => {
    const usable = fiveHour(96, { resets_at: later, ends_at: later });
    expect(ringLine(windowRing(usable, [usable]), now)).toEqual({
      kind: "left",
      text: untilReset(later, now),
    });
  });

  test("a note keeps a known reset beside it, even with no percent", () => {
    const quota = week(null, {
      reached: true,
      resets_at: later,
      ends_at: later,
    });
    expect(ringLine(windowRing(quota, [quota]), now)).toEqual({
      kind: "words",
      text: strings.usage.list([limits.quotaReached, limits.resets(later)]),
    });
  });
});
