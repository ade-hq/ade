// ADE-715: the core moved an agent by itself from an account at its limit. «Лимиты проекта» on
// «Обзор» says where the work goes on until that limit resets (accounts.md 5.2). The core is the
// bridge of `control-core.ts`: no real core, client or account.
import { expect, test } from "@playwright/test";
import type {
  Common_Account,
  Common_Terminal,
  Common_usage_limits_result,
} from "../src/ipc/wire.generated";
import {
  accounts,
  addControlCore,
  agentRole,
  agentTerminal,
  ago,
  ahead,
  mainAccount,
  nightAccount,
  singleId,
  teamId,
  terminals,
} from "./support/control-core";
import { shot } from "./support/core-build";

const labels = {
  ru: {
    title: "Лимиты проекта",
    moved:
      "Разработчик 2: лимит на «Claude, основной» исчерпан, работа продолжается на «Claude, ночной»",
  },
  en: {
    title: "Project limits",
    moved:
      "Разработчик 2: the limit of “Claude, основной” is used up, work goes on with “Claude, ночной”",
  },
} as const;

/** A worker on the second account, with the reset of the limit it left there. */
function worker(n: number, title: string, resets_at?: string): Common_Terminal {
  const source = structuredClone(terminals[0]!);
  return {
    ...source,
    id: `01a254bc-f780-7002-8002-5eed0000010${String(n)}`,
    title,
    position: n,
    accounts: [
      {
        client: "claude_code",
        account_id: nightAccount,
        resolved_by: "role",
      },
    ],
    agent: {
      ...source.agent!,
      role_id: `01a254bc-f780-7003-8003-5eed0000010${String(n)}`,
      state: "running",
      session: { ...source.agent!.session, verification: "verified" },
    },
    ...(resets_at
      ? { limit_move: { from_account_id: mainAccount, resets_at } }
      : {}),
  };
}

type LimitsAccount = Common_usage_limits_result["accounts"][number];

function limitsOf(id: string, used: number): LimitsAccount {
  return {
    account_id: id,
    client: "claude_code",
    label: accounts.find((account) => account.id === id)!.label,
    kind: "subscription",
    is_default: false,
    sign_in: "signed_in",
    reading: {
      state: "fresh",
      source: "claude_statusline",
      read_at: ago(2),
      completeness: "complete",
      headline: null,
      windows: (["five_hour", "week"] as const).map((name) => ({
        name,
        class: name,
        used_percent: name === "week" ? 48 : used,
        reached: name === "five_hour" && used === 100,
        resets_at: ahead(90),
        window_minutes: name === "week" ? 10_080 : 300,
        ends_at: ahead(90),
        ends_by: "reset",
        state: "current",
      })),
    },
    projects: [{ project_id: teamId, name: "payments", relations: ["bound"] }],
  };
}

for (const [language, width] of [
  ["ru", 390],
  ["ru", 1440],
  ["en", 390],
] as const) {
  const text = labels[language];
  test(`«Обзор» says with which account an agent went on from its limit, ${language} ${width}`, async ({
    page,
  }, info) => {
    await page.setViewportSize({ width, height: width === 390 ? 844 : 900 });
    await page.addInitScript(
      (value) => localStorage.setItem("ade.ui.language.v1", value),
      language,
    );
    await addControlCore(page, {
      available: true,
      approvals: [],
      sessions: [],
      consents: [],
      terminals: [
        worker(1, "Разработчик 2", ahead(90)),
        // Its limit has reset, and the core has not told of the tab since.
        worker(2, "Разработчик 3", ago(1)),
        worker(3, "Разработчик 4"),
      ],
      usageLimits: {
        as_of: ago(0),
        fresh_ms: 600_000,
        next_change_at: null,
        accounts: [limitsOf(mainAccount, 100), limitsOf(nightAccount, 22)],
      },
    });
    await page.goto(`/?project=${teamId}`);
    const card = page.getByRole("region", { name: text.title, exact: true });
    await expect(card.locator("[data-account]")).toHaveCount(2);
    await expect(card.locator(".ov-limit-moves li")).toHaveText([text.moved]);
    expect(
      await page.evaluate(() => document.documentElement.scrollWidth),
    ).toBeLessThanOrEqual(width);
    await page.evaluate(() => document.fonts.ready.then(() => undefined));
    await card.scrollIntoViewIfNeeded();
    for (const [name, target] of [
      ["page", page],
      ["card", card],
    ] as const)
      await shot(target, {
        path: info.outputPath(
          `ade-715-goes-on-${name}-${language}-${width}.png`,
        ),
        animations: "disabled",
      });
  });
}

for (const width of [390, 1440])
  test(`the project of one agent says it beside the agent's limits, ru ${width}`, async ({
    page,
  }, info) => {
    await page.setViewportSize({ width, height: width === 390 ? 844 : 900 });
    await page.addInitScript(() =>
      localStorage.setItem("ade.ui.language.v1", "ru"),
    );
    const agent = worker(1, "Агент", ahead(90));
    const fiveHours = (used: number): Common_Account["limits"] => ({
      source: "claude_statusline",
      read_at: ago(2),
      verdict: used === 100 ? "full" : "room",
      windows: [
        {
          name: "five_hour",
          used_percent: used,
          resets_at: ahead(90),
          window_minutes: 300,
          reached: used === 100,
        },
      ],
    });
    await addControlCore(page, {
      available: true,
      approvals: [],
      sessions: [],
      consents: [],
      terminals: [
        {
          ...agent,
          id: agentTerminal,
          project_id: singleId,
          agent: { ...agent.agent!, role_id: agentRole },
        },
      ],
      limits: { [mainAccount]: fiveHours(100), [nightAccount]: fiveHours(22) },
    });
    await page.goto(`/?project=${singleId}`);
    const card = page.locator(".ov-agent-limits");
    await expect(card.locator(".ov-limit-moves")).toHaveText(
      "Агент: лимит на «Claude, основной» исчерпан, работа продолжается на «Claude, ночной»",
    );
    expect(
      await page.evaluate(() => document.documentElement.scrollWidth),
    ).toBeLessThanOrEqual(width);
    await page.evaluate(() => document.fonts.ready.then(() => undefined));
    await card.scrollIntoViewIfNeeded();
    await shot(page, {
      path: info.outputPath(`ade-715-goes-on-single-ru-${width}.png`),
      animations: "disabled",
    });
  });
