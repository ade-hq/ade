import { expect, test, type Locator, type Page } from "@playwright/test";
import {
  addControlCore,
  controlRequests,
  teamId,
  waitingCore,
  workerRole,
} from "./support/control-core";
import { shot } from "./support/core-build";
import { leadSilent, nobodyAnswers } from "./support/raised-core";
import {
  everythingWaits,
  newProposal,
  newQuestion,
  nothingWaits,
  oldQuestion,
} from "./support/waiting-core";

const copy = {
  en: {
    overview: "Overview",
    agents: "Agents",
    proposals: "Proposals",
    questions: "Questions for you",
    answer: "Answer",
    draft: "Use a 30-day return period.",
    question: "What return period should we show on the checkout page?",
    empty:
      "When a choice is yours, the team asks here: the options and buttons to answer. No questions yet.",
  },
  ru: {
    overview: "Обзор",
    agents: "Агенты",
    proposals: "Предложения",
    questions: "Вопросы вам",
    answer: "Ответить",
    draft: "Указать срок возврата 30 дней.",
    question: "Какой срок возврата указать на странице оплаты?",
    empty:
      "Здесь команда спрашивает вас, когда выбрать должны вы: варианты и кнопки ответа. Пока вопросов нет.",
  },
} as const;

const project = `/?project=${teamId}`;
const proposalsUrl = `${project}&tab=agents&team=proposals`;
const proposals = (page: Page) => page.locator(".owner-pages");
const overview = (page: Page) => page.locator(".ov-card.ov-waiting");
const row = (area: Locator, id: string) =>
  area.locator(`[data-question="${id}"]`);
const opener = (question: Locator) => question.getByRole("button").first();

async function open(
  page: Page,
  locale: keyof typeof copy,
  setup: ReturnType<typeof nothingWaits>,
  width: number,
  url = proposalsUrl,
) {
  await page.setViewportSize({ width, height: width === 390 ? 844 : 900 });
  await addControlCore(page, {
    available: true,
    sessions: [],
    consents: [],
    ...setup,
  });
  await page.addInitScript((language) => {
    Object.assign(window, {
      __ADE_DESKTOP__: { locale: language, ownFrame: false },
    });
    localStorage.setItem("ade.ui.language.v1", language);
  }, locale);
  await page.goto(url);
  await expect(page.locator("[data-ui-ready]")).toBeVisible();
}

async function showProposals(
  page: Page,
  text: (typeof copy)[keyof typeof copy],
) {
  await page.getByRole("tab", { name: text.agents, exact: true }).click();
  await proposals(page).getByRole("link", { name: text.proposals }).click();
}

test("@webkit ADE-1204 one question and no proposal fills Proposals", async ({
  page,
}) => {
  const setup = nothingWaits();
  const question = everythingWaits().waiting.questions.find(
    ({ id }) => id === newQuestion,
  )!;
  setup.waiting.questions = [question];
  await open(page, "en", setup, 390);
  const area = proposals(page);
  await expect(row(area, newQuestion)).toBeVisible();
  await expect(area.getByText(copy.en.empty, { exact: true })).toHaveCount(0);
});

test("@webkit replies in either project view close the same question", async ({
  page,
}, info) => {
  const text = copy.en;
  const setup = nobodyAnswers();
  const fixture = everythingWaits();
  const direct = fixture.waiting.questions.find(
    ({ id }) => id === newQuestion,
  )!;
  const raised = setup.waiting.questions.find(({ id }) => id === leadSilent)!;
  setup.waiting.questions = [
    direct,
    raised,
    ...fixture.waiting.questions.filter(({ id }) => id === oldQuestion),
  ];
  setup.waiting.proposals = fixture.waiting.proposals;
  setup.waiting.failing = [`mail.send:${teamId}`];

  await open(page, "en", setup, 390, project);
  const overviewDirect = row(overview(page), newQuestion);
  await opener(overviewDirect).press("Enter");
  const overviewField = overviewDirect.getByRole("textbox");
  await expect(overviewField).toBeFocused();
  await overviewField.fill("Return within 14 days.");

  await showProposals(page, text);
  const proposedDirect = row(proposals(page), newQuestion);
  const proposedRaised = row(proposals(page), leadSilent);
  await expect(proposedDirect).toBeVisible();
  await expect(proposedRaised).toBeVisible();
  await opener(proposedRaised).click();
  await expect(
    proposedRaised.locator('button[data-opens="PAY-12"]'),
  ).toBeVisible();
  await opener(proposedRaised).click();
  await expect(row(proposals(page), oldQuestion)).toHaveCount(0);
  const proposal = fixture.waiting.proposals.find(
    ({ id }) => id === newProposal,
  )!;
  await expect(
    proposals(page).getByText(proposal.title, { exact: true }),
  ).toHaveCount(1);
  await opener(proposedDirect).press("Enter");
  const field = proposedDirect.getByRole("textbox");
  await expect(field).toBeFocused();
  await expect(field).toHaveValue("Return within 14 days.");

  await field.fill(text.draft);
  await field.press("Control+Enter");
  await expect(proposedDirect.getByRole("alert")).toBeVisible();
  await expect(field).toHaveValue(text.draft);
  await shot(page, {
    path: info.outputPath("ade-1204-en-390-reply-refused.png"),
    animations: "disabled",
  });

  const showOverview = () =>
    page.getByRole("tab", { name: text.overview, exact: true }).click();
  await showOverview();
  await expect(overviewField).toHaveValue(text.draft);
  await showProposals(page, text);
  await opener(proposedDirect).press("Enter");
  await expect(field).toHaveValue(text.draft);
  await waitingCore(page, "recover");
  await field.press("Control+Enter");
  await expect(proposedDirect).toHaveCount(0);
  await expect(opener(proposedRaised)).toBeFocused();

  await showOverview();
  await expect(overviewDirect).toHaveCount(0);
  const overviewRaised = row(overview(page), leadSilent);
  await opener(overviewRaised).press("Enter");
  const otherField = overviewRaised.getByRole("textbox");
  const otherAnswer = "Check the expiry date before submitting the form.";
  await otherField.fill(otherAnswer);
  await otherField.press("Control+Enter");
  await expect(overviewRaised).toHaveCount(0);

  await showProposals(page, text);
  await expect(proposedRaised).toHaveCount(0);
  await expect(
    proposals(page).getByText(proposal.title, { exact: true }),
  ).toHaveCount(1);
  const sent = (await controlRequests(page))
    .filter(({ op }) => op === "mail.send")
    .map(({ args }) => args);
  expect(sent).toHaveLength(2);
  expect(sent).toMatchObject([
    {
      project_id: teamId,
      kind: "answer",
      reply_to: newQuestion,
      text: text.draft,
      to: { kind: "role", role_id: workerRole },
    },
    {
      project_id: teamId,
      kind: "answer",
      reply_to: leadSilent,
      task_id: raised.task_id,
      text: otherAnswer,
      to: { kind: "role", role_id: workerRole },
    },
  ]);
});

test("a failed question read does not make Proposals look empty", async ({
  page,
}) => {
  const setup = nothingWaits();
  setup.waiting.later = everythingWaits().waiting.questions;
  setup.waiting.failing = [`mail.list:${teamId}`];
  await open(page, "en", setup, 1440);
  const alert = proposals(page).getByRole("alert");
  const empty = proposals(page).getByText(copy.en.empty, { exact: true });
  await expect(alert).toContainText("Could not load this view.");
  await expect(empty).toHaveCount(0);
  await waitingCore(page, "recover");
  await alert.getByRole("button", { name: "Retry", exact: true }).click();
  await expect(alert).toHaveCount(0);
  await expect(empty).toBeVisible();
  await waitingCore(page, "ask", newQuestion);
  await expect(row(proposals(page), newQuestion)).toBeVisible();
  await expect(empty).toHaveCount(0);
});

for (const locale of ["en", "ru"] as const) {
  for (const width of [390, 1440]) {
    test(`@webkit project question frames in ${locale} at ${width}px`, async ({
      page,
    }, info) => {
      const text = copy[locale];
      const setup = nothingWaits();
      setup.waiting.questions = everythingWaits().waiting.questions.map(
        (mail) =>
          mail.id === newQuestion ? { ...mail, text: text.question } : mail,
      );
      await open(page, locale, setup, width);
      const records = proposals(page);
      const question = row(records, newQuestion);
      const frame = (state: string) =>
        shot(page, {
          path: info.outputPath(`ade-1204-${locale}-${width}-${state}.png`),
          animations: "disabled",
        });

      await expect(
        records.getByRole("list", { name: text.questions }),
      ).toBeVisible();
      await expect(question).toContainText(text.question);
      await expect(records.getByText(text.empty, { exact: true })).toHaveCount(
        0,
      );
      await opener(question).click();
      await question.getByRole("textbox").fill(text.draft);
      await question.scrollIntoViewIfNeeded();
      await expect(
        question.getByRole("button", { name: text.answer, exact: true }),
      ).toBeInViewport();
      expect(
        await records.evaluate(
          (element) => element.scrollWidth <= element.clientWidth + 1,
        ),
      ).toBe(true);
      await frame("proposals-question");

      const overviewTab = page.getByRole("tab", {
        name: text.overview,
        exact: true,
      });
      await overviewTab.click();
      const overviewQuestion = row(overview(page), newQuestion);
      await opener(overviewQuestion).click();
      await expect(overviewQuestion.getByRole("textbox")).toHaveValue(
        text.draft,
      );
      await overviewQuestion.scrollIntoViewIfNeeded();
      await expect(
        overviewQuestion.getByRole("button", {
          name: text.answer,
          exact: true,
        }),
      ).toBeInViewport();
      await frame("overview-question");

      await showProposals(page, text);
      await opener(question).click();
      await question.getByRole("textbox").press("Control+Enter");
      await expect(question).toHaveCount(0);
      await expect(
        records.getByText(text.empty, { exact: true }),
      ).toBeVisible();
      await expect(
        records.getByRole("link", { name: text.proposals }),
      ).toBeFocused();
      await frame("proposals-answered");
    });
  }
}
