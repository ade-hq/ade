// ADE-881 frames for the PM, never merged.
import { expect, test, type Page, type TestInfo } from "@playwright/test";
import type {
  Common_Terminal,
  Common_usage_limits_result,
} from "../src/ipc/wire.generated";
import {
  accounts,
  addControlCore,
  ago,
  ahead,
  mainAccount,
  nightAccount,
  roles,
  teamId,
  terminals,
  type ControlSetup,
} from "./support/control-core";
import { shot } from "./support/core-build";

type Account = Common_usage_limits_result["accounts"][number];
const long =
  "Claude Max основной аккаунт команды разработки для длинных ночных задач недели 1";

function windows(session: number, week: number, fable: number) {
  const one = (name: string, percent: number, minutes: number) => ({
    name,
    used_percent: percent,
    reached: percent === 100,
    resets_at: ahead(minutes),
    window_minutes: name === "five_hour" ? 300 : 10_080,
  });
  return [
    one("five_hour", session, 90),
    one("seven_day", week, 4_000),
    { ...one("seven_day_scoped.1", fable, 5_000), model: "Fable" },
  ];
}

const limitsOf = (id: string, label: string, week: number): Account => ({
  account_id: id,
  client: "claude_code",
  label,
  kind: "subscription",
  is_default: false,
  sign_in: "signed_in",
  reading: {
    state: "fresh",
    source: "claude_usage_control",
    read_at: ago(2),
    completeness: "complete",
    headline: "seven_day",
    windows: windows(12, week, 100).map((window) => ({
      ...window,
      class: window.name === "five_hour" ? "five_hour" : "week",
      ends_at: window.resets_at,
      ends_by: "reset",
      state: "current",
    })),
  },
  projects: [{ project_id: teamId, name: "payments", relations: ["bound"] }],
});

const agent = (limit_models?: string[]): Common_Terminal => {
  const base = terminals[0]!;
  return {
    ...base,
    accounts: [
      { client: "claude_code", account_id: mainAccount, resolved_by: "role" },
    ],
    agent: {
      ...base.agent!,
      model: "claude-fable-5-2",
      state: "running",
      notes: [],
      session: { ...base.agent!.session, verification: "verified" },
    },
    ...(limit_models ? { limit_models } : {}),
  };
};

async function open(page: Page, url: string, setup: Partial<ControlSetup>) {
  await page.addInitScript(() =>
    localStorage.setItem("ade.ui.language.v1", "ru"),
  );
  await addControlCore(page, {
    available: true,
    approvals: [],
    sessions: [],
    consents: [],
    terminals: [agent()],
    roles,
    dialogueRead: {
      state: "unavailable",
      client: "claude_code",
      reason: "session_pending",
    },
    usageLimits: {
      as_of: ago(0),
      fresh_ms: 600_000,
      next_change_at: null,
      accounts: [
        limitsOf(mainAccount, long, 30),
        limitsOf(nightAccount, "Claude, ночной", 100),
      ],
    },
    ...setup,
  });
  await page.goto(url);
}

async function frame(page: Page, info: TestInfo, name: string) {
  await page.evaluate(() => document.fonts.ready.then(() => undefined));
  const width = String(page.viewportSize()!.width);
  await shot(page, {
    path: info.outputPath(`881-${name}-ru-${width}.png`),
    animations: "disabled",
  });
  const wide = await page.evaluate(
    () =>
      document.documentElement.scrollWidth -
      document.documentElement.clientWidth,
  );
  expect(wide).toBe(0);
}

for (const [width, height] of [
  [390, 844],
  [800, 600],
  [1440, 900],
] as const)
  test.describe(`frames 881 ${String(width)}`, () => {
    test.use({ viewport: { width, height } });

    test("the limits page", async ({ page }, info) => {
      await open(page, "/?section=limits", {});
      const row = page.locator(`[data-account="${mainAccount}"]`).first();
      await expect(row).toContainText("Fable исчерпан");
      const full = page.locator(`[data-account="${nightAccount}"]`).first();
      await expect(full).toBeVisible();
      await expect(full).not.toContainText("Fable исчерпан");
      await frame(page, info, "limits");
    });

    test("the project's card", async ({ page }, info) => {
      await open(page, `/?project=${teamId}`, {});
      const card = page.getByRole("region", {
        name: "Лимиты проекта",
        exact: true,
      });
      await expect(card).toContainText("Fable исчерпан");
      await card.scrollIntoViewIfNeeded();
      await frame(page, info, "project");
    });

    test("a header on Fable", async ({ page }, info) => {
      const item = agent(["Fable"]);
      await open(
        page,
        `/?project=${teamId}&tab=terminals&terminal=${item.id}`,
        {
          terminals: [item],
          accounts: accounts.map((one) =>
            one.id === mainAccount ? { ...one, label: long } : one,
          ),
          limits: {
            [mainAccount]: {
              source: "claude_usage_control",
              read_at: ago(2),
              verdict: "full",
              windows: windows(12, 30, 95),
            },
          },
        },
      );
      const header = page.locator(".project-terminals .role-tab-header");
      await expect(header).toBeVisible();
      const more = page.locator(".role-details").getByRole("button").first();
      if (await more.isVisible()) await more.click();
      await expect(header.locator(".role-tab-facts")).toContainText(
        /Fable 95\s?%/,
      );
      await frame(page, info, "header");
    });
  });
