import {
  expect,
  test,
  type Locator,
  type Page,
  type TestInfo,
} from "@playwright/test";
import { shot } from "./support/core-build";

// ADE-10m: standing roles the owner adds, pauses and removes by hand, with
// one form on the project's «Агенты» tab and in «Новый проект». Concept on
// demo data. Behaviour runs at the phone and desktop widths, the layout at
// 320 too. `expect.soft` marks checks that a deliberate break targets while
// the test still has more to show.

/** For content already on screen: a check that fails, fails fast. */
const quick = { timeout: 2_000 };

function collectErrors(page: Page): string[] {
  const errors: string[] = [];
  page.on("pageerror", (error) => errors.push(error.message));
  page.on("console", (message) => {
    if (message.type() === "error") errors.push(message.text());
  });
  return errors;
}

/** The document and every scroll container wider than its box. */
function horizontalOverflow(page: Page): Promise<string[]> {
  const width = page.viewportSize()?.width ?? 0;
  return page.evaluate((viewport) => {
    const found: string[] = [];
    const root = document.documentElement;
    const widest = Math.max(root.scrollWidth, window.innerWidth);
    if (widest > viewport) found.push(`document ${widest} > ${viewport}`);
    for (const element of document.querySelectorAll<HTMLElement>("body *")) {
      const { overflowX } = getComputedStyle(element);
      if (overflowX !== "auto" && overflowX !== "scroll") continue;
      if (element.matches('[role="tablist"]')) continue;
      if (element.scrollWidth > element.clientWidth + 1)
        found.push(
          `${element.tagName.toLowerCase()}.${element.className} ${element.scrollWidth} > ${element.clientWidth}`,
        );
    }
    return found;
  }, width);
}

async function capture(
  page: Page,
  info: TestInfo,
  name: string,
  target: Locator | null,
) {
  if (target)
    await target.evaluate((element) =>
      element.scrollIntoView({ block: "start" }),
    );
  await page.evaluate(async () => {
    await document.fonts.ready;
  });
  const width = page.viewportSize()?.width ?? 0;
  await shot(page, {
    path: info.outputPath(`${info.project.name}-${width}-roles-${name}.png`),
    animations: "disabled",
  });
}

function agentsPanel(page: Page) {
  return page.getByRole("tabpanel", { name: "Агенты", exact: true });
}

function roster(page: Page) {
  return agentsPanel(page).getByRole("list", { name: "Агенты", exact: true });
}

function row(page: Page, name: string) {
  return roster(page).getByRole("button", { name, exact: true });
}

function addButton(page: Page) {
  return agentsPanel(page).getByRole("button", {
    name: "Добавить роль",
    exact: true,
  });
}

function roleForm(scope: Page | Locator) {
  return scope.getByRole("form", { name: "Добавить роль", exact: true });
}

function manage(page: Page, name: string) {
  return roster(page).getByRole("button", {
    name: `Управление ролью «${name}»`,
    exact: true,
  });
}

function manageGroup(page: Page, name: string) {
  return roster(page).getByRole("group", {
    name: `Управление ролью «${name}»`,
    exact: true,
  });
}

async function openAgents(page: Page) {
  await page.goto("/?project=demo-lotos&tab=agents");
  await expect(page.locator("[data-ui-ready]")).toBeVisible();
  await expect(roster(page)).toBeVisible();
}

/** Open a project from the list; on the phone the list is behind «Все проекты». */
async function openProject(page: Page, name: string) {
  const list = page.getByRole("list", { name: "Список проектов" });
  const back = page
    .getByRole("article")
    .getByRole("button", { name: "Все проекты", exact: true });
  // Right after a click the page may not have changed yet: wait for one of the two views
  // before choosing between them.
  await expect(list.or(back).first()).toBeVisible();
  if (!(await list.isVisible())) await back.click();
  await list.getByRole("link", { name, exact: true }).click();
  await expect(
    page
      .getByRole("article")
      .getByRole("heading", { level: 2, name, exact: true }),
  ).toBeVisible();
}

/** The open project's «Агенты» tab. */
async function agentsTab(page: Page) {
  await page.getByRole("tab", { name: "Агенты", exact: true }).click();
  await expect(roster(page)).toBeVisible();
}

/** Fill the form for «Маркетинг» with its own channel. */
async function fillMarketing(form: Locator) {
  await form.getByRole("radio", { name: "Маркетинг", exact: true }).check();
  await form.getByRole("radio", { name: /^Свой канал/ }).check();
}

/** Press Tab until `target` has focus; the keyboard alone gets there. */
async function tabTo(page: Page, target: Locator, limit = 60) {
  for (let step = 0; step < limit; step++) {
    if (await target.evaluate((element) => element === document.activeElement))
      return;
    await page.keyboard.press("Tab");
  }
  await expect(target, "reached by Tab").toBeFocused(quick);
}

/** Open a role's row actions, whether or not they are open already. */
async function openManage(page: Page, name: string) {
  const toggle = manage(page, name);
  if ((await toggle.getAttribute("aria-expanded")) !== "true")
    await toggle.click();
  await expect(toggle).toHaveAttribute("aria-expanded", "true");
}

/**
 * What a role form asks: its groups, the choices of area and reason, its
 * fields, sections and buttons, in order. The accounts and their use depend
 * on the place, so they are left out. Two places with the same list show the
 * same form.
 */
function formShape(form: Locator) {
  return form.evaluate((element) => {
    const text = (node: Element | null) => (node?.textContent ?? "").trim();
    const shape: string[] = [];
    for (const node of element.querySelectorAll<HTMLElement>(
      "legend, input, select, textarea, button, section[aria-label]",
    )) {
      if (node.matches('input[type="radio"]')) {
        if (node.closest(".role-accounts")) continue;
        shape.push(`radio:${text(node.closest("label"))}`);
      } else if (node.tagName === "SECTION")
        shape.push(`section:${node.getAttribute("aria-label") ?? ""}`);
      else if (node.matches("input, select, textarea"))
        shape.push(
          `${node.tagName.toLowerCase()}:${text(element.querySelector(`label[for="${node.id}"]`))}`,
        );
      else shape.push(`${node.tagName.toLowerCase()}:${text(node)}`);
    }
    return shape;
  });
}

for (const { width, height } of [
  { width: 320, height: 568 },
  { width: 390, height: 844 },
  { width: 1440, height: 900 },
]) {
  const phone = width < 704;
  const behaviour = width === 390 || width === 1440;

  test.describe(`Roles at ${width}px`, () => {
    test.use({
      viewport: { width, height },
      isMobile: phone,
      hasTouch: width < 1000,
    });
    // A role starts in 1.6 s; a walk through every state takes a while.
    test.describe.configure({ timeout: 60_000 });

    test("the role form, the roster and the wizard keep within the width", async ({
      page,
    }) => {
      const errors = collectErrors(page);
      await openAgents(page);
      expect(await horizontalOverflow(page), "roster").toEqual([]);
      await addButton(page).click();
      const form = roleForm(page);
      await expect(form).toBeVisible();
      await form.getByRole("radio", { name: "Другая", exact: true }).check();
      await form
        .getByRole("textbox", { name: "Название роли" })
        .fill("Сверка выплат продавцам маркетплейса МСК");
      await form.getByRole("button", { name: "Да, добавить роль" }).click();
      expect(await horizontalOverflow(page), "form with errors").toEqual([]);
      await form.getByRole("radio", { name: /^Очередь работы/ }).check();
      await form.getByRole("button", { name: "Да, добавить роль" }).click();
      const added = row(page, "Сверка выплат продавцам маркетплейса МСК");
      await expect(added).toBeVisible();
      await openManage(page, "Сверка выплат продавцам маркетплейса МСК");
      expect(await horizontalOverflow(page), "roster with a role").toEqual([]);

      await page.goto("/?new=name");
      await expect(page.locator("[data-ui-ready]")).toBeVisible();
      await page.getByRole("textbox", { name: "Название" }).fill("Сокол");
      await page.getByRole("button", { name: "Далее", exact: true }).click();
      await page.getByRole("button", { name: "Далее", exact: true }).click();
      await page
        .getByRole("button", { name: "Добавить роль", exact: true })
        .click();
      await expect(roleForm(page)).toBeVisible();
      expect(await horizontalOverflow(page), "wizard form").toEqual([]);
      expect(errors, "browser console errors").toEqual([]);
    });

    if (!behaviour) return;

    test("«Добавить роль» shows the plan and cost, then adds the role to the roster", async ({
      page,
    }, info) => {
      const errors = collectErrors(page);
      await openAgents(page);
      await expect(roster(page).getByRole("listitem")).toHaveCount(7);
      await capture(page, info, "agents", null);

      await addButton(page).click();
      const title = page.getByRole("heading", {
        level: 3,
        name: "Добавить роль",
      });
      await expect(title).toBeFocused();
      const form = roleForm(page);
      // The plan and the price are on screen before «Да».
      const plan = form.getByRole("region", { name: "Что будет сделано" });
      await expect(plan.getByRole("listitem")).toHaveCount(4);
      await expect(plan).toContainText(
        "Запуск: Claude · Opus 5.5, аккаунт claude-2",
      );
      const cost = form.getByRole("region", { name: "Цена до вашего «Да»" });
      await expect(cost).toContainText(
        /claude-2: осталось 88\s% недели, с этой ролью останется около 74\s%/,
      );
      await expect(cost).toContainText(/Около 41\s\$ за 7 дней/);
      await capture(page, info, "form", title);

      // Nothing to add without a reason; focus goes to it.
      await form.getByRole("button", { name: "Да, добавить роль" }).click();
      await expect(form.getByRole("alert")).toHaveText(
        "Выберите, почему роль постоянная.",
      );
      await expect(
        form.getByRole("radio", { name: /^У области свой аккаунт/ }),
      ).toBeFocused();
      // A name the team has is refused.
      await form.getByRole("radio", { name: "Другая", exact: true }).check();
      await form.getByRole("textbox", { name: "Название роли" }).fill(" лид ");
      await expect
        .soft(form.getByText("Роль «лид» уже есть в команде."))
        .toBeVisible(quick);
      await capture(page, info, "form-errors", title);

      await fillMarketing(form);
      await form
        .getByRole("textbox", { name: "Первое задание" })
        .fill("Посчитай, сколько стоил клиент из рекламы за ноябрь");
      await form.getByRole("button", { name: "Да, добавить роль" }).click();

      const marketing = row(page, "Marketing");
      await expect(marketing).toBeFocused();
      await expect(roster(page).getByRole("listitem")).toHaveCount(8);
      await expect
        .soft(marketing, "a new role is starting first")
        .toHaveAccessibleDescription(/запускается/, quick);
      await expect(marketing).toHaveAccessibleDescription(
        /Claude · Opus 5\.5.*claude-2.*работает/,
      );
      await capture(page, info, "added", marketing);

      // The role opens with its first instruction in the dialogue.
      await marketing.click();
      const agent = page
        .getByRole("article")
        .getByRole("group", { name: "Marketing", exact: true });
      await agent.getByRole("tab", { name: "Диалог" }).click();
      await expect(agent).toContainText(
        "Посчитай, сколько стоил клиент из рекламы за ноябрь",
      );
      expect(await horizontalOverflow(page)).toEqual([]);
      expect(errors, "browser console errors").toEqual([]);
    });

    // What no width changes runs at one width.
    if (width === 390)
      test("«Отмена» leaves the roster as it was", async ({ page }) => {
        await openAgents(page);
        const before = await roster(page)
          .getByRole("listitem")
          .allTextContents();
        await addButton(page).click();
        const form = roleForm(page);
        await fillMarketing(form);
        await form.getByRole("button", { name: "Отмена", exact: true }).click();
        await expect(addButton(page)).toBeFocused();
        expect(
          await roster(page).getByRole("listitem").allTextContents(),
        ).toEqual(before);
        // Back from the form does the same.
        await addButton(page).click();
        await fillMarketing(roleForm(page));
        await page
          .getByRole("article")
          .getByRole("button", { name: "Все агенты", exact: true })
          .click();
        await expect(addButton(page)).toBeFocused();
        expect(
          await roster(page).getByRole("listitem").allTextContents(),
        ).toEqual(before);
      });

    test("pause, resume and remove change the row; a removed role keeps its history", async ({
      page,
    }, info) => {
      const errors = collectErrors(page);
      await openAgents(page);
      // The PM has no row actions; the lead can be paused, not removed.
      await expect(manage(page, "ПМ")).toHaveCount(0);
      await openManage(page, "Лид");
      const lead = manageGroup(page, "Лид");
      await expect(
        lead.getByRole("button", { name: "Пауза роли" }),
      ).toBeVisible();
      await expect(
        lead.getByRole("button", { name: "Убрать роль" }),
      ).toHaveCount(0);
      await manage(page, "Лид").click();

      await addButton(page).click();
      await fillMarketing(roleForm(page));
      await roleForm(page)
        .getByRole("button", { name: "Да, добавить роль" })
        .click();
      const marketing = row(page, "Marketing");
      await expect(marketing).toHaveAccessibleDescription(/работает/);

      // Pause: the dialog says what happens, in order, before anything does.
      await openManage(page, "Marketing");
      await manageGroup(page, "Marketing")
        .getByRole("button", { name: "Пауза роли" })
        .click();
      const pause = page.getByRole("dialog", {
        name: "Поставить роль «Marketing» на паузу?",
      });
      await expect(pause).toBeVisible();
      await expect(pause.getByRole("listitem")).toHaveText([
        /^Снять роль с присмотра/,
        /^Отметка «на паузе»/,
        /^Закрыть терминал роли/,
      ]);
      await expect(
        pause.getByRole("button", { name: "Отмена", exact: true }),
      ).toBeFocused();
      await capture(page, info, "pause-dialog", null);
      await pause.getByRole("button", { name: "Поставить на паузу" }).click();
      await expect(pause).toBeHidden();
      await expect(marketing).toHaveAccessibleDescription(
        /на паузе с \d\d:\d\d/,
      );
      const resumeButton = manageGroup(page, "Marketing").getByRole("button", {
        name: "Снять паузу",
      });
      await expect(resumeButton).toBeFocused();
      await capture(page, info, "paused", marketing);

      // A paused role keeps its name: the form points to its row.
      await addButton(page).click();
      await fillMarketing(roleForm(page));
      await roleForm(page)
        .getByRole("button", { name: "Да, добавить роль" })
        .click();
      await expect(roleForm(page)).toBeVisible();
      await expect
        .soft(
          roleForm(page).getByText(
            "Роль «Marketing» на паузе: снимите паузу в её строке.",
          ),
        )
        .toBeVisible(quick);
      await roleForm(page).getByRole("button", { name: "Отмена" }).click();

      // Resume asks for the account with its price, then the role starts.
      await openManage(page, "Marketing");
      await resumeButton.click();
      const resume = page.getByRole("dialog", {
        name: "Снять паузу с роли «Marketing»?",
      });
      await expect(
        resume.getByRole("radio", { checked: true }),
      ).toHaveAccessibleName(/claude-2/);
      await expect(resume.getByRole("heading").first()).toBeInViewport();
      await resume.getByRole("button", { name: "Снять паузу" }).click();
      await expect(marketing).toHaveAccessibleDescription(/работает/);

      // Remove: the row leaves, «Убранные роли» keeps it with its history.
      await openManage(page, "Marketing");
      await manageGroup(page, "Marketing")
        .getByRole("button", { name: "Убрать роль" })
        .click();
      const remove = page.getByRole("dialog", {
        name: "Убрать роль «Marketing»?",
      });
      await remove.getByRole("button", { name: "Убрать роль" }).click();
      await expect(roster(page).getByRole("listitem")).toHaveCount(7);
      await expect(row(page, "Marketing")).toHaveCount(0);
      const removedToggle = agentsPanel(page).getByRole("button", {
        name: /^Убранные роли/,
      });
      await expect(removedToggle).toBeFocused();
      await removedToggle.click();
      const removed = agentsPanel(page).getByRole("list", {
        name: "Убранные роли",
      });
      await expect(
        removed.getByRole("button", { name: "Marketing" }),
      ).toBeVisible();
      await capture(page, info, "removed", removedToggle);
      await removed.getByRole("button", { name: "Marketing" }).click();
      const history = page
        .getByRole("article")
        .getByRole("group", { name: "Marketing", exact: true });
      await expect(history).toContainText(/Роль убрана в \d\d:\d\d/);
      await expect(
        history.getByRole("group", { name: "Управление агентом" }),
      ).toBeHidden();
      await history.getByRole("tab", { name: "Диалог" }).click();
      await expect(history.getByRole("textbox")).toHaveCount(0);
      const allAgents = page
        .getByRole("article")
        .getByRole("button", { name: "Все агенты", exact: true });
      await allAgents.click();

      // The team outlives the page: another project and back, through
      // «Обзор», then «Новый проект» opened and cancelled, keep an added
      // role with its first instruction and the removed role's history.
      await addButton(page).click();
      const contentForm = roleForm(page);
      await contentForm
        .getByRole("radio", { name: "Контент", exact: true })
        .check();
      await contentForm.getByRole("radio", { name: /^Свой канал/ }).check();
      await contentForm
        .getByRole("textbox", { name: "Первое задание" })
        .fill("Собери план постов на декабрь");
      await contentForm
        .getByRole("button", { name: "Да, добавить роль" })
        .click();
      const content = row(page, "Content");
      await expect(content).toHaveAccessibleDescription(/работает/);

      await openProject(page, "Гранит");
      await openProject(page, "Лотос");
      await agentsTab(page);
      await expect
        .soft(content, "the added role after another project")
        .toBeVisible(quick);
      await expect
        .soft(removedToggle, "the removed role after another project")
        .toBeVisible(quick);

      const list = page.getByRole("list", { name: "Список проектов" });
      if (!(await list.isVisible()))
        await page
          .getByRole("article")
          .getByRole("button", { name: "Все проекты", exact: true })
          .click();
      await page.getByRole("button", { name: "Новый проект" }).click();
      await expect(
        page.getByRole("heading", { level: 2, name: "Новый проект" }),
      ).toBeFocused();
      await page.getByRole("button", { name: "Отмена", exact: true }).click();
      // Leaving the wizard puts focus back on «Новый проект» once it has closed.
      await expect(
        page.getByRole("button", { name: "Новый проект" }),
      ).toBeFocused();
      await openProject(page, "Лотос");
      await agentsTab(page);
      await expect(
        content,
        "the added role after a cancelled «Новый проект»",
      ).toHaveAccessibleDescription(/работает/);
      await content.click();
      const contentView = page
        .getByRole("article")
        .getByRole("group", { name: "Content", exact: true });
      await contentView.getByRole("tab", { name: "Диалог" }).click();
      await expect(contentView).toContainText("Собери план постов на декабрь");
      await allAgents.click();
      await removedToggle.click();
      await removed.getByRole("button", { name: "Marketing" }).click();
      await expect(history).toContainText(/Роль убрана в \d\d:\d\d/);
      await allAgents.click();

      // The same name again brings the role back with its history.
      await addButton(page).click();
      await fillMarketing(roleForm(page));
      await expect(roleForm(page)).toContainText(/Роль «Marketing» убрали в/);
      await roleForm(page)
        .getByRole("button", { name: "Да, добавить роль" })
        .click();
      await expect(row(page, "Marketing")).toBeVisible();
      await expect(removedToggle).toHaveCount(0);
      expect(errors, "browser console errors").toEqual([]);
    });

    test("a role is added and paused from the keyboard alone", async ({
      page,
    }) => {
      await openAgents(page);
      const tab = page.getByRole("tab", { name: "Агенты", exact: true });
      await tab.focus();
      await tabTo(page, addButton(page));
      await page.keyboard.press("Enter");
      const title = page.getByRole("heading", {
        level: 3,
        name: "Добавить роль",
      });
      await expect(title).toBeFocused();
      // Reading starts at the heading; it is no control and draws no ring,
      // while the controls after it keep theirs.
      expect
        .soft(
          await title.evaluate(
            (element) => getComputedStyle(element).outlineStyle,
          ),
          "no ring on the focused heading",
        )
        .toBe("none");
      const form = roleForm(page);
      // The area: arrows move within the chips.
      const design = form.getByRole("radio", { name: "Дизайн" });
      await tabTo(page, design);
      expect(
        await design.evaluate(
          (element) =>
            element.matches(":focus-visible") &&
            Number.parseFloat(getComputedStyle(element).outlineWidth) >= 2,
        ),
        "the first control's ring",
      ).toBe(true);
      await page.keyboard.press("ArrowRight");
      await expect(
        form.getByRole("radio", { name: "Маркетинг" }),
      ).toBeChecked();
      // The reason: Space picks the first.
      const reason = form.getByRole("radio", {
        name: /^У области свой аккаунт/,
      });
      await tabTo(page, reason);
      await page.keyboard.press("Space");
      await expect(reason).toBeChecked();
      await tabTo(page, form.getByRole("textbox", { name: "Первое задание" }));
      await page.keyboard.type("Сводка по кампаниям");
      await tabTo(
        page,
        form.getByRole("button", { name: "Да, добавить роль" }),
      );
      await page.keyboard.press("Enter");
      await expect(row(page, "Marketing")).toBeFocused();

      // ⋯ follows the row; Escape closes the dialog without a change.
      await page.keyboard.press("Tab");
      await expect(manage(page, "Marketing")).toBeFocused();
      await page.keyboard.press("Enter");
      const pauseButton = manageGroup(page, "Marketing").getByRole("button", {
        name: "Пауза роли",
      });
      await tabTo(page, pauseButton);
      await page.keyboard.press("Enter");
      const pause = page.getByRole("dialog", {
        name: "Поставить роль «Marketing» на паузу?",
      });
      await expect(pause.getByRole("button", { name: "Отмена" })).toBeFocused();
      await page.keyboard.press("Escape");
      await expect(pause).toBeHidden();
      await expect(pauseButton).toBeFocused();
      await expect(row(page, "Marketing")).toHaveAccessibleDescription(
        /работает/,
      );
      await page.keyboard.press("Enter");
      await page.keyboard.press("Tab");
      const confirm = pause.getByRole("button", { name: "Поставить на паузу" });
      await expect(confirm).toBeFocused();
      expect(
        await confirm.evaluate(
          (element) =>
            element.matches(":focus-visible") &&
            Number.parseFloat(getComputedStyle(element).outlineWidth) >= 2,
        ),
        "confirm button ring",
      ).toBe(true);
      await page.keyboard.press("Enter");
      await expect(row(page, "Marketing")).toHaveAccessibleDescription(
        /на паузе/,
      );
      await expect(
        manageGroup(page, "Marketing").getByRole("button", {
          name: "Снять паузу",
        }),
      ).toBeFocused();
    });

    if (width === 390)
      test("«Новый проект» asks for the team with the same role form", async ({
        page,
      }, info) => {
        const errors = collectErrors(page);
        // The form on the project, as the owner sees it there.
        await openAgents(page);
        await addButton(page).click();
        const projectShape = await formShape(roleForm(page));

        await page.goto("/");
        await expect(page.locator("[data-ui-ready]")).toBeVisible();
        const start = page.getByRole("button", { name: "Новый проект" });
        await start.click();
        await expect(
          page.getByRole("heading", { level: 2, name: "Новый проект" }),
        ).toBeFocused();

        // A folder a project already has leads to that project's roles.
        await page.getByRole("textbox", { name: "Название" }).fill("Лотос");
        await expect(
          page.getByRole("textbox", { name: "Имя папки латиницей" }),
        ).toHaveValue("lotos");
        await page.getByRole("button", { name: "Далее", exact: true }).click();
        await expect(
          page.getByText("Папка lotos уже занята другим проектом."),
        ).toBeVisible();
        await expect(
          page.getByRole("link", { name: "Открыть «Лотос», вкладку «Агенты»" }),
        ).toHaveAttribute("href", /project=demo-lotos&tab=agents/);

        await page.getByRole("textbox", { name: "Название" }).fill("Сокол");
        await page.getByRole("button", { name: "Далее", exact: true }).click();
        await expect(
          page.getByRole("heading", { name: "Где лежит код?" }),
        ).toBeFocused();
        await page.getByRole("button", { name: "Далее", exact: true }).click();
        await expect(
          page.getByRole("heading", { name: "Кто будет в команде?" }),
        ).toBeFocused();
        const team = page.getByRole("list", { name: "Команда" });
        await expect(team.getByRole("listitem")).toHaveText([
          /^PM.*всегда в команде/,
          /^Development.*всегда в команде/,
        ]);

        await page
          .getByRole("button", { name: "Добавить роль", exact: true })
          .click();
        const form = roleForm(page);
        await expect(form).toBeVisible();
        expect(await formShape(form), "the same form as on «Агенты»").toEqual(
          projectShape,
        );
        // The new project's PM writes the brief; the PM and the lead already
        // take their share of claude-2's week, and the accounts say so.
        await expect
          .soft(
            form.getByRole("group", { name: "Аккаунт", exact: true }),
            "the wizard's accounts count the planned roles",
          )
          .toHaveAccessibleDescription(
            /вместе с ролями, уже выбранными для нового проекта/,
            quick,
          );
        await expect(
          form.getByRole("region", { name: "Что будет сделано" }),
        ).toContainText("ПМ нового проекта");
        await expect(
          form.getByRole("region", { name: "Цена до вашего «Да»" }),
        ).toContainText(
          /claude-2: осталось 60\s% недели, с этой ролью останется около 46\s%/,
        );
        await expect(
          page.getByRole("button", { name: "Далее", exact: true }),
          "the steps wait while the form is open",
        ).toHaveCount(0);
        await capture(page, info, "wizard-form", form);

        await fillMarketing(form);
        await form.getByRole("button", { name: "Да, добавить роль" }).click();
        await expect(team.getByRole("listitem")).toHaveCount(3);
        await expect(team.getByRole("listitem").nth(2)).toContainText(
          "запустится после «Да»",
        );
        await expect(
          page.getByText(/^3 постоянные роли · около 123\s\$/),
        ).toBeVisible();
        // The same name twice is refused here too.
        await page
          .getByRole("button", { name: "Добавить роль", exact: true })
          .click();
        await fillMarketing(roleForm(page));
        await roleForm(page)
          .getByRole("button", { name: "Да, добавить роль" })
          .click();
        await expect
          .soft(
            roleForm(page).getByText("Роль «Marketing» уже есть в команде."),
          )
          .toBeVisible(quick);
        await roleForm(page).getByRole("button", { name: "Отмена" }).click();
        await capture(page, info, "wizard-team", team);

        await page.getByRole("button", { name: "Далее", exact: true }).click();
        await expect(
          page.getByRole("heading", { name: "Создаём «Сокол»?" }),
        ).toBeFocused();
        await expect(
          page.getByText("Роли: Development, Marketing"),
        ).toBeVisible();
        await expect(
          page.getByRole("button", { name: "Да, создать", exact: true }),
        ).toBeHidden();

        // «Отмена» leaves the wizard for the list it was opened from.
        await page.getByRole("button", { name: "Отмена", exact: true }).click();
        await expect(start).toBeFocused();
        await expect(page).not.toHaveURL(/new=/);
        expect(errors, "browser console errors").toEqual([]);
      });
  });
}
