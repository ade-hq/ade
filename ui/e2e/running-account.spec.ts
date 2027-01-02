// ADE-698: «Обзор» puts the accounts a project's agents run on now before the
// others, in the line of the project and on its card alike, and marks a reading
// the core calls old. The order itself is proved in running-first.test.ts; here
// both places get the project's real tabs, those started by hand among them.
import { expect, test, type Page } from "@playwright/test";
import type {
  Common_Terminal,
  Common_usage_limits_result,
} from "../src/ipc/wire.generated";
import {
  accounts,
  addControlCore,
  ago,
  ahead,
  keyAccount,
  mainAccount,
  nightAccount,
  publishTerminal,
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
    const rows = card.locator("[data-account]:visible");
    await expect(rows.locator(".ov-limit-name")).toHaveText([
      "Claude, ночной",
      "Claude, резервный",
    ]);
    await card.getByRole("button", { name: "Показать все (3)" }).click();
    // Two windows of each account: no row is being read any more.
    await expect(card.locator(".ov-limit-window:visible")).toHaveCount(6);
    await card.scrollIntoViewIfNeeded();
    await frames("card");
    await expect
      .soft(rows.locator(".ov-limit-name"))
      .toHaveText(["Claude, ночной", "Claude, резервный", "Claude, основной"]);
    await expect.soft(rows.nth(0)).toContainText("устарело");
    await expect
      .soft(card.getByText("устарело", { exact: true }))
      .toHaveCount(1);
  },
);

/** Keeps which accounts' limits the page asks the core to read. */
function keepReads() {
  const bridge = (
    window as unknown as {
      __TAURI_INTERNALS__: {
        invoke(command: string, args: unknown): Promise<unknown>;
      };
    }
  ).__TAURI_INTERNALS__;
  const { invoke } = bridge;
  const read: string[] = [];
  bridge.invoke = (command, args) => {
    if (command === "core_send") {
      const frame = JSON.parse(
        new TextDecoder().decode((args as Uint8Array).subarray(1)),
      ) as { op?: string; args?: { account_id?: string } };
      if (frame.op === "account.read_limits")
        read.push(String(frame.args?.account_id));
    }
    return invoke(command, args);
  };
  Object.assign(window, { ADE_HAND_READ: read });
}

const reads = (page: Page) =>
  page.evaluate(
    () => (window as unknown as { ADE_HAND_READ: string[] }).ADE_HAND_READ,
  );

// ADE-812: a person types claude or codex in a plain tab, and the agent runs on
// an account the project knows nothing about.
test(
  "a session started by hand brings its account, linked or not, while it lives",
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
        accounts: [
          limitsOf(mainAccount, 83, ["allowed"]),
          limitsOf(nightAccount, 20, ["allowed", "bound"]),
          // No relation to the project: its place there is `other`.
          { ...limitsOf(spareAccount, 37, ["used"]), projects: [] },
          // Nor this one, and no tab runs on it at first.
          {
            ...limitsOf(keyAccount, 50, ["used"], "stale"),
            client: "codex",
            projects: [],
          },
        ],
      },
    });
    await page.addInitScript(keepReads);
    const frames = async (name: string) => {
      await page.evaluate(() => document.fonts.ready.then(() => undefined));
      for (const width of [390, 1440]) {
        await page.setViewportSize({
          width,
          height: width === 390 ? 844 : 900,
        });
        await shot(page, {
          path: info.outputPath(`ade-812-${name}-ru-${String(width)}.png`),
          animations: "disabled",
          fullPage: true,
        });
      }
    };
    const { hand_session: _hand, ...shell } = byHand;
    const ended: Common_Terminal = shell;
    const again: Common_Terminal = {
      ...ended,
      hand_session: { client: "codex", account_id: keyAccount },
    };

    await page.goto("/?section=overview");
    const limit = page.locator(".project-now-limit");
    const left = limit.locator(".project-now-left");
    const named = limit.locator(".project-now-account");
    await expect(left).toContainText("осталось");
    await frames("list-during");
    // Soft: without the rule each place is red by itself.
    await expect.soft(left).toHaveText(/^осталось 63\s%$/);
    await expect.soft(named).toContainText("Claude, резервный");
    await publishTerminal(page, ended);
    await expect(left).toHaveText(/^осталось 80\s%$/);
    await expect(named).toContainText("Claude, ночной");
    await frames("list-after");
    expect(await reads(page)).toEqual([]);
    // The next session is on an account whose number is old: it is read.
    await publishTerminal(page, again);
    await expect.soft(named).toContainText("Codex по ключу");
    await expect.soft.poll(() => reads(page)).toEqual([keyAccount]);

    await page.goto(`/?project=${teamId}`);
    const card = page.getByRole("region", {
      name: "Лимиты проекта",
      exact: true,
    });
    const rows = card.locator("[data-account]:visible");
    const names = rows.locator(".ov-limit-name");
    await expect(card.locator(".ov-limit-window").first()).toBeVisible();
    await card.scrollIntoViewIfNeeded();
    await frames("card-during");
    await expect
      .soft(names)
      .toHaveText(["Claude, резервный", "Claude, ночной"]);
    await expect.soft(rows.nth(0)).toContainText(/63\s%/);
    const idle = card.locator(`[data-account="${mainAccount}"]`);
    await expect(idle).toBeHidden();
    await expect(idle.locator(".ov-limit-name")).toHaveText("Claude, основной");
    await publishTerminal(page, ended);
    await expect(names).toHaveText(["Claude, ночной"]);
    await expect(card.locator(`[data-account="${spareAccount}"]`)).toHaveCount(
      0,
    );
    await expect(idle).toBeHidden();
    await frames("card-after");
    expect(await reads(page)).toEqual([]);
    await publishTerminal(page, again);
    await expect.soft(names).toHaveText(["Claude, ночной", "Codex по ключу"]);
    await card.getByRole("button", { name: "Показать все (3)" }).click();
    await expect(names).toHaveText([
      "Claude, ночной",
      "Codex по ключу",
      "Claude, основной",
    ]);
    await expect.soft.poll(() => reads(page)).toEqual([keyAccount]);
  },
);
