import { readFileSync } from "node:fs";
import {
  expect,
  test,
  type APIRequestContext,
  type Page,
} from "@playwright/test";

const { origin, projectName } = JSON.parse(
  readFileSync(".tmp/phone-e2e.json", "utf8"),
) as { origin: string; projectName: string };

test.use({ locale: "ru-RU" });
test.describe.configure({ timeout: 90_000 });

async function pair(page: Page, request: APIRequestContext) {
  expect((await request.post("/_phone-e2e/accounts/reset")).ok()).toBe(true);
  const offer = await request.post("/_phone-e2e/offer");
  expect(offer.ok()).toBe(true);
  const { link } = (await offer.json()) as { link: string };
  await page.setViewportSize({ width: 1440, height: 900 });
  await page.goto(link);
  await expect(page).toHaveURL(`${origin}/`);
  await expect(
    page.getByText(projectName, { exact: true }).first(),
  ).toBeVisible({
    timeout: 20_000,
  });
  await page.goto("/?section=settings&settings=accounts");
  await expect(
    page.getByRole("region", { name: "Аккаунты агентов" }),
  ).toBeVisible();
}

async function createAccount(page: Page, name: string, label: string) {
  const section = page.getByRole("region", { name, exact: true });
  await section.getByRole("button", { name: /^Добавить аккаунт / }).click();
  await section
    .getByRole("button", { name: "Новый аккаунт", exact: true })
    .click();
  const form = section.locator("form");
  await form.getByLabel("Название", { exact: true }).fill(label);
  await form.getByRole("button", { name: "Создать", exact: true }).click();
  await expect(form).toHaveCount(0);
  await expect(
    section.getByRole("button", { name: `Подробнее: ${label}`, exact: true }),
  ).toBeVisible();
}

async function openProject(page: Page, width: number) {
  await page.setViewportSize({ width, height: 844 });
  await page.goto("/");
  await page
    .locator("#projects .project-item")
    .filter({ has: page.getByText(projectName, { exact: true }) })
    .click({ timeout: 20_000 });
}

test("phone palette Cancel keeps the role tab and confirmation selects Codex", async ({
  page,
  request,
}) => {
  await pair(page, request);
  await createAccount(page, "Claude Code", "Claude work");
  await createAccount(page, "Codex", "Codex work");
  await openProject(page, 390);
  await page.getByRole("tab", { name: "Обзор", exact: true }).click();
  await page
    .locator(".single-agent")
    .getByRole("button", { name: "Запустить агента", exact: true })
    .click();
  await page
    .locator(".single-agent-start")
    .getByRole("button", { name: "Запустить Claude Code", exact: true })
    .click();
  await page.getByRole("tab", { name: "Терминалы", exact: true }).click();
  const terminals = page.locator(".project-terminals");
  const tabs = terminals.locator(".terminal-tabs");
  const selected = tabs.getByRole("tab", { selected: true });
  const role = terminals.getByRole("region", { name: "Agent", exact: true });
  await expect(selected).toHaveAttribute("data-state", "running");
  await role.getByRole("button", { name: "Остановить", exact: true }).click();
  await role.getByRole("button", { name: "Да, остановить" }).click();
  await expect(selected).toHaveAttribute("data-state", "exited");
  const roleTab = String(await selected.getAttribute("data-terminal"));

  for (const answer of ["Отмена", "Запустить Codex"]) {
    await page.keyboard.press("Control+K");
    const palette = page.getByRole("dialog", { name: "Палитра команд" });
    await palette.getByRole("combobox").fill("Запустить Codex");
    await palette
      .getByRole("option", { name: "Запустить Codex", exact: true })
      .click();
    const question = page.getByRole("dialog", {
      name: "Запустить Codex отдельно от агента проекта?",
      exact: true,
    });
    await expect(
      question.getByText(
        "Аккаунт может быть платным. Сверх подписки возможна доплата.",
        { exact: true },
      ),
    ).toBeVisible();
    await expect(tabs.getByRole("tab", { includeHidden: true })).toHaveCount(1);
    await question.getByRole("button", { name: answer, exact: true }).click();
    await expect(question).toBeHidden();
    if (answer === "Отмена") {
      await expect(selected).toHaveAttribute("data-terminal", roleTab);
      await expect(tabs.getByRole("tab")).toHaveCount(1);
    }
  }

  await expect(tabs.getByRole("tab")).toHaveCount(2);
  await expect(selected).not.toHaveAttribute("data-terminal", roleTab);
  await expect(selected).toHaveAttribute("data-state", "running");
  await expect(role).toHaveCount(0);
});

for (const [language, terminalsLabel, menuLabel, lastLabel] of [
  [
    "ru",
    "Терминалы",
    "Терминал с агентом",
    "Запустить OpenCode 2 отдельно от агента проекта",
  ],
  [
    "en",
    "Terminals",
    "Terminal with an agent",
    "Start OpenCode 2 as a separate agent",
  ],
] as const) {
  test(`phone project tabs stay clickable beside the ${language} agent menu`, async ({
    page,
    request,
  }, info) => {
    await pair(page, request);
    await createAccount(page, "Claude Code", "Claude work ".padEnd(80, "W"));
    await createAccount(page, "Codex", "Codex work ".padEnd(80, "W"));
    await page.evaluate(
      (language) => localStorage.setItem("ade.ui.language.v1", language),
      language,
    );
    await openProject(page, 390);
    const terminalsTab = page.getByRole("tab", {
      name: terminalsLabel,
      exact: true,
    });
    const ciTab = page.getByRole("tab", { name: "CI", exact: true });
    for (const width of [390, 360]) {
      await page.setViewportSize({ width, height: 844 });
      await terminalsTab.click();
      const trigger = page.getByRole("button", {
        name: menuLabel,
        exact: true,
      });
      const menu = page.getByRole("group", { name: menuLabel, exact: true });
      await trigger.click();
      const clients = menu.locator(":scope > button[aria-label]");
      await expect(clients).toHaveCount(5);
      const first = menu.locator(":scope > button").first();
      const last = menu.locator(":scope > button").last();
      await expect(last).toHaveAccessibleName(lastLabel);
      await expect(last).toBeDisabled();
      await expect(menu).toBeInViewport({ ratio: 1 });
      await expect(first).toBeInViewport({ ratio: 1 });
      await expect(trigger).toBeFocused();
      const geometry = await menu.evaluate((list) => ({
        width: window.innerWidth,
        height: window.innerHeight,
        scrollHeight: list.scrollHeight,
        clientHeight: list.clientHeight,
        scrollTop: list.scrollTop,
      }));
      console.log(
        `Phone agent menu (${language}): ${JSON.stringify(geometry)}`,
      );
      expect(geometry.scrollHeight).toBeGreaterThan(geometry.clientHeight);
      expect(geometry.scrollTop).toBe(0);
      await expect(menu).not.toHaveAttribute("data-more-above", "");
      await expect(menu).toHaveAttribute("data-more-below", "");
      await expect(menu).toHaveCSS("touch-action", "pan-y");
      expect(
        await menu
          .locator(":scope > button")
          .evaluateAll((rows) =>
            Math.min(...rows.map((row) => row.getBoundingClientRect().height)),
          ),
      ).toBeGreaterThanOrEqual(44);
      const tabs = page.locator(".project-tabs-frame");
      const tabBounds = await tabs.boundingBox();
      const menuBounds = await menu.boundingBox();
      expect(menuBounds!.y).toBeGreaterThanOrEqual(
        tabBounds!.y + tabBounds!.height,
      );
      await page.screenshot({
        path: info.outputPath(`agent-menu-${language}-${width}-top.png`),
      });

      // The paired phone has no role control and this core has no OpenCode.
      const enabled = menu.locator(":scope > button[aria-label]:enabled");
      await expect(enabled).toHaveCount(2);
      await enabled.first().focus();
      await page.keyboard.press("Tab");
      await expect(enabled.last()).toBeFocused();
      await expect(enabled.last()).toBeInViewport({ ratio: 1 });

      const beforeScroll = await menu.evaluate((list) => list.scrollTop);
      await page.mouse.move(
        menuBounds!.x + menuBounds!.width / 2,
        menuBounds!.y + menuBounds!.height / 2,
      );
      await page.mouse.wheel(0, menuBounds!.height);
      await expect
        .poll(() => menu.evaluate((list) => list.scrollTop))
        .toBeGreaterThan(beforeScroll);
      await expect(last).toBeInViewport({ ratio: 1 });
      await expect(menu).not.toHaveAttribute("data-more-below", "");
      await expect(menu).toHaveAttribute("data-more-above", "");
      await page.screenshot({
        path: info.outputPath(`agent-menu-${language}-${width}-end.png`),
      });

      await ciTab.click();
      await expect(ciTab).toHaveAttribute("aria-selected", "true");
      await expect(menu).toBeHidden();

      await terminalsTab.click();
      await trigger.click();
      await expect(first).toBeInViewport({ ratio: 1 });
      await expect(trigger).toBeFocused();
      await expect(menu).toHaveAttribute("data-more-below", "");
      await expect(menu).not.toHaveAttribute("data-more-above", "");
      await page.keyboard.press("Escape");
      await expect(menu).toBeHidden();
    }
  });
}
