// What the views say about a result (docs/contracts/usage.md 2.2 to 2.5, 3.4,
// 3.6, 6.5): an unknown value is named and never drawn as a number.
import { describe, expect, test } from "vitest";
import type {
  Common_UsageLimitShare,
  Common_UsageLimitWindow,
} from "../ipc/wire.generated";
import { catalogs, strings } from "../strings";
import {
  classWindow,
  coverageTexts,
  detailOf,
  missingLaunches,
  nameCut,
  priceShort,
  priceText,
  rateTexts,
  readingText,
  rowWindow,
  shareText,
  sharedStarts,
  windowName,
  windowView,
  type Reading,
} from "./texts";
import type { LimitsAccount, Rate } from "./usage-source";

const limits = strings.usage.limits;
const spend = strings.usage.spend;
const at = "2026-12-12T05:00:00.000Z";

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

describe("a limit window", () => {
  test("draws the vendor's percent with its end", () => {
    expect(windowView(window())).toEqual({
      percent: 40,
      note: null,
      end: limits.resets(at),
    });
    expect(windowView(window({ ends_by: "length" })).end).toBe(
      limits.notLater(at),
    );
    expect(windowView(window({ reached: true })).note).toBe(limits.reached);
  });

  test("gives no percent once it is past", () => {
    expect(windowView(window({ state: "reset" }))).toEqual({
      percent: null,
      note: limits.wasReset(at),
      end: null,
    });
    expect(windowView(window({ state: "ended" })).note).toBe(limits.ended(at));
  });

  test("gives no percent where the vendor has none", () => {
    const quota = window({
      name: "quota",
      class: "other",
      used_percent: null,
      reached: true,
      resets_at: null,
      ends_at: null,
      ends_by: "none",
    });
    expect(windowView(quota)).toEqual({
      percent: null,
      note: limits.quotaReached,
      end: limits.resetUnknown,
    });
    expect(windowView({ ...quota, reached: false })).toEqual({
      percent: null,
      note: limits.noPercent,
      end: null,
    });
  });

  test("a column shows the most used one of its class, a spent one first", () => {
    const low = window({ name: "low", used_percent: 10 });
    const high = window({ name: "high", used_percent: 90 });
    const spent = window({ name: "spent", used_percent: null, reached: true });
    const past = window({ name: "past", used_percent: 99, state: "reset" });
    expect(classWindow(reading([low, past, high]), "five_hour")?.name).toBe(
      "high",
    );
    expect(classWindow(reading([high, spent]), "five_hour")?.name).toBe(
      "spent",
    );
    expect(classWindow(reading([low]), "week")).toBeNull();
    expect(
      classWindow({ state: "none", why: "no_reading" }, "week"),
    ).toBeNull();
  });

  test("a row shows the core's headline", () => {
    const first = window({ name: "a" });
    const second = window({ name: "b" });
    expect(rowWindow(reading([first, second], "b"))?.name).toBe("b");
    expect(rowWindow(reading([first, second]))?.name).toBe("a");
  });

  test("two windows of one class are told apart in words", () => {
    const week = window({ name: "seven_day", class: "week" });
    const own = window({ name: "seven_day_scoped.1", class: "week" });
    expect(windowName(week, [week])).toBe(limits.classes.week);
    expect(windowName(own, [week, own])).toContain(limits.separateLimit(null));
  });

  test("no window shows the client's inner name, and no two read alike", () => {
    const week = (name: string, model?: string) =>
      window({
        name,
        class: "week",
        window_minutes: 10_080,
        ...(model === undefined ? {} : { model }),
      });
    const other = (name: string, window_minutes: number | null) =>
      window({ name, class: "other", window_minutes });
    const beside = [week("seven_day"), week("seven_day_scoped.1", "Opus")];
    const accounts = [
      beside,
      [week("seven_day"), week("seven_day_scoped.1")],
      [
        week("seven_day"),
        week("seven_day_scoped.1"),
        week("seven_day_scoped.2"),
        week("seven_day_scoped.3", "Opus"),
      ],
      [week("codex.secondary"), week("codex_mini.secondary")],
      [other("codex.primary", 1_440), other("codex.secondary", 43_200)],
      [other("codex.primary", null), other("codex_mini.primary", null)],
    ];
    for (const windows of accounts) {
      const names = windows.map((item) => windowName(item, windows));
      expect(new Set(names).size).toBe(windows.length);
      for (const name of names) expect(name).not.toMatch(/_|codex|primary/);
    }
    expect(beside.map((item) => windowName(item, beside))).toEqual([
      `${limits.classes.week} (${limits.mainLimit})`,
      `${limits.classes.week} (Opus)`,
    ]);
  });

  test("the week of the connected apps has words of its own", () => {
    const week = window({ name: "seven_day", class: "week" });
    const apps = window({ name: "seven_day_oauth_apps", class: "week" });
    expect(windowName(apps, [week, apps])).toBe(
      `${limits.classes.week} (${limits.connectedApps})`,
    );
    expect(windowName(apps, [apps])).toBe(
      `${limits.classes.week} (${limits.connectedApps})`,
    );
  });

  test("limits of unknown length are numbered, a single one is not", () => {
    const other = (name: string, model?: string) =>
      window({
        name,
        class: "other",
        window_minutes: null,
        ...(model === undefined ? {} : { model }),
      });
    const names = (...windows: Common_UsageLimitWindow[]) =>
      windows.map((item) => windowName(item, windows));
    const [one, two] = [other("codex.primary"), other("codex_mini.primary")];
    expect(names(one, two)).toEqual([
      limits.otherLimit(1),
      limits.otherLimit(2),
    ]);
    expect(names(one)).toEqual([limits.names.other]);
    expect(names(one, other("codex_opus.primary", "Opus"))).toEqual([
      limits.names.other,
      `${limits.names.other} (Opus)`,
    ]);
    const said = ({ usage }: typeof catalogs.en) => [
      usage.limits.names.other,
      usage.limits.otherLimit(1),
    ];
    expect(said(catalogs.ru)).toEqual(["Другой лимит", "Другой лимит 1"]);
    expect(said(catalogs.en)).toEqual(["Other limit", "Other limit 1"]);
  });
});

describe("a ceiling and a share", () => {
  const share = (
    fields: Partial<Common_UsageLimitShare>,
    gate: Partial<Common_UsageLimitShare["gate"]> = {},
  ): Common_UsageLimitShare => ({
    limit_percent: 50,
    basis: "observed",
    inferred_end: false,
    ...fields,
    gate: {
      state: "under",
      percent: null,
      window: null,
      resets_at: null,
      ...gate,
    },
  });
  const account = (
    client: LimitsAccount["client"],
    state: Reading,
  ): LimitsAccount => ({
    account_id: "one",
    client,
    label: "one",
    kind: "subscription",
    is_default: false,
    sign_in: "signed_in",
    reading: state,
    projects: [],
  });
  const codex = account("codex", reading([window()]));
  const qwen = account("qwen_code", reading([window({ name: "quota" })]));

  test("name the percent only when it was observed or reached", () => {
    const now = strings.percentOf(34);
    expect(shareText("share", share({}, { percent: 34 }), codex)).toBe(
      limits.share(strings.percentOf(50), limits.counted(now)),
    );
    expect(
      shareText(
        "share",
        share({ limit_percent: null }, { percent: 34 }),
        codex,
      ),
    ).toBeNull();
    expect(
      shareText("share", share({ basis: "reached" }, { percent: 34 }), codex),
    ).toBe(limits.share(strings.percentOf(50), limits.counted(now)));
  });

  test("a project's limit is used up at the limit, not with the account's window", () => {
    for (const basis of ["observed", "reached"] as const)
      expect(
        shareText(
          "share",
          share({ basis }, { state: "at", percent: 60 }),
          codex,
        ),
      ).toBe(
        limits.shareReached(
          strings.percentOf(50),
          limits.counted(strings.percentOf(60)),
        ),
      );
  });

  test("a share of windows that were reset has its limit's percent alone, named so", () => {
    const said = shareText(
      "share",
      share({ basis: "no_current_window" }, { percent: 0 }),
      codex,
    );
    expect(said).toBe(limits.share(strings.percentOf(50), limits.shareReset));
  });

  test("a gate that holds says until when, and whether that is inferred", () => {
    const gate = { state: "at" as const, percent: 60, resets_at: at };
    expect(shareText("ceiling", share({}, gate), codex)).toContain(
      limits.until(at),
    );
    expect(
      shareText("ceiling", share({ inferred_end: true }, gate), codex),
    ).toContain(limits.notLater(at));
    expect(
      shareText("ceiling", share({}, { ...gate, resets_at: null }), codex),
    ).toBe(
      limits.ceiling(strings.percentOf(50), limits.now(strings.percentOf(60))),
    );
  });

  test("zero and Qwen Code's quota have their own words", () => {
    const zero = share({ basis: "zero_limit", limit_percent: 0 });
    expect(shareText("ceiling", zero, codex)).toBe(limits.ceilingZero);
    expect(shareText("share", zero, codex)).toBe(limits.shareZero);
    expect(
      shareText("ceiling", share({ basis: "reached" }, { state: "at" }), qwen),
    ).toBe(limits.ceiling(strings.percentOf(50), limits.quotaReachedCeiling));
    expect(shareText("share", share({ basis: "unknown" }), qwen)).toBe(
      limits.share(strings.percentOf(50), limits.qwenShare),
    );
    expect(shareText("share", share({ basis: "unknown" }), codex)).toBe(
      limits.share(strings.percentOf(50), limits.unknown),
    );
    expect(
      shareText(
        "share",
        share({ basis: "unknown", limit_percent: null }),
        codex,
      ),
    ).toBeNull();
  });
});

describe("the equivalent", () => {
  const tokens = {
    input_tokens: 10,
    cache_write_tokens: 20,
    cache_read_tokens: 30,
    output_tokens: 40,
    reasoning_tokens: 5,
  };
  const row = (
    state: "priced" | "partial" | "none",
    lower_bound = false,
    unpriced_tokens = 0,
  ) => ({
    tokens,
    equivalent: {
      state,
      amount_micros: 660_000,
      currency: "USD" as const,
      unpriced_tokens,
      lower_bound,
    },
  });
  const amount = strings.money(660_000);

  test("takes the form of its state", () => {
    expect(priceText(row("priced"))).toBe(spend.priced(amount));
    expect(priceText(row("priced", true))).toBe(spend.pricedFrom(amount));
    // Of all four kinds, cache reads included.
    expect(priceText(row("partial", false, 25))).toBe(
      spend.partial(amount, strings.portion(25, 100)),
    );
    expect(priceText(row("none"))).toBe(spend.unpriced);
    expect(priceText(row("none"))).not.toMatch(/\d/);
  });

  test("keeps its form in a phone's row", () => {
    const { short } = spend;
    expect(priceShort(row("priced"))).toBe(short.priced(amount));
    expect(priceShort(row("priced", true))).toBe(short.pricedFrom(amount));
    expect(priceShort(row("partial", false, 25))).toBe(short.partial(amount));
    expect(priceShort(row("none"))).toBe(spend.unpriced);
  });

  test("gives a partial compact price the same wording as a lower bound", () => {
    expect(priceShort(row("partial", false, 25))).toBe(
      spend.short.pricedFrom(amount),
    );
  });

  test("a long amount is short and never rounded up", () => {
    const usd = (value: number) => strings.moneyShort(value * 1_000_000);
    expect(usd(999.5)).toBe(strings.money(999_500_000));
    expect(usd(1_239)).toBe(usd(1_230));
    expect(usd(1_239)).not.toBe(usd(1_240));
    expect(usd(5_559_999)).toBe(usd(5_550_000));
    expect(usd(5_559_999).length).toBeLessThanOrEqual("5,55 млн $".length);
  });

  test("names each price behind it once, by site and date", () => {
    const rate = (id: string, from: string): Rate => ({
      id,
      client: "claude_code",
      model: id,
      from,
      currency: "USD",
      source: "https://prices.example.com/models",
      read_on: from,
      evidence: "",
      lower_bound: false,
      micros_per_mtok: { input: 1, cache_write: 1, cache_read: 1, output: 1 },
    });
    const rates = [
      rate("a", "2026-12-01"),
      rate("b", "2026-12-01"),
      rate("c", "2026-11-18"),
    ];
    expect(rateTexts(["a", "b"], rates)).toEqual([
      spend.rate("prices.example.com", strings.calendarDay("2026-12-01")),
    ]);
    expect(rateTexts(["a", "c"], rates)).toHaveLength(2);
  });
});

describe("a name in a phone's row", () => {
  /** The characters a row with this much room shows, its last one being «…». */
  const shown = (names: readonly string[], room: number) => {
    const starts = sharedStarts(names);
    return names.map((name) => {
      const cut = nameCut(name, starts.get(name) ?? 0, room);
      const text = (cut > 0 ? "…" : "") + name.slice(cut);
      return text.length > room ? `${text.slice(0, room - 1)}…` : text;
    });
  };

  test("starts at its beginning when that tells it from the others", () => {
    expect(shown(["Личный аккаунт", "Рабочий аккаунт"], 10)).toEqual([
      "Личный ак…",
      "Рабочий а…",
    ]);
    expect(shown(["claude-opus-5-5", "claude-opus-5-1"], 15)).toEqual([
      "claude-opus-5-5",
      "claude-opus-5-1",
    ]);
  });

  test("gives up the start it shares, from a word on", () => {
    const models = ["01", "02", "10"].map(
      (number) => `internal-router/model-${number}-long-context-preview`,
    );
    expect(shown(models, 14)).toEqual([
      "…model-01-lon…",
      "…model-02-lon…",
      "…model-10-lon…",
    ]);
    // One name is the start of the other.
    expect(shown(["claude-sonnet-5", "claude-sonnet-5-5"], 13)).toEqual([
      "…sonnet-5",
      "…sonnet-5-5",
    ]);
  });

  test("stays different with no word to start from", () => {
    const start = "ж".repeat(30);
    const names = [`${start}1${start}`, `${start}2${start}`];
    expect(new Set(shown(names, 10)).size).toBe(2);
  });

  test("two rows of one name are not told apart by it", () => {
    expect(sharedStarts(["dev", "dev"]).get("dev")).toBe(0);
  });
});

test("opening a row asks for its breakdown within the scope", () => {
  const model = {
    kind: "model",
    client: "claude_code",
    model: "claude-opus-5-5",
  } as const;
  const filter = { client: "claude_code", model: "claude-opus-5-5" };
  expect(detailOf(model, null)).toEqual({ by: "project", filter });
  expect(detailOf(model, "p")).toEqual({
    by: "role",
    filter: { ...filter, project_id: "p" },
  });
  expect(detailOf({ kind: "no_account", client: "codex" }, null)).toEqual({
    by: "model",
    filter: { client: "codex", account_id: null },
  });
  expect(detailOf({ kind: "rest", rows: 3 }, null)).toBeNull();
});

test("coverage counts launches without usage and explains the supported ones", () => {
  const client = (
    name: "claude_code" | "codex",
    intake: "supported" | "not_built",
    launches: number,
    with_usage: number,
  ) => ({ client: name, intake, launches, with_usage });
  const coverage = {
    model_filter_ignored: false,
    clients: [
      client("claude_code", "supported", 5, 3),
      client("codex", "not_built", 2, 0),
    ],
  };
  expect(missingLaunches(coverage)).toBe(4);
  expect(coverageTexts(coverage)).toEqual({
    lines: [
      spend.withoutUsage("Claude Code", 2, 5),
      spend.notBuilt("Codex", 2),
    ],
    causes: true,
  });
  expect(
    coverageTexts({
      model_filter_ignored: false,
      clients: [client("codex", "not_built", 2, 0)],
    }).causes,
  ).toBe(false);
});

describe("an OpenCode account without windows", () => {
  const none = (why: Extract<Reading, { state: "none" }>["why"]): Reading => ({
    state: "none",
    why,
  });
  const empty: Reading = {
    state: "empty",
    source: "open_code2_console",
    read_at: at,
  };

  test("says which of its states it is in", () => {
    expect(readingText(none("no_reading"), "open_code2")).toEqual({
      text: limits.openCode.waiting,
      detail: null,
    });
    expect(readingText(none("opencode_no_windows"), "open_code2")).toEqual({
      text: limits.why.opencode_no_windows,
      detail: limits.openCode.noWindowsDetail,
    });
    expect(readingText(empty, "open_code2")).toEqual({
      text: limits.openCode.unread,
      detail: null,
    });
    const ru = catalogs.ru.usage.limits;
    expect([
      ru.openCode.waiting,
      ru.why.opencode_no_windows,
      ru.openCode.noWindowsDetail,
      ru.openCode.unread,
    ]).toEqual([
      "Лимиты появятся после запуска агента",
      "OpenCode не сообщает лимиты этого аккаунта.",
      "Так бывает, если оплата идёт с баланса, модель бесплатная или вход выполнен у другого провайдера.",
      "Не удалось прочитать лимиты OpenCode",
    ]);
    const en = catalogs.en.usage.limits;
    expect([
      en.openCode.waiting,
      en.why.opencode_no_windows,
      en.openCode.noWindowsDetail,
      en.openCode.unread,
    ]).toEqual([
      "Limits appear after an agent starts",
      "OpenCode reports no limits for this account.",
      "That happens when it is paid from a balance, the model is free, or the sign-in is with another provider.",
      "Could not read OpenCode's limits",
    ]);
  });

  test("another program's account just signed in keeps its own words", () => {
    for (const client of ["claude_code", "codex", "antigravity"] as const)
      expect(readingText(none("no_reading"), client), client).toEqual({
        text: limits.why.no_reading,
        detail: null,
      });
  });
});
