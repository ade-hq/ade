// ADE-987: room in the account's own answer ended a limit, with no reset over
// (docs/contracts/recovery.md). No place says that the limit has reset. Where
// adehq went on for such room once and the limit refused again, the row in
// «Обзор» says so under its title, and the tab's header in a whole line of its
// own.
import { expect, test, type Page } from "@playwright/test";
import type { Common_Terminal } from "../src/ipc/wire.generated";
import {
  addControlCore,
  agentTerminal,
  ago,
  singleId,
  teamId,
  terminals,
  workerTerminal,
} from "./support/control-core";
import { nothingWaits } from "./support/waiting-core";

const words = {
  ru: {
    title: "Разработчик 2: снова есть место, напишите агенту",
    reason: "лимит отказал снова, хотя на аккаунте показано место",
    line: "Лимит отказал снова, хотя на аккаунте показано место. Напишите агенту или нажмите «Перезапустить и продолжить».",
    typedLine:
      "Лимит отказал снова, хотя на аккаунте показано место. Напишите агенту.",
    room: "снова есть место, но агент ещё не продолжил. Напишите ему или нажмите «Перезапустить и продолжить».",
    typedRoom: "снова есть место, но агент ещё не продолжил. Напишите ему.",
    card: "main · Claude Code снова есть место, нужно сообщение",
    now: "снова есть место, нужно сообщение",
    single: "Снова есть место, напишите агенту",
  },
  en: {
    title: "Разработчик 2: room again, write to the agent",
    reason: "the limit refused again although the account shows room",
    line: "The limit refused again although the account shows room. Write to the agent or press “Restart and go on”.",
    typedLine:
      "The limit refused again although the account shows room. Write to the agent.",
    room: "has room again, but the agent has not gone on yet. Write to it or press “Restart and go on”.",
    typedRoom:
      "has room again, but the agent has not gone on yet. Write to it.",
    card: "main · Claude Code room again, needs a message",
    now: "room again, needs a message",
    single: "Room again, write to the agent",
  },
};

/** The tab of `id`, which stands at its limit while its account shows room. */
function stands(
  id = workerTerminal,
  obstacle?: "limit_refused_again",
  resumable = true,
): Common_Terminal {
  const source = terminals.find((item) => item.id === id)!;
  return {
    ...source,
    waits: {
      id: "limit_reset:1:1796720400000",
      reason: "limit_reset",
      since: ago(90),
      by_room: true,
      ...(obstacle ? { obstacle } : {}),
    },
    agent: {
      ...source.agent!,
      state: "at_limit",
      state_since: ago(90),
      session: {
        ...source.agent!.session,
        verification: "verified",
        resumable,
      },
    },
  };
}

for (const language of ["ru", "en"] as const) {
  const text = words[language];
  const why = {
    type: "why-languages",
    description: "each language has lines and reasons of its own",
  };
  const open = async (page: Page, url: string, tab: Common_Terminal) => {
    await page.setViewportSize({ width: 390, height: 844 });
    const setup = nothingWaits();
    setup.waiting.terminals = [tab];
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
    await page.goto(url);
    await expect(page.locator("[data-ui-ready]")).toBeVisible();
  };

  test(
    `a limit that refused again says so on the row and the tab, ${language}`,
    { tag: "@chromium", annotation: why },
    async ({ page }) => {
      await open(
        page,
        "/?section=overview",
        stands(workerTerminal, "limit_refused_again"),
      );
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

  test(
    `no card and no line says reset where there is room again, ${language}`,
    { tag: "@chromium", annotation: why },
    async ({ page }) => {
      await open(page, "/", stands());
      await expect(
        page.locator(
          `.project-item[data-project-id="${teamId}"] .project-item-line`,
        ),
      ).toHaveText(text.card);
      await open(page, "/?section=overview", stands());
      await expect(
        page.locator('.project-now-line[data-line="stands"]'),
      ).toContainText(text.now);
      await open(page, `/?project=${singleId}`, stands(agentTerminal));
      await expect(
        page.locator(".project-panel-overview .ov-agent-waiting .ov-row-main"),
      ).toHaveText(text.single);
    },
  );

  // A client that cannot be restarted has no button, and its line names none.
  test(
    `the tab's bar names the agent and offers only what can be done, ${language}`,
    { tag: "@chromium", annotation: why },
    async ({ page }) => {
      const bar = page.locator(".role-tab-header .role-tab-limit p");
      const tab = async (waiting: Common_Terminal) => {
        await open(page, "/?section=overview", waiting);
        await page
          .locator(`[data-waiting="${workerTerminal}"]`)
          .getByRole("button")
          .click();
      };
      await tab(stands());
      await expect(bar).toContainText(text.room);
      await tab(stands(workerTerminal, undefined, false));
      await expect(bar).toContainText(text.typedRoom);
      await tab(stands(workerTerminal, "limit_refused_again", false));
      await expect(bar).toHaveText(text.typedLine);
    },
  );
}
