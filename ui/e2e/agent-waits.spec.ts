// Probe only: this file runs in the quick of the probe branch.
// ADE-477: what an agent waits for the owner with (docs/contracts/waiting.md).
// The core says it on the tab, and «Обзор», the project's card, its overview
// and the single agent's page all read that one field.
import { expect, test, type Page, type TestInfo } from "@playwright/test";
import type { Common_Terminal } from "../src/ipc/wire.generated";
import { shot } from "./support/core-build";
import {
  addControlCore,
  ago,
  agentTerminal,
  leadRole,
  publishTerminal,
  singleId,
  teamId,
  terminals,
  workerTerminal,
} from "./support/control-core";
import { nothingWaits, storeId } from "./support/waiting-core";

type Wait = NonNullable<Common_Terminal["waits"]>;
type State = NonNullable<Common_Terminal["agent"]>["state"];

const leadTerminal = "01a254bc-f780-7002-8002-5eed00000077";
const storeTerminal = "01a254bc-f780-7002-8002-5eed00000078";

const labels = {
  ru: {
    heading: "Агенты ждут вас",
    lead: "Лид",
    worker: "Разработчик 2",
    agent: "Агент",
    limit: (role: string) => `${role}: лимит исчерпан`,
    start: (role: string) => `${role}: запуск не подтверждён`,
    question: (role: string) => `${role} ждёт вашего ответа`,
    permission: (role: string) => `${role}: нужно ваше разрешение`,
    open: "Открыть терминал",
    answer: "Ответьте в терминале",
    mark: "Из уведомления",
    card: "main · Claude Code лимит исчерпан",
    cardStart: "main · Claude Code запуск не подтверждён",
    stands: (role: string) => `${role}: сессия возобновлена, напишите агенту`,
    cardStands: "main · Claude Code сессия возобновлена, нужно сообщение",
    singleStands: "Сессия возобновлена, напишите агенту",
    cardDone: "main · Claude Code свободен",
    single: "Лимит агента исчерпан",
    none: "Ждёт вас: ничего",
  },
  en: {
    heading: "Agents waiting for you",
    lead: "Lead",
    worker: "Developer 2",
    agent: "Agent",
    limit: (role: string) => `${role}: limit reached`,
    start: (role: string) => `${role}: start not confirmed`,
    question: (role: string) => `${role}: waiting for your answer`,
    permission: (role: string) => `${role}: your permission is needed`,
    open: "Open terminal",
    answer: "Answer in the terminal",
    mark: "From the notification",
    card: "main · Claude Code limit reached",
    cardStart: "main · Claude Code start not confirmed",
    stands: (role: string) => `${role}: session resumed, write to the agent`,
    cardStands: "main · Claude Code session resumed, needs a message",
    singleStands: "Session resumed, write to the agent",
    cardDone: "main · Claude Code idle",
    single: "Agent limit reached",
    none: "Waiting for you: nothing",
  },
};

const wait = (reason: Wait["reason"], minutes: number): Wait => ({
  id: `${reason}:1:${String(minutes)}`,
  reason,
  since: ago(minutes),
});

/** A running role's tab in `state`, with what it waits for the owner with. */
function tab(
  id: string,
  title: string,
  state: State,
  waits?: Wait,
  own: Partial<Common_Terminal> = {},
): Common_Terminal {
  const source =
    terminals.find((item) => item.id === id) ??
    terminals.find((item) => item.id === workerTerminal)!;
  return {
    ...source,
    id,
    title,
    title_user: title,
    ...own,
    ...(waits ? { waits } : {}),
    agent: {
      ...source.agent!,
      ...(id === leadTerminal ? { role_id: leadRole } : {}),
      state,
      state_since: waits?.since ?? ago(1),
    },
  };
}

for (const width of [390, 1440] as const)
  for (const language of ["ru", "en"] as const) {
    const text = labels[language];
    const at = `${language}-${String(width)}`;

    const open = async (page: Page, url: string, tabs: Common_Terminal[]) => {
      await page.setViewportSize({ width, height: width === 390 ? 844 : 900 });
      const setup = nothingWaits();
      setup.waiting.terminals = tabs;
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
    const frame = async (page: Page, info: TestInfo, name: string) => {
      await page.evaluate(() => document.fonts.ready.then(() => undefined));
      expect(
        await page.evaluate(() => document.documentElement.scrollWidth),
      ).toBeLessThanOrEqual(width);
      await shot(page, {
        path: info.outputPath(`ade-477-${name}-${at}.png`),
        animations: "disabled",
        fullPage: true,
      });
    };
    const row = (page: Page, id: string) =>
      page.locator(`[data-kind="permissions"] [data-waiting="${id}"]`);

    test(`Overview lists a limit, an unconfirmed start and a question, ${at}`, async ({
      page,
    }, info) => {
      const limited = tab(
        workerTerminal,
        text.worker,
        "at_limit",
        wait("limit", 40),
      );
      await open(page, "/?section=overview", [
        // A finished turn waits for nobody.
        tab(leadTerminal, text.lead, "waiting_input"),
        tab(storeTerminal, text.lead, "waiting_approval", wait("question", 5), {
          project_id: storeId,
        }),
        limited,
        tab(
          agentTerminal,
          text.agent,
          "starting",
          wait("start_unconfirmed", 20),
        ),
      ]);
      const list = page.locator('.waiting-kind[data-kind="permissions"]');
      await expect(list.locator("h3 > span").first()).toHaveText(text.heading);
      // The oldest first.
      await expect(list.locator(".waiting-title")).toHaveText([
        text.limit(text.worker),
        text.start(text.agent),
        text.question(text.lead),
      ]);
      await expect(page.locator("[data-waiting]")).toHaveCount(3);
      for (const [id, action] of [
        [workerTerminal, text.open],
        [agentTerminal, text.open],
        [storeTerminal, text.answer],
      ] as const)
        await expect(row(page, id).locator(".waiting-where")).toContainText(
          action,
        );
      await frame(page, info, "overview");

      // The start is confirmed: its row goes by itself.
      await publishTerminal(page, tab(agentTerminal, text.agent, "running"));
      await expect(row(page, agentTerminal)).toHaveCount(0);
      await row(page, workerTerminal).getByRole("button").click();
      await expect(
        page.locator('.terminal-tab[aria-selected="true"]'),
      ).toHaveAttribute("data-terminal", workerTerminal);
      expect(new URL(page.url()).searchParams.get("project")).toBe(teamId);
    });

    test(`a resumed role that stands waits until it works again, ${at}`, async ({
      page,
    }, info) => {
      const stands = tab(
        agentTerminal,
        text.agent,
        "waiting_input",
        wait("resumed_idle", 3),
      );
      await open(page, "/?section=overview", [stands]);
      const listed = row(page, agentTerminal);
      await expect(listed.locator(".waiting-title")).toHaveText(
        text.stands(text.agent),
      );
      await expect(listed.locator(".waiting-where")).toContainText(text.open);
      await shot(page, {
        path: info.outputPath(`ade-444-overview-${at}.png`),
        animations: "disabled",
        fullPage: true,
      });

      await open(page, "/", [stands]);
      const line = page.locator(
        `.project-item[data-project-id="${singleId}"] .project-item-line`,
      );
      await expect(line).toHaveText(text.cardStands);
      expect(
        await page.evaluate(() => document.documentElement.scrollWidth),
      ).toBeLessThanOrEqual(width);
      await shot(page, {
        path: info.outputPath(`ade-444-projects-${at}.png`),
        animations: "disabled",
        fullPage: true,
      });

      await open(page, `/?project=${singleId}`, [stands]);
      const overview = page.locator(".project-panel-overview");
      await expect(
        overview.locator(".ov-agent-waiting .ov-row-main"),
      ).toHaveText(text.singleStands);
      await shot(page, {
        path: info.outputPath(`ade-444-single-${at}.png`),
        animations: "disabled",
        fullPage: true,
      });
      await publishTerminal(page, tab(agentTerminal, text.agent, "running"));
      await expect(overview.locator(".ov-agent-waiting")).toHaveCount(0);
    });

    test(`the row a notice opened keeps its mark for that wait only, ${at}`, async ({
      page,
    }, info) => {
      const limit = wait("limit", 40);
      const url = `/?section=overview&waiting=${workerTerminal}&wait=${encodeURIComponent(limit.id)}`;
      await open(page, url, [
        tab(workerTerminal, text.worker, "at_limit", limit),
      ]);
      const asked = row(page, workerTerminal);
      await expect(asked.getByRole("button")).toBeFocused();
      await expect(asked).toHaveAttribute("data-from-notice", "");
      await expect(asked).toContainText(text.mark);
      const address = new URL(page.url()).searchParams;
      expect([address.has("waiting"), address.has("wait")]).toEqual([
        false,
        false,
      ]);
      await frame(page, info, "mark");
      await publishTerminal(
        page,
        tab(
          workerTerminal,
          text.worker,
          "waiting_approval",
          wait("permission", 0),
        ),
      );
      await expect(asked).toContainText(text.permission(text.worker));
      await expect(page.locator("[data-from-notice]")).toHaveCount(0);
    });

    test(`the project's card names the role that waits, ${at}`, async ({
      page,
    }, info) => {
      const lead = tab(leadTerminal, text.lead, "running");
      await open(page, "/", [
        lead,
        tab(workerTerminal, text.worker, "at_limit", wait("limit", 40), {
          position: 1,
        }),
        tab(
          agentTerminal,
          text.agent,
          "starting",
          wait("start_unconfirmed", 20),
        ),
      ]);
      const card = (id: string) =>
        page.locator(`.project-item[data-project-id="${id}"]`);
      const line = (id: string) => card(id).locator(".project-item-line");
      const dot = (id: string) => card(id).locator(".project-dot");
      await expect(line(teamId)).toHaveText(text.card);
      await expect(dot(teamId)).toHaveAttribute("data-tone", "warn");
      await expect(line(singleId)).toHaveText(text.cardStart);
      await frame(page, info, "projects");
      await publishTerminal(
        page,
        tab(agentTerminal, text.agent, "waiting_input"),
      );
      await expect(line(singleId)).toHaveText(text.cardDone);
      await expect(dot(singleId)).toHaveAttribute("data-tone", "active");
    });

    test(`a team's overview lists every role that waits, ${at}`, async ({
      page,
    }, info) => {
      await open(page, `/?project=${teamId}`, [
        tab(leadTerminal, text.lead, "waiting_approval", wait("permission", 5)),
        tab(workerTerminal, text.worker, "at_limit", wait("limit", 40), {
          position: 1,
        }),
      ]);
      const rows = page.locator(".ov-waiting .ov-agent-wait");
      await expect(rows.locator(".ov-row-main")).toHaveText([
        text.limit(text.worker),
        text.permission(text.lead),
      ]);
      await rows.first().scrollIntoViewIfNeeded();
      await frame(page, info, "team-overview");
      await publishTerminal(
        page,
        tab(leadTerminal, text.lead, "waiting_input"),
      );
      await expect(rows).toHaveCount(1);
      await rows.first().click();
      await expect(
        page.locator('.terminal-tab[aria-selected="true"]'),
      ).toHaveAttribute("data-terminal", workerTerminal);
    });

    test(`a single agent's page counts its limit and no finished turn, ${at}`, async ({
      page,
    }, info) => {
      await open(page, `/?project=${singleId}`, [
        tab(agentTerminal, text.agent, "at_limit", wait("limit", 40)),
      ]);
      const overview = page.locator(".project-panel-overview");
      await expect(
        overview.locator(".ov-agent-waiting .ov-row-main"),
      ).toHaveText(text.single);
      await frame(page, info, "single");
      await publishTerminal(
        page,
        tab(agentTerminal, text.agent, "waiting_input"),
      );
      await expect(overview.locator(".ov-agent-waiting")).toHaveCount(0);
      await expect(overview.locator(".single-agent-waiting-none")).toHaveText(
        text.none,
      );
    });
  }
