import { expect, test, type Locator, type Page } from "@playwright/test";
import type { Common_Terminal } from "../src/ipc/wire.generated";
import {
  addControlCore,
  agentTerminal,
  leadRole,
  nightAccount,
  publishTerminal,
  singleId,
  teamId,
  terminals,
  workerTerminal,
} from "./support/control-core";
import { shot } from "./support/core-build";
import { nothingWaits } from "./support/waiting-core";

const copy = {
  ru: {
    two: "Агенты ждут: 2",
    three: "Агенты ждут: 3",
    openTerminal: "Открыть терминал",
    list: "Лимит Claude Code исчерпан, время сброса неизвестно. Письма ждут, adehq проверяет сам. Можно продолжить и раньше, во вкладке агента.",
    manualList:
      "Лимит Claude Code исчерпан, время сброса неизвестно. Письма ждут. Продолжите сами, во вкладке агента.",
    tab: "Когда сбросится лимит Claude Code, неизвестно. Письма ждут, adehq проверяет сам.",
    manualTab:
      "Когда сбросится лимит Claude Code, неизвестно. Письма ждут. Продолжите в этой вкладке сами.",
  },
  en: {
    two: "Agents waiting: 2",
    three: "Agents waiting: 3",
    openTerminal: "Open terminal",
    list: "The Claude Code limit is used up and its reset time is unknown. Letters are waiting, and adehq keeps checking. You can also go on earlier, in the agent's tab.",
    manualList:
      "The Claude Code limit is used up and its reset time is unknown. Letters are waiting. Go on yourself, in the agent's tab.",
    tab: "It is unknown when the Claude Code limit resets. Letters are waiting, and adehq keeps checking.",
    manualTab:
      "It is unknown when the Claude Code limit resets. Letters are waiting. Continue in this tab yourself.",
  },
} as const;

const worker = terminals.find(({ id }) => id === workerTerminal)!;
const solo = terminals.find(({ id }) => id === agentTerminal)!;
const otherWorker = "01a254bc-f780-7002-8002-5eed00000108";
const otherAccount = "01a254bc-f780-7002-8002-5eed00000109";

function waiting(terminal: Common_Terminal, since: string): Common_Terminal {
  return {
    ...terminal,
    unread_mail: true,
    unread_mail_count: 1,
    agent: { ...terminal.agent!, state: "at_limit", state_since: since },
    waits: { reason: "limit", id: "limit_undated:1:1000", since },
  };
}

function manual(terminal: Common_Terminal): Common_Terminal {
  return {
    ...terminal,
    waits: { ...terminal.waits!, id: "limit_undated:manual:1:1000" },
  };
}

async function open(
  page: Page,
  width: number,
  language: keyof typeof copy,
  rows: Common_Terminal[],
  url: string,
) {
  await page.setViewportSize({ width, height: width === 390 ? 844 : 900 });
  const setup = nothingWaits();
  setup.waiting.terminals = rows;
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
}

async function expectAdviceFits(advice: Locator, message: string) {
  const [scrollWidth, clientWidth] = await advice.evaluate(async (element) => {
    await document.fonts.ready;
    return [element.scrollWidth, element.clientWidth];
  });
  expect.soft(scrollWidth, message).toBeLessThanOrEqual(clientWidth);
  await expect.soft(advice, message).toHaveCSS("text-overflow", "clip");
}

for (const width of [390, 1200] as const) {
  for (const language of ["ru", "en"] as const) {
    const words = copy[language];
    test(`ADE-1081 project groups undated limits at ${width} ${language}`, async ({
      page,
    }, info) => {
      const earlier = new Date(Date.now() - 120_000).toISOString();
      const later = new Date(Date.now() - 60_000).toISOString();
      const first = waiting(worker, earlier);
      const second = waiting(
        {
          ...worker,
          id: otherWorker,
          title: "Lead",
          agent: { ...worker.agent!, role_id: leadRole },
        },
        later,
      );
      const separate = waiting(
        {
          ...worker,
          id: otherAccount,
          title: "Reviewer",
          accounts: worker.accounts!.map((account) => ({
            ...account,
            account_id: nightAccount,
          })),
        },
        later,
      );
      await open(
        page,
        width,
        language,
        [second, separate, first, waiting(solo, later)],
        "/?section=overview",
      );
      await expect(page.getByText(words.three, { exact: true })).toBeVisible();

      await page.goto(`/?project=${teamId}&tab=overview`);
      const card = page.locator("section.ov-waiting:visible");
      const rows = card.locator(".ov-agent-wait");
      await expect(rows).toHaveCount(2);
      await expect(card.locator(".ov-head .count")).toHaveText("2");
      const group = rows.filter({ hasText: words.two });
      await expect(group.getByText(words.two, { exact: true })).toBeVisible();
      await expect(group.getByText(words.list, { exact: true })).toBeVisible();
      const reviewer = rows.filter({ hasText: "Reviewer" });
      await expect(
        reviewer.getByText("Reviewer", { exact: true }),
      ).toBeVisible();
      await expect(
        reviewer.getByText(words.list, { exact: true }),
      ).toBeVisible();
      for (const [row, title] of [
        [group, words.two],
        [reviewer, "Reviewer"],
      ] as const) {
        const text = await row.locator(".ov-row-main").boundingBox();
        const open = await row
          .getByText(words.openTerminal, { exact: true })
          .boundingBox();
        expect
          .soft(open!.y, title)
          .toBeGreaterThanOrEqual(text!.y + text!.height);
        expect.soft(open!.x, title).toBeCloseTo(text!.x, 0);
      }

      if (language === "ru" && width === 390)
        await shot(page, {
          path: info.outputPath("ade-1081-project-ru-390.png"),
          animations: "disabled",
        });

      await publishTerminal(page, manual(first));
      await publishTerminal(page, manual(second));
      await expect(
        group.getByText(words.manualList, { exact: true }),
      ).toBeVisible();
      await group.click();
      await expect(
        page.locator('.terminal-tab[aria-selected="true"]'),
      ).toHaveAttribute("data-terminal", workerTerminal);
    });
  }
}

for (const width of [390, 1024, 1200] as const) {
  for (const language of ["ru", "en"] as const) {
    const words = copy[language];
    test(`ADE-1081 single agent gives the tab advice at ${width} ${language}`, async ({
      page,
    }, info) => {
      const atLimit = waiting(solo, new Date().toISOString());
      await open(page, width, language, [atLimit], `/?project=${singleId}`);
      const card = page.locator("section.ov-agent-waiting:visible");
      const advice = card.locator(".ov-waiting-row .ov-row-main");
      await expect(card.getByText(words.tab, { exact: true })).toBeVisible();
      await expect(card.getByText(solo.title, { exact: true })).toHaveCount(0);
      if (width !== 390)
        await expectAdviceFits(advice, "The advice with a reader fits");

      if (language === "ru")
        await shot(page, {
          path: info.outputPath(`ade-1081-agent-ru-${width}.png`),
          animations: "disabled",
        });

      await publishTerminal(page, manual(atLimit));
      await expect(
        card.getByText(words.manualTab, { exact: true }),
      ).toBeVisible();
      if (width !== 390)
        await expectAdviceFits(advice, "The advice without a reader fits");
    });
  }
}

test(
  "ADE-1081 the stopped agent's undated wait leaves both project cards",
  { tag: ["@chromium", "@nightly-webkit"] },
  async ({ page }, info) => {
    async function capture(scene: string) {
      for (const width of [390, 1200]) {
        await page.setViewportSize({
          width,
          height: width === 390 ? 844 : 900,
        });
        await shot(page, {
          path: info.outputPath(`ade-1081-stopped-${scene}-ru-${width}.png`),
          animations: "disabled",
        });
      }
      await page.setViewportSize({ width: 390, height: 844 });
    }
    const since = new Date().toISOString();
    const inTeam = waiting(worker, since);
    const alone = waiting(solo, since);
    const stopped = (terminal: Common_Terminal): Common_Terminal => ({
      ...terminal,
      state: "exited",
      process: null,
      agent: { ...terminal.agent!, state: "ended", state_since: since },
      waits: undefined,
    });

    await open(
      page,
      390,
      "ru",
      [inTeam, alone],
      `/?project=${teamId}&tab=overview`,
    );
    const accountRow = page.locator("section.ov-waiting [data-account-wait]");
    await expect(
      accountRow.getByText(copy.ru.list, { exact: true }),
    ).toBeVisible();
    await publishTerminal(page, stopped(inTeam));
    await expect(accountRow).toHaveCount(0);
    await capture("project");

    await page.goto(`/?project=${singleId}`);
    const advice = page.locator(
      "section.ov-agent-waiting [data-wrap-wait-text]",
    );
    await expect(advice.getByText(copy.ru.tab, { exact: true })).toBeVisible();
    await publishTerminal(page, stopped(alone));
    await expect(advice).toHaveCount(0);
    await capture("single");
  },
);
