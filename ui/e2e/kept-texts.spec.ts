// ADE-696: a phone unloads a page in the background, and a page of an older build
// loads itself again. What a person had typed and not sent is there afterwards.
import { expect, test, type Locator, type Page } from "@playwright/test";
import {
  addControlCore,
  agentTerminal,
  teamId,
  terminals,
  workerTerminal,
} from "./support/control-core";
import { everythingWaits } from "./support/waiting-core";

const question = "Какой платёжный сервис подключить к форме?";
const input = JSON.stringify({
  questions: [
    {
      question,
      header: "Сервис",
      multiSelect: false,
      options: [
        { label: "Northbank", description: "Только карты" },
        { label: "Paylane", description: "Карты и переводы" },
      ],
    },
  ],
});

/** The team's agent runs, and the single project's one asks a question. */
function oneQuestion() {
  const setup = everythingWaits();
  Object.assign(setup.waiting, { proposals: [], questions: [], tasks: [] });
  setup.approvals = [];
  setup.waiting.terminals = setup.waiting.terminals.map(
    (tab) =>
      terminals.find(({ id }) => id === tab.id && id === workerTerminal) ?? tab,
  );
  setup.waiting.permissions[agentTerminal] = {
    request_id: "request-1",
    tool: "AskUserQuestion",
    input,
    can_allow: false,
    input_bytes: new TextEncoder().encode(input).length,
    allow_after: "answers",
  };
  return setup;
}

const button = (within: Page | Locator, name: string) =>
  within.getByRole("button", { name, exact: true });

test.use({ locale: "ru-RU", viewport: { width: 390, height: 844 } });

// Chromium: it checks storage, not looks, touch or focus.
test(
  "typed text is there when the page is loaded again, until it is sent or cancelled",
  { tag: "@chromium" },
  async ({ page }) => {
    await addControlCore(page, {
      available: true,
      sessions: [],
      consents: [],
      handoverFiles: [],
      ...oneQuestion(),
    });
    const ready = () => expect(page.locator("[data-ui-ready]")).toBeVisible();
    const visit = async (path: string) => {
      await page.goto(path);
      await ready();
    };
    const loadAgain = async () => {
      await page.reload();
      await ready();
    };

    await test.step("the answer to an agent's question", async () => {
      const row = page.locator(`[data-waiting="${agentTerminal}"]`);
      const request = row.locator(".managed-approval");
      const own = request.getByRole("radio", { name: "Свой ответ" });
      const words = request.getByRole("textbox", {
        name: `Свой ответ на вопрос «${question}»`,
      });
      const openRow = async () => {
        await row.getByRole("button").first().click();
        await expect(own).toBeVisible();
      };
      await visit("/?section=overview");
      await openRow();
      await own.check();
      await words.fill("Paylane, сначала в песочнице");
      await loadAgain();
      await openRow();
      await expect(own).toBeChecked();
      await expect(words).toHaveValue("Paylane, сначала в песочнице");

      await button(request, "Ответить").click();
      await expect(row).toHaveCount(0);
      await expect
        .poll(() =>
          page.evaluate(() =>
            Object.keys(sessionStorage).filter((key) =>
              key.startsWith("ade.answers."),
            ),
          ),
        )
        .toEqual([]);
      // The page's core starts anew with the page and asks once more.
      await loadAgain();
      await openRow();
      await expect(own).not.toBeChecked();
    });

    await test.step("the first message of a role", async () => {
      const panel = page.getByRole("tabpanel", { name: "Агенты" });
      const form = panel.getByRole("form", { name: "Добавить роль" });
      const task = form.getByLabel("Первое задание", { exact: true });
      await visit(`/?project=${teamId}&tab=agents`);
      await button(panel, "Добавить роль").click();
      await task.fill("Сверь выгрузку за декабрь с отчётом.");
      await loadAgain();
      await expect(task).toHaveValue("Сверь выгрузку за декабрь с отчётом.");

      await button(form, "Отмена").click();
      await loadAgain();
      await expect(button(panel, "Добавить роль")).toBeVisible();
      await expect(form).toHaveCount(0);
    });

    await test.step("a new task on the board", async () => {
      const form = page.locator(".board-form");
      const title = form.getByRole("textbox", { name: "Название" });
      const body = form.getByRole("textbox", { name: "Описание" });
      await visit(`/?project=${teamId}&tab=tasks`);
      await button(page, "Новая задача").click();
      await title.fill("Проверить текст квитанции");
      await body.fill("Уточнить дату возврата.");
      await loadAgain();
      await expect(title).toHaveValue("Проверить текст квитанции");
      await expect(body).toHaveValue("Уточнить дату возврата.");

      await button(form, "Отмена").click();
      await loadAgain();
      await expect(button(page, "Новая задача")).toBeVisible();
      await expect(form).toHaveCount(0);
    });

    await test.step("the note of a handover", async () => {
      const header = page.locator(".project-terminals .role-tab-header");
      const form = header.getByRole("form", { name: "Заменить агента" });
      const note = form.getByRole("textbox", {
        name: "Что передать дополнительно",
      });
      await visit(
        `/?project=${teamId}&tab=terminals&terminal=${workerTerminal}`,
      );
      await button(header, "Ещё действия").click();
      await button(header, "Заменить агента, модель или аккаунт…").click();
      await form
        .getByRole("radio", { name: "Новая сессия с передачей контекста" })
        .check();
      await note.fill("Сначала проверить выгрузку за декабрь.");
      await loadAgain();
      await expect(note).toHaveValue("Сначала проверить выгрузку за декабрь.");

      await button(form, "Отмена").click();
      await loadAgain();
      await expect(button(header, "Ещё действия")).toBeVisible();
      await expect(form).toHaveCount(0);
    });
  },
);
