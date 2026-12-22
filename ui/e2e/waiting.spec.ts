// ADE-441: «Обзор» lists what waits for the owner in every project, and the
// left panel counts it. The rows are read from their own sources and
// answered through them, so an answer given in another window takes the row
// away here too, and a source that does not answer says so in its place.
import { expect, test, type Page } from "@playwright/test";
import { shot } from "./support/core-build";
import {
  addControlCore,
  agentTerminal,
  controlRequests,
  singleId,
  teamId,
  waitingCore,
  workerRole,
  workerTerminal,
} from "./support/control-core";
import {
  everythingWaits,
  longTitle,
  longTitleWaits,
  newProposal,
  newQuestion,
  nothingWaits,
  oldProposal,
  oldQuestion,
  readyTask,
  singleProposal,
  sourceFails,
  storeId,
} from "./support/waiting-core";

const widths = [390, 1024, 1200, 1440] as const;
const languages = ["ru", "en"] as const;
type Language = (typeof languages)[number];

const labels = {
  ru: {
    overview: "Обзор",
    nothing: "Ничего не ждёт",
    proposalsFailed: "Не удалось прочитать предложения проекта «Склад».",
    approvalsFailed: "Не удалось прочитать запросы на разрешение.",
    retry: "Повторить",
    count: (count: number) => `Ждёт вас: ${String(count)}`,
    countFailed: (count: number) =>
      `Ждёт вас: ${String(count)}. Прочитать удалось не всё.`,
    agents: "Агенты",
  },
  en: {
    overview: "Overview",
    nothing: "Nothing waiting",
    proposalsFailed: "Could not read the proposals of “Склад”.",
    approvalsFailed: "Could not read the approval requests.",
    retry: "Retry",
    count: (count: number) => `Waiting for you: ${String(count)}`,
    countFailed: (count: number) =>
      `Waiting for you: ${String(count)}. Not everything could be read.`,
    agents: "Agents",
  },
};

async function open(
  page: Page,
  setup: ReturnType<typeof nothingWaits>,
  {
    width = 1440,
    language = "ru",
    url = "/?section=overview",
  }: { width?: number; language?: Language; url?: string } = {},
) {
  await page.setViewportSize({ width, height: width === 390 ? 844 : 900 });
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

const kind = (page: Page, name: string) =>
  page.locator(`.waiting-kind[data-kind="${name}"]`);
const row = (page: Page, id: string) => page.locator(`[data-waiting="${id}"]`);
const order = (page: Page, name: string) =>
  kind(page, name)
    .locator("[data-waiting]")
    .evaluateAll((rows) => rows.map((item) => item.dataset.waiting));
/** The count in the left panel, as it is read out. */
const railCount = (page: Page) =>
  page.locator(".workspace > .sections .section-count .visually-hidden");

async function noSideScroll(page: Page, width: number) {
  expect(
    await page.evaluate(() => document.documentElement.scrollWidth),
  ).toBeLessThanOrEqual(width);
}

for (const width of widths) {
  for (const language of languages) {
    const text = labels[language];
    const at = `${language}-${String(width)}`;
    const frame = async (
      page: Page,
      info: { outputPath(name: string): string },
      name: string,
      fullPage = true,
    ) => {
      await noSideScroll(page, width);
      await page.evaluate(() => document.fonts.ready);
      await shot(page, {
        path: info.outputPath(`ade-441-${name}-${at}.png`),
        animations: "disabled",
        fullPage,
      });
    };

    test(`everything that waits over the projects, ${at}`, async ({
      page,
    }, info) => {
      await open(page, everythingWaits(), { width, language });
      await expect(kind(page, "merges").locator("[data-waiting]")).toHaveCount(
        1,
      );
      await expect(
        page.locator(".waiting-page [data-waiting], .waiting-page .approval"),
      ).toHaveCount(9);
      await frame(page, info, "list-two-projects");
      await row(page, oldProposal).getByRole("button").first().click();
      await expect(
        row(page, oldProposal).locator(".owner-page-card"),
      ).toBeVisible();
      await frame(page, info, "list-proposal-open");
      await row(page, oldProposal).getByRole("button").first().click();
      await row(page, agentTerminal).getByRole("button").first().click();
      await expect(
        row(page, agentTerminal).locator(".managed-approval pre"),
      ).toContainText("npm run build");
      await frame(page, info, "list-permission-open");
      if (width >= 1200) return;
      // The panel is behind the menu button here.
      await page.locator(".topbar-menu").click();
      await expect(
        page.locator("dialog.drawer[open] .section-count .visually-hidden"),
      ).toHaveText(text.count(9));
      await frame(page, info, "menu-two-projects", false);
    });

    test(`a source that does not answer, ${at}`, async ({ page }, info) => {
      await open(page, sourceFails(), { width, language });
      await expect(kind(page, "proposals").getByRole("alert")).toContainText(
        text.proposalsFailed,
      );
      await expect(kind(page, "approvals").getByRole("alert")).toContainText(
        text.approvalsFailed,
      );
      await expect(kind(page, "merges").locator("[data-waiting]")).toHaveCount(
        1,
      );
      await expect(page.locator(".waiting-page")).not.toContainText(
        text.nothing,
      );
      await frame(page, info, "list-source-failed");
    });

    test(`nothing waits, ${at}`, async ({ page }, info) => {
      await open(page, nothingWaits(), { width, language });
      await expect(page.locator(".section-empty")).toContainText(text.nothing);
      await expect(page.locator(".section-count")).toHaveCount(0);
      await frame(page, info, "list-empty");
    });

    test(`the row a notice opens, ${at}`, async ({ page }, info) => {
      await open(page, everythingWaits(), {
        width,
        language,
        url: `/?section=overview&waiting=${newQuestion}`,
      });
      await expect(row(page, newQuestion).getByRole("textbox")).toBeVisible();
      await expect(
        row(page, newQuestion).getByRole("button").first(),
      ).toBeFocused();
      await expect(row(page, newQuestion)).toBeInViewport();
      // The address lets go of the row, so a reload does not open it again.
      expect(new URL(page.url()).searchParams.has("waiting")).toBe(false);
      await frame(page, info, "list-from-notice");
    });

    test(`a proposal in a project with one agent, ${at}`, async ({
      page,
    }, info) => {
      await open(page, everythingWaits(), {
        width,
        language,
        url: `/?project=${singleId}`,
      });
      await expect(row(page, singleProposal)).toBeVisible();
      await expect(row(page, newProposal)).toHaveCount(0);
      await expect(
        page.getByRole("tab", { name: text.agents, exact: true }),
      ).toHaveCount(0);
      await frame(page, info, "project-one-agent");
    });

    test(`a very long title, ${at}`, async ({ page }, info) => {
      await open(page, longTitleWaits(), { width, language });
      const button = row(page, oldProposal).getByRole("button").first();
      await expect(button).toHaveAttribute("title", longTitle);
      await button.click();
      await expect(
        row(page, oldProposal).getByRole("heading", { name: longTitle }),
      ).toBeVisible();
      await frame(page, info, "list-long-title");
    });
  }
}

test("the oldest comes first, each row names its project, and the panel counts the rows", async ({
  page,
}) => {
  await open(page, everythingWaits());
  await expect(railCount(page)).toHaveText(labels.ru.count(9));
  expect(await order(page, "proposals")).toEqual([
    oldProposal,
    singleProposal,
    newProposal,
  ]);
  expect(await order(page, "questions")).toEqual([oldQuestion, newQuestion]);
  // The task whose check has not passed is not offered.
  expect(await order(page, "merges")).toEqual([readyTask]);
  await expect(row(page, oldProposal)).toContainText("Склад");
  await expect(row(page, singleProposal)).toContainText("Сайт");
  await expect(row(page, newQuestion)).toContainText("Платёжный шлюз");
  await expect(row(page, workerTerminal)).toContainText("Платёжный шлюз");
  await expect(row(page, readyTask)).toContainText("Платёжный шлюз");
  await expect(row(page, agentTerminal)).toContainText("Агент");
  await expect(row(page, agentTerminal)).toContainText("Сайт");
  await expect(page.locator(".approval-project")).toHaveText("Платёжный шлюз");
  // The link keeps the section's own name.
  await expect(
    page
      .locator(".workspace > .sections")
      .getByRole("link", { name: labels.ru.overview, exact: true }),
  ).toBeVisible();
});

test("an answer given in another window takes the row away here", async ({
  page,
}) => {
  await open(page, everythingWaits());
  await expect(railCount(page)).toHaveText(labels.ru.count(9));
  await waitingCore(page, "answer", newProposal);
  await expect(row(page, newProposal)).toHaveCount(0);
  await waitingCore(page, "answer", oldQuestion);
  await expect(row(page, oldQuestion)).toHaveCount(0);
  await expect(railCount(page)).toHaveText(labels.ru.count(7));
});

test("a question is answered in place, and the next row takes the focus", async ({
  page,
}) => {
  await open(page, everythingWaits());
  const asked = row(page, oldQuestion);
  await asked.getByRole("button").first().click();
  await asked.getByRole("textbox").fill("Да, печать нужна.");
  await asked.getByRole("textbox").press("Control+Enter");
  await expect(asked).toHaveCount(0);
  await expect(row(page, newQuestion).getByRole("button")).toBeFocused();
  await expect(railCount(page)).toHaveText(labels.ru.count(8));
  const sent = await controlRequests(page);
  expect(sent.filter(({ op }) => op === "mail.send")).toEqual([
    {
      op: "mail.send",
      args: {
        project_id: storeId,
        to: { kind: "role", role_id: workerRole },
        kind: "answer",
        text: "Да, печать нужна.",
        reply_to: oldQuestion,
      },
    },
  ]);
});

test("a proposal is answered in place", async ({ page }) => {
  await open(page, everythingWaits());
  const asked = row(page, oldProposal);
  await asked.getByRole("button").first().click();
  await asked.getByRole("button", { name: "Согласен", exact: true }).click();
  await asked
    .getByRole("button", { name: "Записать ответ", exact: true })
    .click();
  await expect(asked).toHaveCount(0);
  await expect(railCount(page)).toHaveText(labels.ru.count(8));
  const sent = await controlRequests(page);
  expect(sent.filter(({ op }) => op === "proposal.verdict")).toEqual([
    {
      op: "proposal.verdict",
      args: {
        project_id: storeId,
        proposal_id: oldProposal,
        round: 1,
        expected_verdict_revision: 0,
        option_id: "yes",
        words: "",
      },
    },
  ]);
});

test("a role's permission request is answered in place", async ({ page }) => {
  await open(page, everythingWaits());
  const asked = row(page, agentTerminal);
  await asked.getByRole("button").first().click();
  await asked
    .getByRole("button", { name: "Разрешить один раз", exact: true })
    .click();
  await expect(asked).toHaveCount(0);
  await expect(railCount(page)).toHaveText(labels.ru.count(8));
  const sent = await controlRequests(page);
  expect(sent.filter(({ op }) => op === "dialogue.turn")).toEqual([
    {
      op: "dialogue.turn",
      args: {
        terminal_id: agentTerminal,
        expect_generation: 1,
        action: { kind: "decide", request_id: "request-1", allow: true },
      },
    },
  ]);
});

test("a permission request opens its dialogue, and an answer there takes the row away", async ({
  page,
}) => {
  await open(page, everythingWaits());
  const asked = row(page, agentTerminal);
  await asked.getByRole("button").first().click();
  await asked
    .getByRole("button", { name: "Открыть диалог", exact: true })
    .click();
  await expect
    .poll(() => new URL(page.url()).searchParams.get("project"))
    .toBe(singleId);
  await waitingCore(page, "answer", agentTerminal);
  await expect(railCount(page)).toHaveText(labels.ru.count(8));
  await page
    .locator(".workspace > .sections")
    .getByRole("link", { name: labels.ru.overview, exact: true })
    .click();
  await expect(row(page, newProposal)).toBeVisible();
  await expect(asked).toHaveCount(0);
});

test("a project with one agent answers its proposal on its own page", async ({
  page,
}) => {
  await open(page, everythingWaits(), { url: `/?project=${singleId}` });
  const asked = row(page, singleProposal);
  await asked.getByRole("button").first().click();
  await asked.getByRole("button", { name: "Согласен", exact: true }).click();
  await asked
    .getByRole("button", { name: "Записать ответ", exact: true })
    .click();
  await expect(asked).toHaveCount(0);
  await expect(railCount(page)).toHaveText(labels.ru.count(8));
});

test("a source that failed marks the count and reads again on demand", async ({
  page,
}) => {
  await open(page, sourceFails());
  // Seven of the nine: the store's proposal and the approval are missing.
  await expect(railCount(page)).toHaveText(labels.ru.countFailed(7));
  await waitingCore(page, "recover");
  for (const name of ["proposals", "approvals"]) {
    await kind(page, name)
      .getByRole("button", { name: labels.ru.retry, exact: true })
      .click();
    await expect(kind(page, name).getByRole("alert")).toHaveCount(0);
  }
  await expect(row(page, oldProposal)).toBeVisible();
  await expect(railCount(page)).toHaveText(labels.ru.count(9));
});

test("a change ready to merge opens its task, a blocked move its terminal", async ({
  page,
}) => {
  await open(page, everythingWaits());
  await row(page, readyTask).getByRole("button").click();
  await expect(
    page.getByRole("heading", { name: "Проверка срока карты", exact: true }),
  ).toBeVisible();
  await page
    .locator(".workspace > .sections")
    .getByRole("link", { name: labels.ru.overview, exact: true })
    .click();
  await row(page, workerTerminal).getByRole("button").click();
  await expect
    .poll(() => new URL(page.url()).searchParams.get("tab"))
    .toBe("terminals");
  expect(new URL(page.url()).searchParams.get("project")).toBe(teamId);
});
