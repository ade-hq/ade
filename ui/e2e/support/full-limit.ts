import { expect, type Page } from "@playwright/test";
import { en } from "../../src/i18n/en";
import { ru } from "../../src/i18n/ru";
import type {
  Common_AdapterRole,
  Common_Terminal,
} from "../../src/ipc/wire.generated";
import {
  accounts,
  addControlCore,
  heldRelaunches,
  roles,
  terminals,
} from "./control-core";

const catalog = { en, ru };
const readAt = "2026-12-27T07:00:00.000Z";
const resetsAt = "2026-12-27T13:00:00.000Z";

export async function openFullLimit(
  page: Page,
  width: number,
  language: keyof typeof catalog,
  mayPay: boolean,
  shown?: { name: string; resetAt: string; formattedReset: string },
  place: "global" | "agents" | "overview" | "terminals" = "global",
  access:
    | "click"
    | "keyboard"
    | "legacy"
    | "changing-terms"
    | "fresh"
    | "loaded-possible"
    | "loaded-unchecked"
    | "stale-undated"
    | "restored" = "click",
  neighbors: readonly { role: Common_AdapterRole; tab: Common_Terminal }[] = [],
) {
  const loadedUnchecked = access === "loaded-unchecked";
  const account = {
    ...accounts[0]!,
    overage: loadedUnchecked ? "unknown" : mayPay ? "possible" : "none",
    ...(shown ? { label: shown.name } : {}),
  } as const;
  const resetAt = shown?.resetAt ?? (mayPay ? undefined : resetsAt);
  const overview = place === "overview";
  const tab = terminals[overview ? 1 : 0]!;
  const role = roles[overview ? 2 : 1]!;
  const title = overview
    ? role.title
    : language === "en"
      ? "Worker"
      : "Разработчик";
  const lost: Common_Terminal = {
    ...tab,
    state: "lost",
    title,
    title_user: title,
    restore_limit: { resets_at: resetAt ?? null },
    agent: {
      ...tab.agent!,
      session: {
        ...tab.agent!.session,
        verification: "verified",
        resumable: true,
      },
    },
  };
  await page.setViewportSize({ width, height: width === 390 ? 844 : 800 });
  await page.addInitScript((language) => {
    localStorage.setItem("ade.ui.language.v1", language);
  }, language);
  await addControlCore(page, {
    available: true,
    approvals: [],
    sessions: [],
    consents: [],
    accounts: [account],
    roles: [{ ...role, title }, ...neighbors.map(({ role }) => role)],
    terminals: [lost, ...neighbors.map(({ tab }) => tab)],
    launches: ["started"],
    ...(place !== "global" ? { holdRelaunch: true } : {}),
    fullLimit: {
      account: account.id,
      readAt,
      resetsAt: resetAt,
      mayChargeExtra: mayPay,
      ...(access === "fresh" ? { fresh: true } : {}),
      ...(access === "stale-undated" ? { staleUndated: true } : {}),
      ...(access === "restored" ? { reason: "restore_limit" as const } : {}),
      ...(access === "legacy" ? { legacy: true } : {}),
      ...(access === "changing-terms" ? { chargeAfterFirstYes: true } : {}),
    },
  });
  await page.goto(
    place === "global"
      ? "/?section=agents"
      : `/?project=${tab.project_id}&tab=${place}${place === "terminals" ? `&terminal=${tab.id}` : ""}`,
  );
  await expect(page.locator("[data-ui-ready]")).toBeVisible();
  const words = catalog[language].core.launchAccount;
  const text = words.fullLimit;
  const panel = page.locator(
    {
      global: ".global-roster-relaunch",
      agents: `.roster-item:has([data-opener="roster:${tab.id}"])`,
      overview: ".project-panel-overview",
      terminals: ".project-terminals",
    }[place],
  );
  const press = panel.getByRole("button", {
    name:
      place === "global"
        ? text.resume
        : place === "agents"
          ? catalog[language].team.roster.live.start(title)
          : catalog[language].terminal.role.start,
    exact: true,
  });
  const dialog = page.getByRole("dialog", {
    name:
      access === "stale-undated"
        ? account.label
        : (access === "fresh" ? text.fresh : text.full)(account.label),
  });
  const progress = page.getByText(catalog[language].terminal.startingRole, {
    exact: true,
  });
  const show = async () => {
    if (access === "loaded-possible" || loadedUnchecked) {
      await expect(panel.locator(".agent-row-account")).toHaveText(
        account.label,
      );
    }
    if (access === "keyboard") {
      await press.focus();
      await press.press("Enter");
    } else {
      await press.click();
    }
    if (place !== "global") {
      await expect.poll(() => heldRelaunches(page)).toBe(1);
      if (place === "terminals") {
        await expect(press).toBeDisabled();
        await expect(press).not.toBeFocused();
      }
      expect(await heldRelaunches(page, true)).toBe(1);
    }
    await expect(dialog).toBeVisible();
    await expect(
      dialog.getByText(text.resumeQuestion, { exact: true }),
    ).toBeVisible();
    if (access !== "stale-undated") {
      const reset = shown
        ? text.reset(shown.formattedReset)
        : resetAt
          ? text.reset("").slice(0, -1).trim()
          : text.noReset;
      await expect(
        dialog.getByText(reset, { exact: !!shown || !resetAt }),
      ).toBeVisible();
    }
    const cost = dialog.getByText(words.overageStart, { exact: true });
    if (loadedUnchecked) {
      await expect(
        dialog.getByText(catalog[language].accounts.extraCharges.unchecked, {
          exact: true,
        }),
      ).toBeVisible();
      await expect(cost).toHaveCount(0);
    } else if (mayPay) await expect(cost).toBeVisible();
    else await expect(cost).toHaveCount(0);
    await expect(
      page.getByText(catalog[language].terminal.role.busy, { exact: true }),
    ).toHaveCount(0);
    await expect(progress).toHaveCount(0);
    await expect(
      dialog.getByRole("button", { name: text.cancel }),
    ).toBeFocused();
  };
  if (access !== "legacy") await show();
  return {
    dialog,
    press,
    panel,
    text,
    show,
    snapshot: { account: account.id, readAt },
  };
}

/** The core could not choose between two accounts, and the person opens its picker. */
export async function openFullAccountChoice(
  page: Page,
  width: number,
  language: keyof typeof catalog,
  planned: boolean,
) {
  const tab = terminals[0]!;
  const role = roles[1]!;
  const reset = "2027-01-01T08:30:00.000Z";
  const words = catalog[language];
  await page.setViewportSize({ width, height: width === 390 ? 844 : 800 });
  await page.addInitScript((language) => {
    localStorage.setItem("ade.ui.language.v1", language);
  }, language);
  await addControlCore(page, {
    available: true,
    approvals: [],
    sessions: [],
    consents: [],
    roles: [role],
    terminals: [{ ...tab, state: "exited" }],
    accounts: accounts.slice(0, 2),
    launches: [
      { chooseFullAccountAt: reset, ...(planned ? {} : { withoutPlan: true }) },
    ],
    ...(planned
      ? {
          planPreviews: {
            [role.id]: {
              next: null,
              active: null,
              outcome: null,
              limits: [],
              skipped: [],
              reason: "vendor_limit_reached",
              retry_at: reset,
              auto_move: false,
              choice: null,
            },
          },
        }
      : {}),
  });
  await page.goto(
    `/?project=${role.project_id}&tab=terminals&terminal=${tab.id}`,
  );
  const panel = page.locator(".project-terminals");
  await panel
    .getByRole("button", { name: words.terminal.role.start, exact: true })
    .click();
  const hint = panel.getByRole("button", {
    name: words.core.launchAccount.chooseFullAccount,
  });
  await expect(hint).toBeVisible();
  const refusal = panel.getByRole("alert");
  return { panel, refusal, hint, reset, words };
}
