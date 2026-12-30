// ADE-523: a question that nobody answered and a role that does not read what
// happened to its tasks go up to the owner (docs/contracts/tasks.md 3.6). The
// owner answers in the row, in the section «Обзор», in the project and on the
// task's page, and a row leaves once somebody else has dealt with it.
import {
  expect,
  test,
  type Locator,
  type Page,
  type TestInfo,
} from "@playwright/test";
import {
  addControlCore,
  agentTerminal,
  controlRequests,
  leadRole,
  teamId,
  tenPending,
  waitingCore,
  workerRole,
} from "./support/control-core";
import { shot } from "./support/core-build";
import {
  bothSilent,
  leadEvents,
  leadSilent,
  manyQuestions,
  newestQuestion,
  nightRow,
  nobodyAnswers,
  oldestQuestion,
  pmRole,
} from "./support/raised-core";
import { everythingWaits, longProject } from "./support/waiting-core";

const widths = [390, 1024, 1200, 1440] as const;

const words = {
  ru: {
    noAnswer: "Лид: нет ответа уже 9 ч",
    noAnswerMinutes: "Лид: нет ответа уже 20 мин",
    noAnswerOfBoth: "Лид и ПМ: нет ответа",
    unread: "Не читают сообщения",
    unreadFailed: "Не удалось проверить, кто не читает сообщения в проекте",
    retry: "Повторить",
    worker: "Разработчик 2 не читает сообщения о своих задачах: 3",
    lead: "Лид не читает сообщения о своих задачах: 2",
    night: "night-review не читает сообщения о своих задачах: 1",
    letters: "Открыть письма",
    task: "Открыть задачу",
    card: "Ждёт вас",
    overview: "Обзор",
    questions: "Вопросы вам",
    answer: "Ответить",
    sent: "Ответ для Разработчик 2 отправлен.",
    noted: "Вопрос уже закрыт. Ваш текст сохранён в задаче как заметка.",
    closed: "Вопрос уже закрыт. Ваш текст ещё не отправлен.",
    keep: "Сохранить как заметку",
    thread: "Переписка агентов",
    askedYou: "вопрос вам",
  },
  en: {
    noAnswer: "No answer from Лид for 9 h",
    noAnswerMinutes: "No answer from Лид for 20 min",
    noAnswerOfBoth: "No answer from Лид or ПМ",
    unread: "Not reading messages",
    unreadFailed: "Could not check who is not reading messages in",
    retry: "Retry",
    worker: "Разработчик 2 does not read messages about its tasks: 3",
    lead: "Лид does not read messages about its tasks: 2",
    night: "night-review does not read messages about its tasks: 1",
    letters: "Open Letters",
    task: "Open task",
    answer: "Answer",
    noted:
      "This question is already closed. Your text is kept in the task as a note.",
    closed: "This question is already closed. Your text has not been sent.",
    keep: "Save as a note",
  },
} as const;
const ru = words.ru;
/** The widths and languages of a frame that needs no more of them. */
const views = [
  [390, "ru"],
  [1440, "ru"],
  [390, "en"],
] as const;
/** As long as the core lets a role's name be, or nearly: 80 characters. */
const longNames: Readonly<Record<string, string>> = {
  [leadRole]:
    "Ведущий разработчик платёжного шлюза, личного кабинета и мобильного приложения",
  [pmRole]:
    "Руководитель продукта и согласований с банками, магазинами и службой поддержки",
  [workerRole]:
    "Разработчик интеграций с платёжными системами и программой лояльности магазинов",
};
/** From now: `ago` counts from the worker's start, and some cases show minutes. */
const before = (minutes: number) =>
  new Date(Date.now() - minutes * 60_000).toISOString();

async function open(
  page: Page,
  {
    width = 1440,
    language = "ru",
    url = "/?section=overview",
    failing = [],
    setup = nobodyAnswers(),
  }: {
    width?: number;
    language?: keyof typeof words;
    url?: string;
    failing?: string[];
    setup?: ReturnType<typeof nobodyAnswers>;
  } = {},
) {
  await page.setViewportSize({ width, height: width === 390 ? 844 : 900 });
  setup.waiting.failing = failing;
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

const row = (page: Page, id: string) => page.locator(`[data-waiting="${id}"]`);
const opener = (page: Page, id: string) =>
  row(page, id).getByRole("button").first();
const unreadRows = (page: Page) =>
  page.locator('.waiting-kind[data-kind="unread"] [data-waiting]');
/** What the window says at its lower edge. */
const said = (page: Page) => page.locator(".notice");
const waitingCard = (page: Page) => page.locator(".ov-card.ov-waiting");
/** The window's section in the rail; the closed drawer has the same links. */
const openOverview = (page: Page) =>
  page.locator(".sections .section-link", { hasText: ru.overview }).click();
const answers = async (page: Page) =>
  (await controlRequests(page))
    .filter(({ op }) => op === "mail.send")
    .map(({ args }) => args);

/** Rows of the card whose words run on into those of the next one. */
async function runOn(card: Locator) {
  return card.locator(".ov-waiting-row .ov-row-main").evaluateAll((rows) =>
    rows.slice(1).flatMap((row, index) => {
      const gap =
        row.getBoundingClientRect().top -
        rows[index]!.getBoundingClientRect().bottom;
      return gap < 7 ? [`${String(gap)}: ${row.textContent}`] : [];
    }),
  );
}

/** Words of the rows that stand on two lines, and anything wider than the page. */
async function damaged(root: Locator) {
  return root.evaluate((element) => {
    const split: string[] = [];
    const walker = document.createTreeWalker(element, NodeFilter.SHOW_TEXT);
    while (walker.nextNode()) {
      const node = walker.currentNode;
      if (!node.parentElement?.getClientRects().length) continue;
      if (node.parentElement.closest("textarea, .visually-hidden")) continue;
      // A line may end after a hyphen.
      for (const word of (node.textContent ?? "").matchAll(/[^\s-]+/g)) {
        const range = document.createRange();
        range.setStart(node, word.index);
        range.setEnd(node, word.index + word[0].length);
        const tops = [...range.getClientRects()]
          .filter((rect) => rect.width > 0)
          .map((rect) => Math.round(rect.top));
        if (new Set(tops).size > 1) split.push(word[0]);
      }
    }
    const { scrollWidth } = document.documentElement;
    if (scrollWidth > window.innerWidth) split.push(`wide: ${scrollWidth}`);
    return split;
  });
}

for (const width of widths) {
  for (const language of ["ru", "en"] as const) {
    const text = words[language];
    test(`what nobody answered or read, ${language}-${String(width)}`, async ({
      page,
    }, info) => {
      const frame = async (name: string) => {
        await page.evaluate(async () => {
          await document.fonts.ready;
        });
        await shot(page, {
          path: info.outputPath(
            `ade-523-${name}-${language}-${String(width)}.png`,
          ),
          animations: "disabled",
          fullPage: true,
        });
      };
      await open(page, { width, language });
      await expect(unreadRows(page)).toHaveCount(3);
      // The one that waits longest comes first.
      await expect(opener(page, leadSilent)).toContainText(text.noAnswer);
      await expect(opener(page, bothSilent)).toContainText(text.noAnswerOfBoth);
      await expect(
        page.getByRole("heading", { name: text.unread }),
      ).toBeVisible();
      const rows = [
        [workerRole, text.worker, text.letters],
        [leadRole, text.lead, text.task],
        [nightRow, text.night, text.task],
      ] as const;
      for (const [index, [id, title, action]] of rows.entries()) {
        await expect(unreadRows(page).nth(index)).toHaveAttribute(
          "data-waiting",
          id,
        );
        await expect(row(page, id)).toContainText(title);
        await expect(row(page, id)).toContainText(action);
      }
      await expect(row(page, nightRow)).toContainText(longProject);
      await opener(page, bothSilent).click();
      await expect(row(page, bothSilent).getByRole("textbox")).toBeVisible();
      expect(await damaged(page.locator(".waiting-page"))).toEqual([]);
      await frame("overview");

      // The project's own card has the same rows.
      await page.goto(`/?project=${teamId}`);
      const card = waitingCard(page);
      await expect(card.locator(".ov-question")).toHaveCount(2);
      await expect(card).toContainText(text.noAnswerOfBoth);
      await expect(card).toContainText(text.worker);
      await expect(card).toContainText(text.lead);
      await expect(card).not.toContainText("night-review");
      expect(await damaged(card)).toEqual([]);
      expect(await runOn(card)).toEqual([]);
      await frame("project");
    });
  }
}

for (const width of [390, 1440]) {
  test(`a refused answer stays in its row, the next one takes the row away, ${String(width)}`, async ({
    page,
  }, info) => {
    await open(page, { width, failing: [`mail.send:${teamId}`] });
    await opener(page, leadSilent).click();
    const field = row(page, leadSilent).getByRole("textbox");
    const send = row(page, leadSilent).getByRole("button", {
      name: ru.answer,
      exact: true,
    });
    await field.fill("Да, проверяем до отправки.");
    await send.click();
    await expect(row(page, leadSilent).getByRole("alert")).toBeVisible();
    await expect(field).toHaveValue("Да, проверяем до отправки.");
    expect(await damaged(page.locator(".waiting-page"))).toEqual([]);
    await shot(page, {
      path: info.outputPath(`ade-523-refused-ru-${String(width)}.png`),
      animations: "disabled",
      fullPage: true,
    });

    await waitingCore(page, "recover");
    await send.click();
    await expect(said(page)).toHaveText(ru.sent);
    await expect(row(page, leadSilent)).toHaveCount(0);
    await expect(opener(page, bothSilent)).toBeFocused();
    expect((await answers(page)).at(-1)).toMatchObject({
      project_id: teamId,
      to: { kind: "role", role_id: workerRole },
      kind: "answer",
      reply_to: leadSilent,
      text: "Да, проверяем до отправки.",
    });
  });
}

for (const [width, language] of views) {
  const text = words[language];
  const name = `${language}-${String(width)}`;
  const frame = (page: Page, info: TestInfo, what: string) =>
    shot(page, {
      path: info.outputPath(`ade-523-${what}-${name}.png`),
      animations: "disabled",
      fullPage: true,
    });

  test(`who does not read could not be checked, and is asked again, ${name}`, async ({
    page,
  }, info) => {
    const setup = nobodyAnswers();
    const asked = setup.waiting.questions.find(({ id }) => id === leadSilent)!;
    asked.sent_at = before(20);
    asked.raised = { to: "owner", at: before(5) };
    await open(page, {
      width,
      language,
      setup,
      failing: [`mail.list.unread:${teamId}`],
    });
    const group = page.locator('.waiting-kind[data-kind="unread"]');
    const failed = group.getByRole("alert");
    await expect(failed).toContainText(text.unreadFailed);
    // What the other project and the other lists said stands beside it.
    await expect(unreadRows(page)).toHaveCount(1);
    await expect(opener(page, leadSilent)).toContainText(text.noAnswerMinutes);
    expect(await damaged(page.locator(".waiting-page"))).toEqual([]);
    await frame(page, info, "failed");
    await waitingCore(page, "recover");
    await failed.getByRole("button", { name: text.retry }).click();
    await expect(failed).toHaveCount(0);
    await expect(unreadRows(page)).toHaveCount(3);
  });

  test(`one role that does not read, and questions hours and minutes old, ${name}`, async ({
    page,
  }, info) => {
    const setup = nobodyAnswers();
    const { waiting } = setup;
    const asked = waiting.questions.find(({ id }) => id === bothSilent)!;
    asked.sent_at = before(20);
    asked.raised = { to: "owner", at: before(5) };
    waiting.unread = waiting.unread?.filter(
      ({ to }) => to.kind === "role" && to.role_id === workerRole,
    );
    await open(page, { width, language, setup });
    await expect(unreadRows(page)).toHaveCount(1);
    await expect(row(page, workerRole)).toContainText(text.worker);
    await expect(opener(page, leadSilent)).toContainText(text.noAnswer);
    await expect(opener(page, bothSilent)).toContainText(text.noAnswerMinutes);
    expect(await damaged(page.locator(".waiting-page"))).toEqual([]);
    await frame(page, info, "one");
  });

  test(`what is typed stays when somebody else answers first, ${name}`, async ({
    page,
  }, info) => {
    await open(page, { width, language });
    const questions = page.locator('.waiting-kind[data-kind="questions"]');
    const count = questions.locator("h3 .count");
    const kept = row(page, bothSilent);
    const field = kept.getByRole("textbox");
    const note = kept.getByRole("button", { name: text.keep, exact: true });
    await opener(page, bothSilent).click();
    await field.fill("30 дней.");
    await expect(count).toHaveText("2");

    await waitingCore(page, "settle", bothSilent);
    await expect(kept).toContainText(text.closed);
    await expect(kept).not.toContainText(text.noAnswerOfBoth);
    await expect(field).toHaveValue("30 дней.");
    await expect(field).toBeFocused();
    await expect(note).toBeVisible();
    await expect(
      kept.getByRole("button", { name: text.answer, exact: true }),
    ).toHaveCount(0);
    // It waits for nobody any more, so no number has it.
    await expect(count).toHaveText("1");
    expect(await damaged(page.locator(".waiting-page"))).toEqual([]);
    await frame(page, info, "kept");

    await opener(page, bothSilent).click();
    await expect(field).toHaveCount(0);
    await opener(page, bothSilent).click();
    await expect(field).toHaveValue("30 дней.");
    await note.click();
    await expect(said(page)).toHaveText(text.noted);
    await expect(kept).toHaveCount(0);
    expect((await answers(page)).at(-1)).toMatchObject({
      reply_to: bothSilent,
      text: "30 дней.",
    });

    // Emptied, the row of a closed question goes.
    await opener(page, leadSilent).click();
    const last = row(page, leadSilent);
    await last.getByRole("textbox").fill("Да.");
    await waitingCore(page, "settle", leadSilent);
    await expect(last).toContainText(text.closed);
    await last.getByRole("textbox").fill("");
    await expect(last).toHaveCount(0);
    await expect(questions).toHaveCount(0);
  });

  test(`the longest names stay whole, ${name}`, async ({ page }, info) => {
    const setup = nobodyAnswers();
    setup.roles = setup.roles.map((role) => ({
      ...role,
      title: longNames[role.id] ?? role.title,
    }));
    await open(page, { width, language, setup });
    await opener(page, bothSilent).click();
    for (const id of [leadRole, pmRole])
      await expect(opener(page, bothSilent)).toContainText(longNames[id]!);
    for (const id of [leadRole, workerRole])
      await expect(row(page, id)).toContainText(longNames[id]!);
    expect(await damaged(page.locator(".waiting-page"))).toEqual([]);
    await frame(page, info, "long");

    await page.goto(`/?project=${teamId}`);
    const card = waitingCard(page);
    await expect(card).toContainText(longNames[pmRole]!);
    await expect(card).toContainText(longNames[workerRole]!);
    expect(await damaged(card)).toEqual([]);
    expect(await runOn(card)).toEqual([]);
    await frame(page, info, "long-project");
  });
}

for (const language of ["ru", "en"] as const) {
  test(`an answer after somebody else's is said to be kept as a note, ${language}-390`, async ({
    page,
  }, info) => {
    const text = words[language];
    const setup = nobodyAnswers();
    setup.waiting.late = [leadSilent, bothSilent];
    await open(page, { width: 390, language, setup });
    const answer = async (question: Locator) => {
      await question.getByRole("button").first().click();
      await question.getByRole("textbox").fill("30 дней.");
      await question
        .getByRole("button", { name: text.answer, exact: true })
        .click();
      await expect(said(page)).toHaveText(text.noted);
    };
    await answer(row(page, leadSilent));
    // At once: the words leave after four seconds.
    expect(await damaged(page.locator(".notice-region"))).toEqual([]);
    await shot(page, {
      path: info.outputPath(`ade-523-noted-${language}-390.png`),
      animations: "disabled",
    });
    await expect(row(page, leadSilent)).toHaveCount(0);

    // The project's own card sends it another way.
    await page.goto(`/?project=${teamId}`);
    const asked = waitingCard(page).locator(`[data-question="${bothSilent}"]`);
    await answer(asked);
    await expect(asked).toHaveCount(0);
  });
}

test("a row leaves once somebody else answered or read it", async ({
  page,
}) => {
  await open(page);
  await expect(row(page, bothSilent)).toBeVisible();
  await waitingCore(page, "settle", bothSilent);
  await expect(row(page, bothSilent)).toHaveCount(0);
  await expect(row(page, leadSilent)).toBeVisible();

  // One of the two events is read, then the other.
  await waitingCore(page, "settle", leadEvents[0]);
  await expect(row(page, leadRole)).toContainText(
    "Лид не читает сообщения о своих задачах: 1",
  );
  await waitingCore(page, "settle", leadEvents[1]);
  await expect(row(page, leadRole)).toHaveCount(0);
  await expect(unreadRows(page)).toHaveCount(2);
});

test("a role that does not read opens Letters, one without a tab its task", async ({
  page,
}) => {
  await open(page);
  await opener(page, workerRole).click();
  await expect(
    page.locator('.terminal-tab[aria-selected="true"]'),
  ).toContainText("Разработчик 2");
  await expect(
    page.getByRole("region", { name: "Письма", exact: true }),
  ).toBeVisible();
  await page.goto("/?section=overview");
  await opener(page, nightRow).click();
  await expect(
    page.getByRole("heading", { name: "Печать накладных", exact: true }),
  ).toBeVisible();
});

test("a notice about a role that does not read leads to its row", async ({
  page,
}) => {
  await open(page, {
    url: `/?section=overview&waiting=${encodeURIComponent(nightRow)}`,
  });
  await expect(opener(page, nightRow)).toBeFocused();
  await expect(row(page, nightRow)).toHaveAttribute("data-from-notice", "");
});

test("in the project an open question keeps what is typed, and an answer moves the focus on", async ({
  page,
}) => {
  await open(page, { url: `/?project=${teamId}` });
  const list = waitingCard(page).getByRole("list", { name: ru.questions });
  await expect(list.getByRole("listitem")).toHaveCount(2);
  const asked = list.locator(`[data-question="${bothSilent}"]`);
  await asked.getByRole("button").first().click();
  const field = asked.getByRole("textbox");
  await expect(field).toBeFocused();
  await field.fill("30 дней.");

  // The list is read again as another question gets its answer elsewhere.
  await waitingCore(page, "settle", leadSilent);
  await expect(list.getByRole("listitem")).toHaveCount(1);
  await expect(field).toHaveValue("30 дней.");
  await expect(field).toBeFocused();

  await field.press("Control+Enter");
  await expect(waitingCard(page).locator(".ov-question")).toHaveCount(0);
  await expect(
    waitingCard(page).getByRole("heading", { name: ru.card }),
  ).toBeFocused();
  expect((await answers(page)).at(-1)).toMatchObject({
    to: { kind: "role", role_id: workerRole },
    kind: "answer",
    reply_to: bothSilent,
    text: "30 дней.",
  });
});

test("in the project a newer question takes neither the text nor the focus, and the overview has the same text", async ({
  page,
}) => {
  await open(page, { url: `/?project=${teamId}`, setup: manyQuestions() });
  const list = waitingCard(page).getByRole("list", { name: ru.questions });
  const asked = list.locator(`[data-question="${oldestQuestion}"]`);
  const field = asked.getByRole("textbox");
  await expect(list.getByRole("listitem")).toHaveCount(3);
  await asked.getByRole("button").first().click();
  await field.fill("Адрес в настройках.");

  // Four now, and the preview has three: the one being answered is the last.
  await waitingCore(page, "ask", newestQuestion);
  await expect(
    list.locator(`[data-question="${newestQuestion}"]`),
  ).toBeVisible();
  await expect(list.getByRole("listitem")).toHaveCount(4);
  await expect(field).toHaveValue("Адрес в настройках.");
  await expect(field).toBeFocused();

  // Folded and closed by somebody else, it still has the text.
  await asked.getByRole("button").first().click();
  await expect(field).toHaveCount(0);
  await waitingCore(page, "settle", oldestQuestion);
  await expect(asked).toContainText(ru.closed);
  await expect(waitingCard(page).locator(".ov-head .count")).toHaveText("5");

  await openOverview(page);
  await expect(row(page, oldestQuestion)).toContainText(ru.closed);
  await opener(page, oldestQuestion).click();
  await expect(row(page, oldestQuestion).getByRole("textbox")).toHaveValue(
    "Адрес в настройках.",
  );
});

test("an answer on its way goes once, also from another page, and what is typed since then stays", async ({
  page,
}) => {
  const setup = nobodyAnswers();
  setup.waiting.holdAnswer = true;
  await open(page, { url: `/?project=${teamId}`, setup });
  const asked = waitingCard(page).locator(`[data-question="${bothSilent}"]`);
  await asked.getByRole("button").first().click();
  await asked.getByRole("textbox").fill("30 дней.");
  await asked.getByRole("button", { name: ru.answer, exact: true }).click();
  await expect.poll(async () => (await answers(page)).length).toBe(1);

  // The core has not taken it yet, and the overview knows that.
  await openOverview(page);
  await opener(page, bothSilent).click();
  const there = row(page, bothSilent);
  const field = there.getByRole("textbox");
  await expect(field).toHaveValue("30 дней.");
  await expect(
    there.getByRole("button", { name: ru.answer, exact: true }),
  ).toBeDisabled();
  await field.press("Control+Enter");
  await field.fill("30 дней, а не 14.");

  await waitingCore(page, "release");
  await expect(said(page)).toHaveText(ru.sent);
  await expect(there).toContainText(ru.closed);
  await expect(field).toHaveValue("30 дней, а не 14.");
  await expect(
    there.getByRole("button", { name: ru.keep, exact: true }),
  ).toBeEnabled();
  expect((await answers(page)).map(({ text }) => text)).toEqual(["30 дней."]);
});

test("in the project a closed question with a text takes no open one's place in the preview", async ({
  page,
}) => {
  await open(page, { url: `/?project=${teamId}`, setup: manyQuestions() });
  const list = waitingCard(page).getByRole("list", { name: ru.questions });
  const asked = (id: string) => list.locator(`[data-question="${id}"]`);
  await expect(list.getByRole("listitem")).toHaveCount(3);
  await waitingCore(page, "ask", newestQuestion);
  await asked(newestQuestion).getByRole("button").first().click();
  await asked(newestQuestion).getByRole("textbox").fill("Да.");
  // Four are open, and the preview has the three newest.
  await expect(asked(oldestQuestion)).toHaveCount(0);

  await waitingCore(page, "settle", newestQuestion);
  await expect(asked(newestQuestion)).toContainText(ru.closed);
  for (const id of [bothSilent, leadSilent, oldestQuestion])
    await expect(asked(id)).toBeVisible();
});

for (const width of [390, 1440]) {
  test(`on the task's page what is typed stays when somebody else answers first, ${String(width)}`, async ({
    page,
  }) => {
    const setup = nobodyAnswers();
    setup.waiting.threadAnswers = true;
    await open(page, { width, setup });
    await opener(page, leadSilent).click();
    await row(page, leadSilent)
      .getByRole("button", { name: `${ru.task} PAY-12` })
      .click();
    const message = page
      .getByRole("list", { name: ru.thread })
      .locator(`[data-message="${leadSilent}"]`);
    const field = message.getByRole("textbox");
    await field.fill("Да, проверяем.");
    // The task is read again, with this question still open. The list of
    // questions comes before the thread, and only a new thread has the answer.
    await waitingCore(page, "settle", bothSilent);
    await expect(
      page.locator(`[data-message="${bothSilent}"]`).getByRole("textbox"),
    ).toHaveCount(0);
    await expect(
      page.locator(`[data-message="${bothSilent.slice(0, -1)}e"]`),
    ).toBeVisible();
    await expect(field).toHaveValue("Да, проверяем.");
    await expect(field).toBeFocused();

    await waitingCore(page, "settle", leadSilent);
    await expect(message).toContainText(ru.closed);
    await expect(field).toHaveValue("Да, проверяем.");
    expect(await damaged(page.locator(".task-messages"))).toEqual([]);
    await message.getByRole("button", { name: ru.keep, exact: true }).click();
    await expect(said(page)).toHaveText(ru.noted);
    await expect(field).toHaveCount(0);
    expect((await answers(page)).at(-1)).toMatchObject({
      reply_to: leadSilent,
      text: "Да, проверяем.",
    });
  });

  test(`the task's page has the answer field while the question is open, ${String(width)}`, async ({
    page,
  }, info) => {
    await open(page, { width });
    await opener(page, leadSilent).click();
    await row(page, leadSilent)
      .getByRole("button", { name: `${ru.task} PAY-12` })
      .click();
    // On a phone the parts fold, and the one with the question stands open.
    const thread = page.getByRole("list", { name: ru.thread });
    const message = thread.locator(`[data-message="${leadSilent}"]`);
    await expect(message.getByRole("textbox")).toBeVisible();
    await expect(page.locator(".task-messages")).toContainText(ru.askedYou);
    expect(await damaged(page.locator(".task-messages"))).toEqual([]);
    await message.scrollIntoViewIfNeeded();
    await shot(page, {
      path: info.outputPath(`ade-523-task-ru-${String(width)}.png`),
      animations: "disabled",
    });
    await waitingCore(page, "settle", leadSilent);
    await expect(message.getByRole("textbox")).toHaveCount(0);
    await expect(
      thread.locator(`[data-message="${bothSilent}"]`).getByRole("textbox"),
    ).toBeVisible();
  });
}

// ADE-625: in the project's card the heading of a question is the question.
const shortQuestion = "Когда закрываем PAY-12?";
const longQuestion =
  "Какой срок возврата указать на странице оплаты: 14 или 30 дней? В договоре с банком стоит 14, в оферте магазина 30, а в письмах покупателям обещан месяц. От ответа зависят текст страницы, письма о возврате и задача PAY-14, в которой считается последний день возврата.";
const shortAndLong = () => {
  const setup = nobodyAnswers();
  for (const mail of setup.waiting.questions)
    mail.text = mail.id === bothSilent ? longQuestion : shortQuestion;
  return setup;
};

for (const [width, language] of [
  ...widths.map((width) => [width, "ru"] as const),
  [390, "en"],
] as const) {
  test(`in the project a question is its own heading, ${language}-${String(width)}`, async ({
    page,
  }, info) => {
    const text = words[language];
    const frame = async (what: string) => {
      // The focus scrolls a phone's page, and its header would stand in the middle.
      await page.evaluate(() => window.scrollTo(0, 0));
      await shot(page, {
        path: info.outputPath(
          `ade-625-${what}-${language}-${String(width)}.png`,
        ),
        animations: "disabled",
        fullPage: true,
      });
    };
    await open(page, {
      width,
      language,
      url: `/?project=${teamId}`,
      setup: shortAndLong(),
    });
    const card = waitingCard(page);
    const asked = (id: string) => card.locator(`[data-question="${id}"]`);
    const questions = [
      [bothSilent, longQuestion, text.noAnswerOfBoth],
      [leadSilent, shortQuestion, text.noAnswer],
    ] as const;
    for (const [id, question, silent] of questions) {
      const head = asked(id).getByRole("button").first();
      const who = `Разработчик 2 · ${silent}`;
      // Read out once: the question, who asked and who is silent, the time.
      const said = `${question} ${who} `
        .replace(/[.*+?^${}()|[\]\\]/g, "\\$&")
        .replaceAll(" ", "\\s+");
      await expect(head).toHaveAccessibleName(new RegExp(`^${said}\\d[^?·]*$`));
      await expect(head).toHaveAccessibleDescription("");
      await expect(head.locator(".waiting-title")).toHaveText(question);
      await expect(head.locator(".waiting-where")).toHaveText(who);
    }
    expect(await damaged(card)).toEqual([]);
    expect(await runOn(card)).toEqual([]);
    await frame("closed");

    for (const [id] of questions)
      await asked(id).getByRole("button").first().click();
    await expect(card.getByRole("textbox")).toHaveCount(2);
    expect(await damaged(card)).toEqual([]);
    await frame("open");
  });
}

/** How many lines of a text are seen, and whether any of it is cut. */
const seen = (text: Locator) =>
  text.evaluate((element) => {
    const range = document.createRange();
    range.selectNodeContents(element);
    const end = element.getBoundingClientRect().bottom + 1;
    const lines = [...range.getClientRects()]
      .filter(({ width, bottom }) => width > 0 && bottom <= end)
      .map(({ bottom }) => Math.round(bottom));
    return {
      lines: new Set(lines).size,
      cut: element.scrollHeight > element.clientHeight + 1,
    };
  });

for (const width of widths) {
  test(`in the project a long question is cut after two lines and opens in full, ${String(width)}`, async ({
    page,
  }) => {
    await open(page, {
      width,
      url: `/?project=${teamId}`,
      setup: shortAndLong(),
    });
    const asked = (id: string) =>
      waitingCard(page).locator(`[data-question="${id}"]`);
    const heading = (id: string) => asked(id).locator(".waiting-title");
    await expect(heading(bothSilent)).toHaveText(longQuestion);
    expect(await seen(heading(bothSilent))).toEqual({ lines: 2, cut: true });
    expect(await seen(heading(leadSilent))).toEqual({ lines: 1, cut: false });

    await asked(bothSilent).getByRole("button").first().click();
    const whole = heading(bothSilent);
    await expect(whole).toHaveText(longQuestion);
    expect(await seen(whole)).toMatchObject({ cut: false });
  });
}

/** Rows of every kind that can name a task, with task keys all along them. */
const keysEverywhere = () => {
  const keys =
    "PAY-12, PAY-14, SHOP-4, PAY-120, PAY-1200, SHOP-15, PAY-7, PAY-160";
  const setup = nobodyAnswers();
  const { waiting } = setup;
  const { proposals, tasks, checks, terminals } = everythingWaits().waiting;
  for (const mail of waiting.questions) mail.text = `Закрыть ${keys} вместе?`;
  waiting.proposals = proposals.map((row) => ({
    ...row,
    title: keys,
    asked_by: { ...row.asked_by, label: `Лид ${keys}` },
    current_round: {
      ...row.current_round,
      description: `Нужен выбор по ${keys}.`,
      options: [{ id: "yes", label: `Закрыть ${keys}` }],
      links: [{ label: keys, url: "https://example.com/" }],
    },
  }));
  waiting.tasks.push(...tasks.map((row) => ({ ...row, title: keys })));
  waiting.checks = checks;
  waiting.terminals = terminals.map((tab) => ({
    ...tab,
    title: `${tab.title} ${keys}`,
  }));
  const input = JSON.stringify({
    questions: [
      {
        question: `Что делать с ${keys}?`,
        header: keys,
        multiSelect: false,
        options: [
          { label: `Закрыть ${keys}`, description: `Вместе с ${keys}` },
          { label: "Оставить", description: "До понедельника" },
        ],
      },
    ],
  });
  waiting.permissions[agentTerminal] = {
    request_id: "request-1",
    tool: "AskUserQuestion",
    input,
    can_allow: false,
    input_bytes: new TextEncoder().encode(input).length,
    allow_after: "answers",
  };
  setup.roles = setup.roles.map((role) => ({
    ...role,
    title: `${role.title} ${keys}`,
  }));
  setup.approvals = tenPending()
    .slice(0, 1)
    .map((row) => ({
      ...row,
      requester: { kind: "cli", session: keys.replaceAll(", ", "-") },
      subject: {
        ...row.subject,
        role_title: `Разработчик ${keys}`,
        text: `Закрой ${keys} и допиши отчёт.`,
      },
    }));
  return setup;
};

/** Where a task key stands on two lines at any of a phone's widths. */
async function brokenKeys(page: Page, root: Locator) {
  const broken = new Set<string>();
  for (let width = 430; width >= 360; width -= 5) {
    await page.setViewportSize({ width, height: 844 });
    await expect.poll(() => page.evaluate(() => window.innerWidth)).toBe(width);
    const found = await root.evaluate((element) => {
      const places: string[] = [];
      const walker = document.createTreeWalker(element, NodeFilter.SHOW_TEXT);
      while (walker.nextNode()) {
        const node = walker.currentNode;
        const parent = node.parentElement!;
        for (const key of (node.textContent ?? "").matchAll(/[A-Z]+-\d+/g)) {
          const range = document.createRange();
          range.setStart(node, key.index);
          range.setEnd(node, key.index + key[0].length);
          const tops = [...range.getClientRects()]
            .filter((rect) => rect.width > 0)
            .map((rect) => Math.round(rect.top));
          if (new Set(tops).size < 2) continue;
          const list = parent.closest("ul")?.getAttribute("aria-label");
          const named = parent.closest("[class]")?.className ?? "";
          places.push(`${list ?? ""}: ${parent.localName} in ${named}`);
        }
      }
      return places;
    });
    for (const place of found) broken.add(place);
  }
  return [...broken].sort();
}

test("a task's key stays on one line in every row of the overview, closed and open", async ({
  page,
}) => {
  await open(page, { width: 390, setup: keysEverywhere() });
  const rows = (kind: string) =>
    page.locator(`.waiting-kind[data-kind="${kind}"]`);
  for (const kind of ["unread", "moves", "merges"])
    await expect(rows(kind).locator(".ov-row").first()).toContainText("PAY-14");
  // What each of these shows once it is open.
  for (const [kind, opened] of [
    ["proposals", ".owner-pages-description"],
    ["questions", ".composer-label"],
    ["permissions", ".managed-choice-detail"],
    ["approvals", ".approval-text-body"],
  ] as const) {
    const first = rows(kind).locator(".ov-row").first();
    await expect(first).toContainText("PAY-14");
    await first.click();
    await expect(rows(kind).locator(opened).first()).toContainText("PAY-14");
  }
  expect(await brokenKeys(page, page.locator(".waiting-page"))).toEqual([]);
});

test("a task's key stays on one line in every row of the project's card, closed and open", async ({
  page,
}) => {
  await open(page, {
    width: 390,
    url: `/?project=${teamId}`,
    setup: keysEverywhere(),
  });
  const card = waitingCard(page);
  await expect(card.locator("[data-unread]").first()).toContainText("PAY-14");
  for (const [closed, opened] of [
    [".approval-row", ".approval-text-body"],
    ["[data-question] .ov-row", ".composer-label"],
  ] as const) {
    const first = card.locator(closed).first();
    await expect(first).toContainText("PAY-14");
    await first.click();
    await expect(card.locator(opened).first()).toContainText("PAY-14");
  }
  expect(await brokenKeys(page, card)).toEqual([]);
});

// ADE-549: an opened question is said once, in its heading, whole and in the
// lines it was asked in. The project's own card does not name the project.
const inLines = `${longQuestion}\n\n1. 14 дней, как в договоре.\n2. 30 дней, как в оферте.\n3. Месяц, как в письмах.`;

for (const [width, language] of views)
  test(`an opened question stands once and whole, ${language}-${String(width)}`, async ({
    page,
  }, info) => {
    const setup = nobodyAnswers();
    for (const mail of setup.waiting.questions)
      mail.text = mail.id === bothSilent ? inLines : shortQuestion;
    await open(page, { width, language, setup });
    const projectName = setup.waiting.projects.find(
      ({ id }) => id === teamId,
    )!.name;

    const check = async (place: string, card: Locator) => {
      for (const [id, question, lines, timed] of [
        [bothSilent, inLines, 4, false],
        [leadSilent, shortQuestion, 1, true],
      ] as const) {
        const asked = card.locator(`[data-waiting="${id}"]`);
        await asked.getByRole("button").first().click();
        await expect(asked.getByRole("textbox")).toBeVisible();
        const heading = asked.locator(".waiting-title");
        await expect(heading).toHaveText(question);
        const drawn = await seen(heading);
        expect(drawn.cut).toBe(false);
        expect(drawn.lines).toBeGreaterThanOrEqual(lines);
        // In a narrow row the question takes the width of the time, which goes
        // below; the project's card is narrow in a wide window too.
        const narrow = width === 390 || place === "project";
        const beside = asked.locator(".ov-row-meta");
        const below = asked.locator(".waiting-since");
        // A line that says for how long there is no answer says no time again.
        await expect(below).toHaveText(timed ? "" : /^\s*· \d/);
        await expect(asked.locator(".waiting-where")).toContainText(
          timed ? words[language].noAnswer : words[language].noAnswerOfBoth,
        );
        await expect(beside).toBeVisible({ visible: !narrow });
        if (narrow && !timed) await expect(below).toBeVisible();
        else await expect(below).toBeHidden();
        if (narrow) {
          const [title, mark] = await Promise.all(
            [heading, asked.locator(".chevron")].map((part) =>
              part.boundingBox(),
            ),
          );
          expect(mark!.x - title!.x - title!.width).toBeLessThan(12);
        }
        const said = (await asked.innerText()).split(question.slice(0, 20));
        expect(said, "the question is said once").toHaveLength(2);
      }
      // Each answer has its own line.
      const starts = await card
        .locator(`[data-waiting="${bothSilent}"] .waiting-title`)
        .evaluate((title) => {
          const walker = document.createTreeWalker(title, NodeFilter.SHOW_TEXT);
          const tops: number[] = [];
          while (walker.nextNode()) {
            const node = walker.currentNode;
            for (const at of (node.textContent ?? "").matchAll(/\d\. /g)) {
              const range = document.createRange();
              range.setStart(node, at.index);
              range.setEnd(node, at.index + 1);
              tops.push(Math.round(range.getBoundingClientRect().top));
            }
          }
          return new Set(tops).size;
        });
      expect(starts).toBe(3);
      expect(await damaged(card)).toEqual([]);
      await page.evaluate(() => window.scrollTo(0, 0));
      await shot(page, {
        path: info.outputPath(
          `ade-549-question-${place}-${language}-${String(width)}.png`,
        ),
        animations: "disabled",
        fullPage: true,
      });
    };

    await check("overview", page.locator(".waiting-page"));
    await page.goto(`/?project=${teamId}`);
    const card = waitingCard(page);
    await check("project", card);
    // The role stands above, and the button names the task.
    for (const id of [bothSilent, leadSilent]) {
      const asked = card.locator(`[data-question="${id}"]`);
      await expect(
        asked.getByRole("button", {
          name: `${words[language].task} PAY-12`,
          exact: true,
        }),
      ).toBeVisible();
      await expect(asked).not.toContainText("PAY-12 · Разработчик 2");
    }
    await expect(card.locator(".ov-question").first()).not.toContainText(
      projectName,
    );
  });
