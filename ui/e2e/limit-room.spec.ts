// ADE-987: room in the account's own answer ended a limit, with no reset over
// (docs/contracts/recovery.md). No place says that the limit has reset. Where
// adehq went on for such room once and the limit refused again, every place
// says that instead, and the tab's header in a whole line of its own.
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
    room: {
      badge: "Лимит снова свободен",
      title: "Разработчик 2: лимит снова свободен, напишите агенту",
      card: "main · Claude Code лимит снова свободен, нужно сообщение",
      now: "лимит снова свободен, нужно сообщение",
      single: "Лимит снова свободен, напишите агенту",
    },
    refused: {
      badge: "Лимит отказал снова",
      title: "Разработчик 2: лимит отказал снова, напишите агенту",
      card: "main · Claude Code лимит отказал снова, нужно сообщение",
      now: "лимит отказал снова, нужно сообщение",
      single: "Лимит отказал снова, напишите агенту",
    },
    reason: "лимит отказал снова, хотя на аккаунте он показан свободным",
    line: "Лимит отказал снова, хотя на аккаунте он показан свободным. Напишите агенту или нажмите «Перезапустить и продолжить».",
    typedLine:
      "Лимит отказал снова, хотя на аккаунте он показан свободным. Напишите агенту.",
    bar: "снова свободен, но агент ещё не продолжил. Напишите ему или нажмите «Перезапустить и продолжить».",
    typedBar: "снова свободен, но агент ещё не продолжил. Напишите ему.",
  },
  en: {
    room: {
      badge: "The limit has room again",
      title: "Разработчик 2: the limit has room again, write to the agent",
      card: "main · Claude Code the limit has room again, needs a message",
      now: "the limit has room again, needs a message",
      single: "The limit has room again, write to the agent",
    },
    refused: {
      badge: "The limit refused again",
      title: "Разработчик 2: the limit refused again, write to the agent",
      card: "main · Claude Code the limit refused again, needs a message",
      now: "the limit refused again, needs a message",
      single: "The limit refused again, write to the agent",
    },
    reason: "the limit refused again although the account shows room",
    line: "The limit refused again although the account shows room. Write to the agent or press “Restart and go on”.",
    typedLine:
      "The limit refused again although the account shows room. Write to the agent.",
    bar: "has room again, but the agent has not gone on yet. Write to it or press “Restart and go on”.",
    typedBar: "has room again, but the agent has not gone on yet. Write to it.",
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

  for (const [state, obstacle] of [
    ["room", undefined],
    ["refused", "limit_refused_again"],
  ] as const) {
    test(
      `every place says ${state === "room" ? "that the limit has room again" : "that the limit refused again"}, ${language}`,
      { tag: "@chromium", annotation: why },
      async ({ page }) => {
        const said = text[state];
        const tab = stands(workerTerminal, obstacle);
        await open(page, "/", tab);
        await expect(
          page.locator(
            `.project-item[data-project-id="${teamId}"] .project-item-line`,
          ),
        ).toHaveText(said.card);
        await open(page, "/?section=overview", tab);
        await expect(
          page.locator('.project-now-line[data-line="stands"]'),
        ).toContainText(said.now);
        const row = page.locator(`[data-waiting="${workerTerminal}"]`);
        await expect(row.locator(".waiting-title")).toHaveText(said.title);
        // The title says it, so no reason under it says it a second time.
        await expect(row.locator(".waiting-where")).not.toContainText(
          text.reason,
        );
        await row.getByRole("button").click();
        const header = page.locator(".role-tab-header");
        await expect(header.locator(".role-tab-state")).toHaveText(said.badge);
        if (obstacle)
          await expect(header.locator(".role-tab-limit p")).toHaveText(
            text.line,
          );
        await open(
          page,
          `/?project=${singleId}`,
          stands(agentTerminal, obstacle),
        );
        await expect(
          page.locator(
            ".project-panel-overview .ov-agent-waiting .ov-row-main",
          ),
        ).toHaveText(said.single);
      },
    );
  }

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
      await expect(bar).toContainText(text.bar);
      await tab(stands(workerTerminal, undefined, false));
      await expect(bar).toContainText(text.typedBar);
      await tab(stands(workerTerminal, "limit_refused_again", false));
      await expect(bar).toHaveText(text.typedLine);
    },
  );
}
