// ADE-698: «Обзор» puts the accounts a project's agents run on now before the
// others, in the line of the project and on its card alike, and marks a reading
// the core calls old. The order itself is proved in running-first.test.ts; here
// both places get the project's real tabs, those started by hand among them.
import { expect, test } from "@playwright/test";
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
  spareAccount,
  teamId,
  teamProject,
  terminals,
} from "./support/control-core";
import { shot } from "./support/core-build";

type LimitsAccount = Common_usage_limits_result["accounts"][number];

function limitsOf(
  id: string,
  used: number,
  relations: LimitsAccount["projects"][number]["relations"],
  state: "fresh" | "stale" = "fresh",
): LimitsAccount {
  return {
    account_id: id,
    client: "claude_code",
    label: accounts.find((account) => account.id === id)!.label,
    kind: "subscription",
    is_default: false,
    sign_in: "signed_in",
    reading: {
      state,
      source: "claude_statusline",
      read_at: ago(state === "stale" ? 600 : 2),
      completeness: "complete",
      headline: null,
      windows: (["five_hour", "week"] as const).map((name) => ({
        name,
        class: name,
        used_percent: name === "week" ? used : 5,
        reached: false,
        resets_at: ahead(name === "week" ? 4_000 : 90),
        window_minutes: name === "week" ? 10_080 : 300,
        ends_at: ahead(name === "week" ? 4_000 : 90),
        ends_by: "reset",
        state: "current",
      })),
    },
    projects: [{ project_id: teamId, name: "payments", relations }],
  };
}

const source = terminals[0]!;
const role: Common_Terminal = {
  ...structuredClone(source),
  accounts: [
    { client: "claude_code", account_id: nightAccount, resolved_by: "role" },
  ],
  agent: {
    ...source.agent!,
    state: "running",
    session: { ...source.agent!.session, verification: "verified" },
  },
};
const {
  agent: _agent,
  accounts: _accounts,
  ...plain
} = structuredClone(source);
const byHand: Common_Terminal = {
  ...plain,
  id: "01a254bc-f780-7002-8002-5eed00000698",
  title: "fish",
  title_user: null,
  position: 1,
  hand_session: { client: "claude_code", account_id: spareAccount },
};

test(
  "the accounts of running agents stand first, and an old number says so",
  { tag: "@chromium" },
  async ({ page }, info) => {
    await page.addInitScript(() =>
      localStorage.setItem("ade.ui.language.v1", "ru"),
    );
    await addControlCore(page, {
      available: true,
      approvals: [],
      sessions: [],
      consents: [],
      waiting: {
        projects: [teamProject],
        terminals: [role, byHand],
        proposals: [],
        questions: [],
        tasks: [],
        checks: {},
        permissions: {},
        failing: [],
      },
      usageLimits: {
        as_of: ago(0),
        fresh_ms: 600_000,
        next_change_at: null,
        // Nobody works on the first one, which has the least left.
        accounts: [
          limitsOf(mainAccount, 83, ["allowed"]),
          limitsOf(spareAccount, 10, ["allowed"]),
          limitsOf(nightAccount, 37, ["allowed", "bound"], "stale"),
        ],
      },
    });
    // The frames the PM reads; nothing is asserted by width.
    const frames = async (name: string) => {
      await page.evaluate(() => document.fonts.ready.then(() => undefined));
      for (const width of [390, 1024, 1200, 1440]) {
        await page.setViewportSize({
          width,
          height: width === 390 ? 844 : 900,
        });
        await shot(page, {
          path: info.outputPath(`ade-698-${name}-ru-${String(width)}.png`),
          animations: "disabled",
          fullPage: true,
        });
      }
    };

    await page.goto("/?section=overview");
    const limit = page.locator(".project-now-limit");
    await expect(limit).toHaveCount(1);
    await expect(limit.locator(".project-now-left")).toContainText("осталось");
    await frames("list");
    // Soft: without the rule each place is red by itself.
    await expect
      .soft(limit.locator(".project-now-left"))
      .toHaveText(/^осталось 63\s% · устарело$/);
    await expect
      .soft(limit.locator(".project-now-account"))
      .toContainText("Claude, ночной");

    await page.goto(`/?project=${teamId}`);
    const card = page.getByRole("region", {
      name: "Лимиты проекта",
      exact: true,
    });
    // Two windows of each account: no row is being read any more.
    await expect(card.locator(".ov-limit-window")).toHaveCount(6);
    await card.scrollIntoViewIfNeeded();
    await frames("card");
    const rows = card.locator("[data-account]");
    await expect
      .soft(rows.locator(".ov-limit-name"))
      .toHaveText(["Claude, ночной", "Claude, резервный", "Claude, основной"]);
    await expect.soft(rows.nth(0)).toContainText("устарело");
    await expect
      .soft(card.getByText("устарело", { exact: true }))
      .toHaveCount(1);
  },
);
