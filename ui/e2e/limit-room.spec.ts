// ADE-987: adehq went on for room once, and the limit refused again
// (docs/contracts/recovery.md). The row in «Обзор» says so under its title, and
// the tab's header in a whole line of its own.
import { expect, test } from "@playwright/test";
import type { Common_Terminal } from "../src/ipc/wire.generated";
import {
  addControlCore,
  ago,
  terminals,
  workerTerminal,
} from "./support/control-core";
import { nothingWaits } from "./support/waiting-core";

const words = {
  ru: {
    title: "Разработчик 2: снова есть место, напишите агенту",
    reason: "лимит отказал снова, хотя на аккаунте показано место",
    line: "Лимит отказал снова, хотя на аккаунте показано место. Напишите ему или нажмите «Перезапустить и продолжить».",
  },
  en: {
    title: "Разработчик 2: room again, write to the agent",
    reason: "the limit refused again although the account shows room",
    line: "The limit refused again although the account shows room. Write to it or press “Restart and go on”.",
  },
};

/** The worker's tab at a limit that the account's room did not end. */
function refusedAgain(): Common_Terminal {
  const source = terminals.find((item) => item.id === workerTerminal)!;
  return {
    ...source,
    waits: {
      id: "limit_reset:1:1796720400000",
      reason: "limit_reset",
      since: ago(90),
      by_room: true,
      obstacle: "limit_refused_again",
    },
    agent: {
      ...source.agent!,
      state: "at_limit",
      state_since: ago(90),
      session: {
        ...source.agent!.session,
        verification: "verified",
        resumable: true,
      },
    },
  };
}

for (const language of ["ru", "en"] as const)
  test(
    `a limit that refused again says so on the row and the tab, ${language}`,
    {
      tag: "@chromium",
      annotation: {
        type: "why-languages",
        description: "each language has a line and a reason of its own",
      },
    },
    async ({ page }) => {
      const text = words[language];
      await page.setViewportSize({ width: 390, height: 844 });
      const setup = nothingWaits();
      setup.waiting.terminals = [refusedAgain()];
      await addControlCore(page, {
        available: true,
        sessions: [],
        consents: [],
        ...setup,
      });
      await page.addInitScript(
        (value) => localStorage.setItem("ade.ui.language.v1", value),
        language,
      );
      await page.goto("/?section=overview");
      await expect(page.locator("[data-ui-ready]")).toBeVisible();
      const row = page.locator(`[data-waiting="${workerTerminal}"]`);
      await expect(row.locator(".waiting-title")).toHaveText(text.title);
      await expect(row.locator(".waiting-where")).toContainText(
        ` · ${text.reason}`,
      );
      await row.getByRole("button").click();
      await expect(
        page.locator(".role-tab-header .role-tab-limit p"),
      ).toHaveText(text.line);
    },
  );
