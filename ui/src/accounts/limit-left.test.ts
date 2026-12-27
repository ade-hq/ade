import { flush } from "solid-js";
import { afterEach, describe, expect, test } from "vitest";
import type {
  Common_Account,
  Common_AccountLimitWindow,
} from "../ipc/wire.generated";
import { language, setLanguage, type Language } from "../strings";
import {
  accountLimitLeft,
  hasAccountLimitDetail,
  previewLimitLeft,
} from "./limit-left";

const now = new Date(2026, 11, 27, 15, 8).getTime();
const reset = new Date(2026, 11, 31, 8).toISOString();
const window = (
  name: string,
  used_percent: number | null,
  options: Partial<Common_AccountLimitWindow> = {},
): Common_AccountLimitWindow => ({
  name,
  used_percent,
  resets_at: null,
  window_minutes: null,
  reached: false,
  ...options,
});

const subscriptionSignIn: Common_Account["sign_in"] = {
  state: "signed_in",
  source: "vendor_status",
  method: "claude.ai",
  identity: null,
  plan: null,
  expires_at: null,
  checked_at: null,
};

const account = (
  windows: Common_AccountLimitWindow[],
  options: Partial<Parameters<typeof accountLimitLeft>[0]> = {},
  time = now,
) => ({
  label: "Account B",
  client: "claude_code" as Common_Account["client"],
  kind: "subscription" as Common_Account["kind"],
  sign_in: subscriptionSignIn,
  limits: {
    source: "claude_usage_control" as const,
    verdict: "room" as const,
    read_at: new Date(time).toISOString(),
    windows,
  },
  ...options,
});

function useLanguage(chosen: Language) {
  setLanguage(chosen);
  flush();
}

const before = language();
afterEach(() => useLanguage(before));

describe("remaining quota in account choices", () => {
  test("puts the window with less quota left first, then the shorter window on ties", () => {
    const shortReset = new Date(2026, 11, 27, 15, 45).toISOString();
    const readings = [
      account([
        window("seven_day", 10),
        window("five_hour", 99, { resets_at: shortReset }),
      ]),
      account([window("five_hour", 40), window("seven_day", 70)]),
      account([window("seven_day", 10), window("five_hour", 10)]),
    ];
    const expectHints = (expected: readonly string[]) => {
      for (const [index, reading] of readings.entries()) {
        expect(accountLimitLeft(reading, "", now)).toBe(expected[index]);
      }
    };
    useLanguage("en");
    expectHints([
      "Left: 5 hours 1% (resets at\u00a015:45), week 90%",
      "Left: week 30%, 5 hours 60%",
      "Left: 5 hours 90%, week 90%",
    ]);
    useLanguage("ru");
    expectHints([
      "Осталось: 5 часов 1\u00a0% (сброс в\u00a015:45), неделя 90\u00a0%",
      "Осталось: неделя 30\u00a0%, 5 часов 60\u00a0%",
      "Осталось: 5 часов 90\u00a0%, неделя 90\u00a0%",
    ]);
  });

  test("reports the single known window and distinguishes one percent from a fraction", () => {
    useLanguage("en");
    expect(accountLimitLeft(account([window("seven_day", 99)]), "", now)).toBe(
      "Left: week 1%",
    );
    expect(
      accountLimitLeft(account([window("five_hour", 99.9)]), "", now),
    ).toBe("Left: 5 hours less than 1%");
  });

  test("reports an exhausted window with its reset when known", () => {
    useLanguage("en");
    const reading = account([
      window("five_hour", null, { reached: true, resets_at: reset }),
    ]);
    expect(accountLimitLeft(reading, "", now)).toBe(
      "Limit reached, resets Dec 31 at\u00a008:00",
    );
    expect(accountLimitLeft(account([window("seven_day", 100)]), "", now)).toBe(
      "Limit reached",
    );
    useLanguage("ru");
    expect(accountLimitLeft(reading, "", now)).toBe(
      "Лимит исчерпан, сброс 31 дек. в\u00a008:00",
    );
  });

  test("adds a reset at ten percent and uses the reset of the window that has little left", () => {
    useLanguage("en");
    const later = new Date(2027, 0, 2, 8).toISOString();
    const reading = account([
      window("seven_day", 89, { resets_at: later }),
      window("five_hour", 90, { resets_at: reset }),
    ]);
    expect(accountLimitLeft(reading, "", now)).toBe(
      "Left: 5 hours 10% (resets Dec 31 at\u00a008:00), week 11%",
    );
  });

  test("includes a reset when the displayed remainder rounds down to ten percent", () => {
    useLanguage("en");
    const reading = account([window("seven_day", 89.5, { resets_at: reset })]);
    expect(accountLimitLeft(reading, "", now)).toBe(
      "Left: week 10% (resets Dec 31 at\u00a008:00)",
    );
    expect(previewLimitLeft(reading, "", now)).toBe(
      "Now: Account B, 10% of the week left, resets Dec 31 at\u00a008:00",
    );
  });

  test("distinguishes missing data, an old reading and billing by key", () => {
    useLanguage("en");
    const saved = new Date(2026, 11, 27, 14, 7).getTime();
    expect(accountLimitLeft(account([], { limits: null }), "", now)).toBe(
      "Limit unknown",
    );
    expect(
      accountLimitLeft(account([window("five_hour", null)]), "", now),
    ).toBe("Limit unknown");
    expect(
      accountLimitLeft(account([window("five_hour", 40)], {}, saved), "", now),
    ).toBe("Left: 5 hours 60% · as of 14:07");
    expect(
      accountLimitLeft(
        account([window("five_hour", 100)], { kind: "api_key" }),
        "",
        now,
      ),
    ).toBe("Paid by API key");
  });

  test("names the date of a reading from another day", () => {
    const saved = new Date(2026, 11, 26, 14, 7).getTime();
    const reading = account([window("seven_day", 99)], {}, saved);
    useLanguage("en");
    expect(accountLimitLeft(reading, "", now)).toBe(
      "Left: week 1% · as of Dec 26, 14:07",
    );
    useLanguage("ru");
    expect(accountLimitLeft(reading, "", now)).toBe(
      "Осталось: неделя 1\u00a0% · на 26 дек., 14:07",
    );
  });

  test("dates only quota numbers and describes only known account details", () => {
    useLanguage("en");
    const saved = new Date(2026, 11, 27, 14, 7).getTime();
    const expired = window("five_hour", 100, {
      reached: true,
      resets_at: new Date(now - 1).toISOString(),
    });
    const resetReading = account([expired], {}, saved);
    const emptyReading = account([], {}, saved);
    const reached = account(
      [window("five_hour", null, { reached: true })],
      {},
      saved,
    );
    const modelReading = account(
      [window("seven_day_scoped.1", 57, { model: "Fable" })],
      {},
      saved,
    );
    expect(accountLimitLeft(resetReading, "", now)).toBe(
      "The limit has reset, waiting for new numbers",
    );
    expect(accountLimitLeft(emptyReading, "", now)).toBe("Limit unknown");
    expect(previewLimitLeft(emptyReading, "", now)).toBe(
      "Now: Account B, limit unknown",
    );
    expect(accountLimitLeft(reached, "", now)).toBe("Limit reached");
    expect(hasAccountLimitDetail(resetReading, "", now)).toBe(true);
    expect(hasAccountLimitDetail(emptyReading, "", now)).toBe(false);
    expect(hasAccountLimitDetail(modelReading, "", now)).toBe(false);
    expect(hasAccountLimitDetail(modelReading, "claude-fable-5-2", now)).toBe(
      true,
    );
  });

  test("reports billing by key when the stored subscription is signed in by key", () => {
    const reading = account([window("seven_day", 10)], {
      sign_in: { ...subscriptionSignIn, method: "api_key" },
    });
    const noReading = { ...reading, limits: null };
    useLanguage("en");
    expect(accountLimitLeft(reading, "", now)).toBe("Paid by API key");
    expect(hasAccountLimitDetail(noReading, "", now)).toBe(true);
    expect(previewLimitLeft(noReading, "", now)).toBe(
      "Now: Account B, paid by API key",
    );
    useLanguage("ru");
    expect(accountLimitLeft(reading, "", now)).toBe("Оплата по ключу");
  });

  test("shows the saved quota for prepaid accounts or an unknown limit", () => {
    useLanguage("en");
    expect(
      accountLimitLeft(
        account([window("seven_day", 10)], { kind: "prepaid" }),
        "",
        now,
      ),
    ).toBe("Left: week 90%");
    expect(
      accountLimitLeft(account([], { kind: "prepaid", limits: null }), "", now),
    ).toBe("Limit unknown");
  });

  test("drops the pre-reset usage, including when no current window remains", () => {
    useLanguage("en");
    const expired = window("five_hour", 100, {
      reached: true,
      resets_at: new Date(now - 1).toISOString(),
    });
    expect(
      accountLimitLeft(account([expired, window("seven_day", 10)]), "", now),
    ).toBe("Left: week 90%");
    expect(accountLimitLeft(account([expired]), "", now)).toBe(
      "The limit has reset, waiting for new numbers",
    );
  });

  test("shows the Fable window only for Fable", () => {
    useLanguage("en");
    const reading = account([
      window("seven_day", 10),
      window("seven_day_scoped.1", 57, { model: "Fable" }),
    ]);
    expect(accountLimitLeft(reading, "claude-fable-5-2", now)).toBe(
      "Left: week (Fable) 43%, week 90%",
    );
    expect(accountLimitLeft(reading, "fable", now)).toBe(
      "Left: week (Fable) 43%, week 90%",
    );
    expect(accountLimitLeft(reading, "claude-opus-5-6", now)).toBe(
      "Left: week 90%",
    );
    expect(accountLimitLeft(reading, "", now)).toBe("Left: week 90%");
  });

  test("shows both named Antigravity groups until the model selects one", () => {
    useLanguage("en");
    const reading = account(
      [
        window("Gemini Models.weekly", 20),
        window("Claude and GPT models.weekly", 80),
      ],
      { client: "antigravity" },
    );
    expect(accountLimitLeft(reading, "", now)).toBe(
      "Left: week (Claude and GPT) 20%, week (Gemini) 80%",
    );
    expect(accountLimitLeft(reading, "gemini-4-neon-high", now)).toBe(
      "Left: week (Gemini) 80%",
    );
    for (const model of ["claude-opus-5-6", "gpt-5.6"]) {
      expect(accountLimitLeft(reading, model, now)).toBe(
        "Left: week (Claude and GPT) 20%",
      );
    }
  });

  test("names the account and the amount of its weekly quota in the preview", () => {
    useLanguage("en");
    const reading = account([window("seven_day", 10)]);
    expect(previewLimitLeft(reading, "", now)).toBe(
      "Now: Account B, 90% of the week left",
    );
    useLanguage("ru");
    expect(previewLimitLeft(reading, "", now)).toBe(
      "Сейчас: Account B, осталось 90\u00a0% недели",
    );
  });

  test("continues the preview in lowercase while keeping API uppercase", () => {
    const readings = [
      account([window("seven_day", 10), window("five_hour", 40)]),
      account([], { limits: null }),
      account([window("seven_day", 100)]),
      account([], { kind: "api_key" }),
    ];
    const previews = () =>
      readings.map((reading) => previewLimitLeft(reading, "", now));
    useLanguage("en");
    expect(previews()).toEqual([
      "Now: Account B, left: 5 hours 60%, week 90%",
      "Now: Account B, limit unknown",
      "Now: Account B, limit reached",
      "Now: Account B, paid by API key",
    ]);
    useLanguage("ru");
    expect(previews()).toEqual([
      "Сейчас: Account B, осталось: 5 часов 60\u00a0%, неделя 90\u00a0%",
      "Сейчас: Account B, лимит неизвестен",
      "Сейчас: Account B, лимит исчерпан",
      "Сейчас: Account B, оплата по ключу",
    ]);
  });
});
