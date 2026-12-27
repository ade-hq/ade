// ADE-549: «Лимиты агента» on the page of a project with one agent. Claude's
// status line names its windows and leaves out their length, a reading can be
// days old, and Antigravity has two weeks for different models. The core is the
// bridge of `control-core.ts`: no real core, client or account.
import { expect, test, type Page } from "@playwright/test";
import type {
  Common_Account,
  Common_AccountLimitReading,
  Common_AccountLimitWindow,
} from "../src/ipc/wire.generated";
import { shot } from "./support/core-build";
import {
  accounts,
  addControlCore,
  mainAccount,
  singleId,
} from "./support/control-core";

const now = new Date("2026-12-24T10:00:00.000Z");

const labels = {
  ru: {
    names: ["5 ч", "неделя", "Лимит расходов"],
    groups: ["неделя (Gemini)", "неделя (Claude и GPT)"],
    reset: "лимит сброшен 21 дек., 17:00, новых данных нет",
    read: "Прочитано 21 дек., 14:05",
    today: "Прочитано 09:40",
    lengths: ["5 ч", "неделя", "месяц", "Лимит расходов"],
    ended: [
      "лимит сброшен не позже 14 дек., 19:05, новых данных нет",
      "лимит сброшен не позже 21 дек., 14:05, новых данных нет",
    ],
  },
  en: {
    names: ["5h", "week", "Spend limit"],
    groups: ["week (Gemini)", "week (Claude and GPT)"],
    reset: "limit reset Dec 21, 17:00, no new data",
    read: "Read Dec 21, 14:05",
    today: "Read at 09:40",
    lengths: ["5h", "week", "month", "Spend limit"],
    ended: [
      "limit reset by Dec 14, 19:05, no new data",
      "limit reset by Dec 21, 14:05, no new data",
    ],
  },
} as const;

const limitWindow = (
  name: string,
  used_percent: number,
  resets_at: string | null,
  window_minutes: number | null = null,
): Common_AccountLimitWindow => ({
  name,
  used_percent,
  resets_at,
  window_minutes,
  reached: false,
});

/** The last report of a session that ended three days ago. */
const statusLine: Common_AccountLimitReading = {
  source: "claude_statusline",
  read_at: "2026-12-21T14:05:00.000Z",
  verdict: "room",
  windows: [
    limitWindow("five_hour", 64, "2026-12-21T17:00:00.000Z"),
    limitWindow("seven_day", 41, "2026-12-26T09:00:00.000Z"),
    limitWindow("spend_limit", 12, null),
  ],
};

const twoWeeks: Common_AccountLimitReading = {
  source: "agy_usage",
  read_at: "2026-12-24T09:40:00.000Z",
  verdict: "room",
  windows: ["Gemini Models.weekly", "Claude and GPT models.weekly"].map(
    (name, index) =>
      limitWindow(name, 99 - 79 * index, "2026-12-26T09:00:00.000Z", 10_080),
  ),
};

/**
 * Ten days old and without a reset time. The first length follows from the
 * name, the next two are given, and a spend limit has none.
 */
const lengthsAlone: Common_AccountLimitReading = {
  source: "claude_statusline",
  read_at: "2026-12-14T14:05:00.000Z",
  verdict: "full",
  windows: [
    { ...limitWindow("five_hour", 100, null), reached: true },
    limitWindow("seven_day", 83, null, 10_080),
    limitWindow("month", 41, null, 43_200),
    limitWindow("spend_limit", 12, null),
  ],
};

async function open(
  page: Page,
  language: keyof typeof labels,
  reading: Common_AccountLimitReading,
  client: Common_Account["client"],
) {
  await page.clock.setFixedTime(now);
  await page.addInitScript(
    (value) => localStorage.setItem("ade.ui.language.v1", value),
    language,
  );
  await addControlCore(page, {
    available: true,
    approvals: [],
    sessions: [],
    consents: [],
    accounts: accounts.map((item) =>
      item.id === mainAccount ? { ...item, client } : item,
    ),
    limits: { [mainAccount]: reading },
  });
  await page.goto(`/?project=${singleId}`);
  const card = page.locator(".ov-agent-limits");
  await expect(card).toBeVisible();
  return card;
}

for (const [language, width] of [
  ["ru", 390],
  ["ru", 1440],
  ["en", 390],
] as const)
  test.describe(`the limits of one agent, ${language}-${String(width)}`, () => {
    test.use({
      viewport: { width, height: width === 390 ? 844 : 900 },
      timezoneId: "UTC",
    });
    const text = labels[language];
    const frame = async (page: Page, path: string) => {
      await page.locator(".ov-agent-limits").scrollIntoViewIfNeeded();
      await page.evaluate(() => document.fonts.ready.then(() => undefined));
      expect(
        await page.evaluate(() => document.documentElement.scrollWidth),
      ).toBeLessThanOrEqual(width);
      await shot(page, { path, animations: "disabled" });
    };

    test("the windows have words, and an old reading its time", async ({
      page,
    }, info) => {
      const card = await open(page, language, statusLine, "claude_code");
      await expect(card.locator(".ov-limit-window-name")).toHaveText([
        ...text.names,
      ]);
      const [short, week] = [0, 1].map((n) =>
        card.locator(".ov-agent-window").nth(n),
      );
      await expect(short!.locator(".ov-limit-note")).toHaveText(text.reset);
      await expect(short!).not.toContainText(/64|\b36\s*%/);
      await expect(week!.locator(".ov-limit-value")).toContainText("59");
      await expect(card.locator(".ov-agent-read")).toHaveText(text.read);
      await frame(
        page,
        info.outputPath(`ade-549-old-${language}-${String(width)}.png`),
      );
    });

    test("a window without a reset time ends by its length", async ({
      page,
    }, info) => {
      const card = await open(page, language, lengthsAlone, "claude_code");
      await expect(card.locator(".ov-limit-window-name")).toHaveText([
        ...text.lengths,
      ]);
      // Only the two that have ended have words, and their numbers are gone.
      await expect(card.locator(".ov-limit-note")).toHaveText([...text.ended]);
      await expect(card).not.toContainText(/100|\b0\s*%/);
      await expect(card).not.toContainText(/83|\b17\s*%/);
      const windows = card.locator(".ov-agent-window");
      for (const [n, percent] of [
        [2, "59"],
        [3, "88"],
      ] as const)
        await expect(windows.nth(n).locator(".ov-limit-value")).toContainText(
          percent,
        );
      await frame(
        page,
        info.outputPath(`ade-549-ended-${language}-${String(width)}.png`),
      );
    });

    test("two weeks say whose they are", async ({ page }, info) => {
      const card = await open(page, language, twoWeeks, "antigravity");
      await expect(card.locator(".ov-limit-window-name")).toHaveText([
        ...text.groups,
      ]);
      await expect(card.locator(".ov-agent-read")).toHaveText(text.today);
      await frame(
        page,
        info.outputPath(`ade-549-groups-${language}-${String(width)}.png`),
      );
    });
  });
