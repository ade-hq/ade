// ADE-484: the limit has reset and the agent stands (docs/contracts/recovery.md).
// The row in «Обзор» opens the tab, whose header offers a restart with adehq's
// line where the client can take one.
import { expect, test, type Page, type TestInfo } from "@playwright/test";
import type { Common_Terminal } from "../src/ipc/wire.generated";
import { shot } from "./support/core-build";
import {
  addControlCore,
  agentTerminal,
  ago,
  controlRequests,
  publishTerminal,
  singleId,
  teamId,
  terminals,
  workerRole,
  workerTerminal,
} from "./support/control-core";
import { nothingWaits } from "./support/waiting-core";

const labels = {
  ru: {
    row: "Разработчик 2: лимит сброшен, напишите агенту",
    card: "main · Claude Code лимит сброшен, нужно сообщение",
    single: "Лимит сброшен, напишите агенту",
    line: "Лимит аккаунта Claude, основной сброшен, но агент ещё не продолжил. Напишите ему или нажмите «Перезапустить и продолжить».",
    write:
      "Лимит аккаунта Claude, основной сброшен, но агент ещё не продолжил. Напишите ему.",
    button: "Перезапустить и продолжить",
    price:
      "Сессия останется той же. Неотправленный черновик, сообщения в очереди и фоновые команды агента пропадут.",
    yes: "Да, перезапустить и продолжить",
    meanwhile:
      "Пока вопрос был открыт, агента перезапустили. Ничего не отправлено.",
    over: "Состояние изменилось, повторите действие",
  },
  en: {
    row: "Разработчик 2: limit reset, write to the agent",
    card: "main · Claude Code limit reset, needs a message",
    single: "Limit reset, write to the agent",
    line: "The limit of account Claude, основной has reset, but the agent has not gone on yet. Write to it or press “Restart and go on”.",
    write:
      "The limit of account Claude, основной has reset, but the agent has not gone on yet. Write to it.",
    button: "Restart and go on",
    price:
      "The session stays the same. An unsent draft, queued messages and the agent's background commands will be lost.",
    yes: "Yes, restart and go on",
    meanwhile:
      "The agent was restarted while the question was open. Nothing was sent.",
    over: "The state changed. Try again.",
  },
};

const waitId = "limit_reset:1:1796720400000";

/** The tab of `id`, which stands after its limit has reset. */
function stands(
  id = workerTerminal,
  own: Partial<NonNullable<Common_Terminal["agent"]>> = {},
  resumable = true,
): Common_Terminal {
  const source = terminals.find((item) => item.id === id)!;
  return {
    ...source,
    waits: { id: waitId, reason: "limit_reset", since: ago(90) },
    agent: {
      ...source.agent!,
      state: "at_limit",
      state_since: ago(90),
      session: {
        ...source.agent!.session,
        verification: "verified",
        resumable,
      },
      ...own,
    },
  };
}

for (const width of [390, 1024, 1200, 1440] as const)
  for (const language of ["ru", "en"] as const) {
    const text = labels[language];
    const at = `${language}-${String(width)}`;

    const open = async (
      page: Page,
      url: string,
      tabs: Common_Terminal[],
      launches: ("started" | "wait_over")[] = [],
    ) => {
      await page.setViewportSize({ width, height: width === 390 ? 844 : 900 });
      const setup = nothingWaits();
      setup.waiting.terminals = tabs;
      await addControlCore(page, {
        available: true,
        sessions: [],
        consents: [],
        launches,
        ...setup,
      });
      await page.addInitScript(
        (value) => localStorage.setItem("ade.ui.language.v1", value),
        language,
      );
      await page.goto(url);
      await expect(page.locator("[data-ui-ready]")).toBeVisible();
      if (width === 1024)
        // The desktop frames have the left rail open, which this width folds.
        await page.addStyleTag({
          content: `
          .workspace { grid-template-columns: var(--sections-width) minmax(0, 1fr); }
          .sections { grid-row: 2; grid-column: 1; display: flex; }
          .shell { grid-row: 2; grid-column: 2; }
          .topbar-menu { display: none; }
        `,
        });
    };
    const frame = async (page: Page, info: TestInfo, name: string) => {
      await page.evaluate(() => document.fonts.ready.then(() => undefined));
      expect(
        await page.evaluate(() => document.documentElement.scrollWidth),
      ).toBeLessThanOrEqual(width);
      if (width !== 390)
        await expect(page.locator(".workspace > .sections")).toBeVisible();
      await shot(page, {
        path: info.outputPath(`ade-484-${name}-${at}.png`),
        animations: "disabled",
        fullPage: true,
      });
    };
    const header = (page: Page) => page.locator(".role-tab-header");
    const offer = (page: Page) => header(page).locator(".role-tab-limit");
    /** From the row in «Обзор» to the tab, as the person goes. */
    const openTab = async (page: Page) => {
      await page
        .locator(`[data-waiting="${workerTerminal}"]`)
        .getByRole("button")
        .click();
      await expect(
        page.locator('.terminal-tab[aria-selected="true"]'),
      ).toHaveAttribute("data-terminal", workerTerminal);
    };
    const restarts = async (page: Page) =>
      (await controlRequests(page)).filter(({ op }) => op === "agent.relaunch");

    test(`a reset limit waits in every list, ${at}`, async ({ page }, info) => {
      await open(page, "/?section=overview", [stands()]);
      await expect(
        page.locator(`[data-waiting="${workerTerminal}"] .waiting-title`),
      ).toHaveText(text.row);
      await frame(page, info, "overview");

      await open(page, "/", [stands()]);
      await expect(
        page.locator(
          `.project-item[data-project-id="${teamId}"] .project-item-line`,
        ),
      ).toHaveText(text.card);
      await frame(page, info, "projects");

      await open(page, `/?project=${singleId}`, [stands(agentTerminal)]);
      await expect(
        page.locator(".project-panel-overview .ov-agent-waiting .ov-row-main"),
      ).toHaveText(text.single);
      await frame(page, info, "single");
    });

    test(`the header restarts the session once, ${at}`, async ({
      page,
    }, info) => {
      await open(page, "/?section=overview", [stands()], ["started"]);
      await openTab(page);
      await expect(offer(page).locator("p")).toHaveText(text.line);
      const button = offer(page).getByRole("button", { name: text.button });
      // The words of the button stay whole.
      expect(
        await button.evaluate((one) => one.scrollWidth <= one.clientWidth),
      ).toBe(true);
      await frame(page, info, "offer");
      await button.click();
      const question = header(page).locator(".core-confirm");
      await expect(question.locator("p")).toHaveText(text.price);
      const yes = question.getByRole("button", { name: text.yes });
      await expect(yes).toBeFocused();
      // Whoever hears the button only hears what is lost.
      await expect(yes).toHaveAccessibleDescription(text.price);
      await frame(page, info, "price");
      expect(await restarts(page)).toHaveLength(0);
      await yes.dblclick();
      await expect(offer(page)).toHaveCount(0);
      expect(await restarts(page)).toEqual([
        {
          op: "agent.relaunch",
          args: {
            role_id: workerRole,
            expect_generation: 1,
            session: "resume",
            go_on: waitId,
          },
        },
      ]);
    });

    test(`a press that came too late changes nothing, ${at}`, async ({
      page,
    }, info) => {
      await open(page, "/?section=overview", [stands()], ["wait_over"]);
      await openTab(page);
      const button = offer(page).getByRole("button", { name: text.button });
      const yes = header(page).getByRole("button", { name: text.yes });
      // Another window restarted the agent while the question was open.
      await button.click();
      await publishTerminal(page, { ...stands(), generation: 2 });
      await yes.click();
      await expect(header(page)).toContainText(text.meanwhile);
      expect(await restarts(page)).toHaveLength(0);
      // The agent went on by itself: the core refuses, and the page says so.
      await button.click();
      await yes.click();
      // The hidden panel of the agents holds the same words.
      const refusal = page
        .locator(".project-panel-terminals")
        .getByRole("alert")
        .filter({ hasText: text.over });
      await expect(refusal).toHaveCount(1);
      await expect(refusal).toBeVisible();
      expect(await restarts(page)).toHaveLength(1);
      await frame(page, info, "late");
    });

    test(`an agent without the button is written to, ${at}`, async ({
      page,
    }, info) => {
      await open(page, "/?section=overview", [
        stands(workerTerminal, { client: "antigravity" }),
      ]);
      await openTab(page);
      await expect(offer(page).locator("p")).toHaveText(text.write);
      await expect(offer(page).getByRole("button")).toHaveCount(0);
      await frame(page, info, "write");
      await publishTerminal(
        page,
        stands(workerTerminal, { notes: ["managed_dialogue"] }),
      );
      await expect(offer(page).locator("p")).toHaveText(text.write);
      await expect(offer(page).getByRole("button")).toHaveCount(0);
    });

    test(`a session that cannot be resumed is written to, ${at}`, async ({
      page,
    }, info) => {
      await open(page, "/?section=overview", [
        stands(workerTerminal, { client: "codex" }, false),
      ]);
      await openTab(page);
      await expect(offer(page).locator("p")).toHaveText(text.write);
      await expect(offer(page).getByRole("button")).toHaveCount(0);
      await frame(page, info, "not-resumable");
      // The offer comes with the session.
      await publishTerminal(page, stands(workerTerminal, { client: "codex" }));
      await expect(offer(page).locator("p")).toHaveText(text.line);
      await expect(
        offer(page).getByRole("button", { name: text.button }),
      ).toBeVisible();
    });
  }
