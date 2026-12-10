// ADE-65 (S2-4): single-agent mode against a real core (ui/e2e-phone/core.mjs)
// with one Claude Code account and the stand-in for Claude Code
// (fake-claude.mjs), which reports through ADE's real hooks. The owner opens
// the project and presses one button; the agent's tab starts and shows
// waiting for you, working, waiting again with the run's tokens. A second
// role is refused with its reason, and the actions that stop a working agent
// ask first (ADE-58 N2). Screens at 1440 and 390 px.
import { readFileSync } from "node:fs";
import {
  expect,
  test,
  type Locator,
  type Page,
  type TestInfo,
} from "@playwright/test";

const fixture = JSON.parse(readFileSync(".tmp/phone-e2e.json", "utf8")) as {
  origin: string;
  offer: string;
  projectName: string;
  claudeAccount: string;
};

test.use({ locale: "ru-RU" });
test.describe.configure({ timeout: 120_000 });

/** The area at desktop and phone widths, with nothing wider than the window. */
async function shots(page: Page, area: Locator, info: TestInfo, name: string) {
  await page.evaluate(() => document.fonts.ready);
  for (const [width, height] of [
    [1440, 900],
    [390, 844],
  ] as const) {
    await page.setViewportSize({ width, height });
    await expect
      .poll(() => page.evaluate(() => document.documentElement.scrollWidth))
      .toBeLessThanOrEqual(width);
    await area.screenshot({
      path: info.outputPath(`${name}-${width}.png`),
      animations: "disabled",
    });
  }
  await page.setViewportSize({ width: 1440, height: 900 });
}

/** A line typed into the agent's terminal, as the owner types it. */
async function typeLine(agent: Locator, line: string) {
  await agent.locator("textarea.xterm-helper-textarea").focus();
  await agent.page().keyboard.type(line);
  await agent.page().keyboard.press("Enter");
}

test("starts Claude Code with one button and shows its state", async ({
  page,
}, info) => {
  await page.setViewportSize({ width: 1440, height: 900 });
  await page.goto(fixture.offer);
  await expect(page).toHaveURL(`${fixture.origin}/`);
  await page
    .locator("#projects .project-item")
    .filter({ has: page.getByText(fixture.projectName, { exact: true }) })
    .click({ timeout: 20_000 });

  // Nothing of a team: no «Задачи», no «Агенты», no team blocks.
  await expect(page.getByRole("tab", { name: "Обзор" })).toHaveAttribute(
    "aria-selected",
    "true",
  );
  await expect(page.getByRole("tab", { name: "Worktree" })).toBeVisible();
  await expect(page.getByRole("tab", { name: "Задачи" })).toHaveCount(0);
  await expect(page.getByRole("tab", { name: "Агенты" })).toHaveCount(0);
  for (const block of ["pm", "waiting", "limits"])
    await expect(page.locator(`.ov [data-block="${block}"]`)).toHaveCount(0);

  const agent = page.getByRole("region", { name: "Агент проекта" });
  await expect(agent).toBeVisible({ timeout: 20_000 });
  await expect(agent.getByLabel("Агент", { exact: true })).toHaveValue(
    "claude_code",
  );
  const account = agent.getByLabel("Аккаунт", { exact: true });
  await expect(account).toHaveValue("");
  await expect(account.locator("option").first()).toHaveText(
    `По порядку запуска: «${fixture.claudeAccount}»`,
  );
  const start = agent.getByRole("button", {
    name: "Запустить Claude Code",
    exact: true,
  });
  await expect(start).toBeEnabled();
  await shots(page, agent, info, "single-agent-start");

  await start.click();
  const header = agent.getByRole("region", { name: "Агент", exact: true });
  const state = header.locator(".role-tab-state");
  await expect(state).toHaveText("Ждёт вас", { timeout: 20_000 });
  await expect(header).toContainText(fixture.claudeAccount);
  // ADE-58 N4: before the first message the session is not written yet.
  await expect(
    header.getByRole("button", { name: "Продолжить" }),
  ).toHaveAccessibleDescription(
    "Сеанс ещё не записан: Claude Code сохраняет его после первого сообщения.",
  );
  const second = header.getByRole("button", { name: "Добавить агента" });
  await expect(second).toBeDisabled();
  await expect(second).toHaveAccessibleDescription(
    "В этом проекте работает один агент. Второй появится вместе с командным режимом.",
  );
  await expect(agent.getByRole("button", { name: "Отключить" })).toBeVisible({
    timeout: 20_000,
  });

  await typeLine(agent, "hello");
  await expect(state).toHaveText("Работает");
  await shots(page, agent, info, "single-agent-working");
  await typeLine(agent, "done");
  await expect(state).toHaveText("Ждёт вас");
  // This run's tokens: the stand-in's one response, 1,200 in and 34 out.
  await expect(header.getByText(/^1\s234$/)).toBeVisible();

  // ADE-58 N2: an action that stops the working agent asks first.
  const question = header.getByRole("group", {
    name: "Прервать работу агента?",
  });
  await header.getByRole("button", { name: "Остановить", exact: true }).click();
  await expect(question).toContainText(
    "«Остановить» остановит агента, и его текущий ответ прервётся.",
  );
  await expect(
    question.getByRole("button", { name: "Да, остановить" }),
  ).toBeFocused();
  await shots(page, agent, info, "single-agent-confirm");
  await question.getByRole("button", { name: "Отмена" }).click();
  await expect(question).toHaveCount(0);
  await expect(state).toHaveText("Ждёт вас");

  await header.getByRole("button", { name: "Новый сеанс" }).click();
  await expect(
    question.getByRole("button", { name: "Да, новый сеанс" }),
  ).toBeFocused();
  await page.keyboard.press("Escape");
  await expect(question).toHaveCount(0);

  await header.getByRole("button", { name: "Продолжить" }).click();
  await expect(
    question.getByRole("button", { name: "Да, продолжить" }),
  ).toBeFocused();
  await question.getByRole("button", { name: "Отмена" }).click();
  await expect(question).toHaveCount(0);
  await expect(state).toHaveText("Ждёт вас");

  await header.getByRole("button", { name: "Остановить", exact: true }).click();
  await question.getByRole("button", { name: "Да, остановить" }).click();
  await expect(state).toHaveText("Остановлен", { timeout: 20_000 });

  // A stopped agent starts again at once, in the same tab.
  await header.getByRole("button", { name: "Новый сеанс" }).click();
  await expect(question).toHaveCount(0);
  await expect(state).toHaveText("Ждёт вас", { timeout: 20_000 });
  await shots(page, agent, info, "single-agent-waiting");
});
