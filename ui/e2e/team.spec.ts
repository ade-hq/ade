import {
  expect,
  test,
  type Locator,
  type Page,
  type TestInfo,
} from "@playwright/test";
import { shot } from "./support/core-build";

// Card T: the team-work concept on the project page, on demo data. The page
// has tabs: «Обзор» keeps one row for the team, «Задачи» holds the board and
// a task's detail, «Агенты» the roster and an agent's live view. Layout and
// content run at every width; the agent, its controls and the keyboard walk
// run at the phone and desktop widths. `expect.soft` marks checks that a
// deliberate break targets while the test still has more to show.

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

/**
 * The document and every scroll container wider than its box (as in
 * projects.spec.ts). A tab bar scrolls sideways on purpose.
 */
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

/**
 * Scroll `target` to the top of its scroller, then capture. A full-page
 * capture holds the whole page on a phone; side by side the pane scrolls on
 * its own, so a capture holds what the screen shows.
 */
async function capture(
  page: Page,
  info: TestInfo,
  name: string,
  target: Locator | null,
  fullPage = false,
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
    path: info.outputPath(`${info.project.name}-${width}-team-${name}.png`),
    fullPage,
    animations: "disabled",
  });
}

function tabBar(page: Page) {
  return page.getByRole("tablist", { name: "Разделы проекта", exact: true });
}

function projectTab(page: Page, name: string) {
  return tabBar(page).getByRole("tab", { name, exact: true });
}

/** A tab's panel; a hidden one is out of reach, like on screen. */
function panel(page: Page, name: string) {
  return page.getByRole("tabpanel", { name, exact: true });
}

function overview(page: Page) {
  return panel(page, "Обзор");
}

function tasksPanel(page: Page) {
  return panel(page, "Задачи");
}

function agentsPanel(page: Page) {
  return panel(page, "Агенты");
}

/** An overview block by its title: «ПМ (агент)», «Ждёт вас». */
function summaryCard(page: Page, name: string) {
  return overview(page).getByRole("region", { name, exact: true });
}

/** The number beside the board's «Задачи» heading: every task, merged too. */
function taskCount(page: Page) {
  return tasksPanel(page).locator(".team-section-head .count");
}

function board(page: Page) {
  return tasksPanel(page).locator(".board-columns");
}

function roster(page: Page) {
  return agentsPanel(page).getByRole("list", { name: "Агенты", exact: true });
}

/** A view a tab opened: the task's detail or the agent's live view. */
function view(page: Page, title: string) {
  return page
    .getByRole("article")
    .getByRole("group", { name: title, exact: true });
}

function viewTitle(page: Page, title: string) {
  return page.getByRole("article").getByRole("heading", {
    level: 3,
    name: title,
    exact: true,
  });
}

/** The agent's control buttons; the confirmation dialog is outside them. */
function control(agent: Locator, name: string) {
  return agent
    .getByRole("group", { name: "Управление агентом", exact: true })
    .getByRole("button", { name, exact: true });
}

/** The back button of the view on screen, by where it leads. */
function backButton(page: Page, name: string) {
  return page.getByRole("article").getByRole("button", { name, exact: true });
}

function back(page: Page, name: string) {
  return backButton(page, name).click();
}

async function openPage(page: Page, url: string) {
  await page.goto(url);
  await expect(page.locator("[data-ui-ready]")).toBeVisible();
  await expect(tabBar(page)).toBeVisible();
}

async function showTab(page: Page, name: string) {
  const tab = projectTab(page, name);
  await tab.click();
  await expect(tab).toHaveAttribute("aria-selected", "true");
}

async function openTask(page: Page, name: string, title: string) {
  await showTab(page, "Задачи");
  await board(page).getByRole("button", { name, exact: true }).click();
  await expect(viewTitle(page, title)).toBeFocused();
  return view(page, title);
}

/**
 * A task's part by its title. On a phone each part folds to one line
 * (tasks.md 9.2, ADE-171); `openPart` opens it before a step reads it.
 */
function partToggle(task: Locator, name: string) {
  return task
    .getByRole("region", { name, exact: true })
    .locator(".task-part-toggle");
}

async function openPart(task: Locator, name: string) {
  const toggle = partToggle(task, name);
  if ((await toggle.getAttribute("aria-expanded")) === "false")
    await toggle.click();
  await expect(toggle).toHaveAttribute("aria-expanded", "true");
}

async function openAgent(page: Page, name: string) {
  await showTab(page, "Агенты");
  await roster(page).getByRole("button", { name, exact: true }).click();
  await expect(viewTitle(page, name)).toBeFocused();
  return view(page, name);
}

/** The overview's height without the summary cards, which read agents, not tasks. */
function overviewHeight(page: Page) {
  return overview(page).evaluate((element) => {
    const grid = element.querySelector(".overview-grid");
    return (
      element.getBoundingClientRect().height -
      (grid?.getBoundingClientRect().height ?? 0)
    );
  });
}

/**
 * Tab through every focusable control inside `root` from the first one and
 * return the order reached and the controls without a focus ring.
 */
async function tabWalk(page: Page, root: Locator) {
  const expected = await root.evaluate((element) => {
    const controls = [
      ...element.querySelectorAll<HTMLElement>(
        "a[href], button, input, textarea, select, [tabindex]",
      ),
    ].filter(
      (control) =>
        control.tabIndex >= 0 &&
        !control.matches(":disabled") &&
        control.getClientRects().length > 0,
    );
    controls.forEach((control, index) =>
      control.setAttribute("data-team-probe", String(index)),
    );
    return controls.map((_, index) => String(index));
  });
  expect(expected.length).toBeGreaterThan(2);
  // Enter the first control from the keyboard, so it matches :focus-visible.
  await root.locator('[data-team-probe="0"]').focus();
  await page.keyboard.press("Shift+Tab");
  const reached: string[] = [];
  const withoutRing: string[] = [];
  for (let step = 0; step < expected.length; step++) {
    await page.keyboard.press("Tab");
    const focused = await page.evaluate(() => {
      const element = document.activeElement;
      if (!(element instanceof HTMLElement)) return null;
      const style = getComputedStyle(element);
      return {
        probe: element.getAttribute("data-team-probe") ?? element.tagName,
        label: (element.getAttribute("aria-label") ?? element.textContent ?? "")
          .trim()
          .slice(0, 40),
        ring:
          element.matches(":focus-visible") &&
          style.outlineStyle !== "none" &&
          Number.parseFloat(style.outlineWidth) >= 2,
      };
    });
    reached.push(focused?.probe ?? "nothing");
    if (focused && !focused.ring) withoutRing.push(focused.label);
  }
  return { expected, reached, withoutRing };
}

/** Visible controls in `root` smaller than 44 by 44 CSS pixels. */
function smallControls(root: Locator) {
  return root.evaluate(async (element) => {
    // The pressed tab can still be returning to its full size.
    const transitions = element
      .getAnimations({ subtree: true })
      .filter(
        (animation) =>
          animation instanceof CSSTransition &&
          animation.playState === "running",
      );
    await Promise.allSettled(
      transitions.map((animation) => animation.finished),
    );
    return [
      ...element.querySelectorAll<HTMLElement>(
        "a[href], button, textarea, label.choice",
      ),
    ]
      .filter((control) => control.getClientRects().length > 0)
      .map((control) => {
        const box = control.getBoundingClientRect();
        return {
          name: (
            control.getAttribute("aria-label") ??
            control.textContent ??
            ""
          )
            .trim()
            .slice(0, 40),
          width: box.width,
          height: box.height,
        };
      })
      .filter((control) => control.width < 44 || control.height < 44);
  });
}

/** Heading levels on the page that skip one, in order. */
function skippedHeadings(page: Page) {
  return page.evaluate(() => {
    const levels = [...document.querySelectorAll("h1, h2, h3, h4, h5, h6")]
      .filter((heading) => heading.getClientRects().length > 0)
      .map((heading) => Number(heading.tagName.slice(1)));
    return levels
      .slice(1)
      .filter((level, index) => level > (levels[index] ?? 0) + 1);
  });
}

for (const { width, height } of [
  { width: 320, height: 568 },
  { width: 390, height: 844 },
  { width: 768, height: 1024 },
  { width: 1440, height: 900 },
]) {
  const phone = width < 704;
  const behaviour = width === 390 || width === 1440;

  test.describe(`Team work at ${width}px`, () => {
    test.use({
      viewport: { width, height },
      isMobile: phone,
      hasTouch: width < 1000,
    });
    // The terminal replays at reading pace and a restart takes 1.6 s.
    test.describe.configure({ timeout: 60_000 });

    test("«Задачи» shows the task board and «Агенты» the roster", async ({
      page,
    }, info) => {
      const errors = collectErrors(page);
      await openPage(page, "/?project=demo-lotos&tab=tasks");
      await expect(board(page)).toBeVisible();

      const tasks = tasksPanel(page);
      await expect(
        tasks.getByRole("heading", { level: 3, name: "Задачи" }),
      ).toBeVisible();

      await expect(board(page).getByRole("heading")).toHaveText([
        "Бэклог",
        "К выполнению",
        "В работе",
        "Готово",
      ]);
      await expect(board(page).getByRole("listitem")).toHaveCount(6);
      await expect(
        board(page).getByRole("button", { name: "F-415 Поиск по адресу" }),
      ).toHaveAccessibleDescription(
        /вернули на доработку.*сейчас: Воркер 2.*круг ревью 1.*шаг 3 из 5: Воркер/,
      );
      await expect(
        board(page).getByRole("button", { name: "F-418 Тёмная тема" }),
      ).toHaveAccessibleDescription(/ждёт вас.*шаг 1 из 5: ПМ/);
      await expect(
        board(page)
          .getByRole("list", { name: "Готово", exact: true })
          .getByRole("listitem"),
      ).toHaveCount(1);
      expect(await horizontalOverflow(page), "tasks").toEqual([]);
      await capture(page, info, "tasks", tabBar(page), true);

      // The roster: role, client and model, account, state, task.
      await showTab(page, "Агенты");
      await expect(roster(page).getByRole("listitem")).toHaveCount(7);
      await expect(
        roster(page).getByRole("button", { name: "Воркер 1", exact: true }),
      ).toHaveAccessibleDescription(
        /Codex · GPT-6\.2.*codex-1.*работает.*F-412 Экран оплаты картой/,
      );
      await expect(
        roster(page).getByRole("button", { name: "Воркер 3", exact: true }),
      ).toHaveAccessibleDescription(/Antigravity · Gemini Pro.*свободен/);
      // ADE-171: in the table every client and model shows whole.
      if (width === 1440)
        expect(
          await roster(page)
            .locator(".agent-row-model")
            .evaluateAll((cells) =>
              cells
                .filter((cell) => cell.scrollWidth > cell.clientWidth + 1)
                .map((cell) => cell.textContent ?? ""),
            ),
          "models cut in the roster",
        ).toEqual([]);
      expect(await horizontalOverflow(page), "agents").toEqual([]);
      await capture(page, info, "agents", tabBar(page), true);
      expect(errors, "browser console errors and uncaught exceptions").toEqual(
        [],
      );
    });

    // ADE-10e (decision 33): «Работа команды» gave way to «Ждёт вас», which
    // counts the tasks waiting for the owner, shows three and opens «Задачи».
    test("«Ждёт вас» counts what «Задачи» marks for you and opens it", async ({
      page,
    }, info) => {
      const errors = collectErrors(page);
      for (const url of [
        "/?project=demo-lotos",
        "/?data=worst&project=worst-payments-gateway",
      ]) {
        await openPage(page, `${url}&tab=tasks`);
        const owner = await board(page)
          .getByRole("listitem")
          .filter({ hasText: "ждёт вас" })
          .count();
        expect(owner, `tasks waiting for you on ${url}`).toBeGreaterThan(0);
        await showTab(page, "Обзор");
        const waiting = summaryCard(page, "Ждёт вас");
        await expect
          .soft(waiting.locator(".count"), "«Ждёт вас» counts the same tasks")
          .toHaveText(String(owner), quick);
        await expect(waiting.getByRole("listitem")).toHaveCount(
          Math.min(owner, 3),
        );
      }

      await openPage(page, "/?project=demo-lotos");
      await expect(projectTab(page, "Обзор")).toHaveAttribute(
        "aria-selected",
        "true",
      );
      const waiting = summaryCard(page, "Ждёт вас");
      await expect
        .soft(waiting, "the row names the task waiting for you")
        .toContainText("Одобрить план: Тёмная тема", quick);
      // No task list or roster on the overview.
      await expect(
        overview(page).getByRole("list", { name: "В работе", exact: true }),
      ).toHaveCount(0);
      await expect(
        overview(page).getByRole("list", { name: "Агенты", exact: true }),
      ).toHaveCount(0);
      expect(await horizontalOverflow(page), "overview").toEqual([]);
      // ADE-171: each row of cards is as tall as its tallest card, with no
      // empty band before the next row.
      expect(
        await page.locator(".ov-grid").evaluate((grid) => {
          const gap = parseFloat(getComputedStyle(grid).rowGap) || 0;
          const boxes = [...grid.querySelectorAll(":scope > .ov-cell")].map(
            (cell) => cell.getBoundingClientRect(),
          );
          const tops = [
            ...new Set(boxes.map((box) => Math.round(box.top))),
          ].sort((a, b) => a - b);
          const bands: number[] = [];
          for (const [index, top] of tops.entries()) {
            const next = tops[index + 1];
            if (next === undefined) break;
            const bottom = Math.max(
              ...boxes
                .filter((box) => Math.round(box.top) === top)
                .map((box) => box.bottom),
            );
            if (next - bottom - gap > 1) bands.push(Math.round(next - bottom));
          }
          return bands;
        }),
        "empty bands between overview rows",
      ).toEqual([]);
      await capture(page, info, "overview", tabBar(page), true);

      await waiting
        .getByRole("link", { name: "Всё, что ждёт вас, на вкладке «Задачи»" })
        .click();
      await expect
        .soft(projectTab(page, "Задачи"), "the arrow opens «Задачи»")
        .toHaveAttribute("aria-selected", "true", quick);
      await expect
        .soft(
          tasksPanel(page).getByRole("heading", { level: 3, name: "Задачи" }),
          "focus moves to the board",
        )
        .toBeFocused(quick);
      await expect(page).toHaveURL(/[?&]tab=tasks(&|$)/);
      await expect(overview(page)).toBeHidden();

      // A row opens its task on «Задачи».
      await showTab(page, "Обзор");
      await waiting.getByRole("button", { name: /Тёмная тема/ }).click();
      await expect(projectTab(page, "Задачи")).toHaveAttribute(
        "aria-selected",
        "true",
      );
      await expect(viewTitle(page, "Тёмная тема")).toBeFocused();

      // A project without a team: the block says so and opens nothing.
      await openPage(page, "/?project=demo-sinitsa");
      await expect(summaryCard(page, "Ждёт вас")).toContainText("Пока пусто");
      await expect(
        summaryCard(page, "Ждёт вас").getByRole("button"),
      ).toHaveCount(0);
      expect(errors, "browser console errors and uncaught exceptions").toEqual(
        [],
      );
    });

    // What no width changes runs at one width.
    if (width === 390)
      test("«Ждёт вас» and «Диалог» open their item over another open one", async ({
        page,
      }) => {
        const errors = collectErrors(page);
        await openPage(page, "/?project=demo-lotos");
        // «Задачи» still shows another task's detail.
        await openTask(page, "F-415 Поиск по адресу", "Поиск по адресу");
        await showTab(page, "Обзор");
        await summaryCard(page, "Ждёт вас")
          .getByRole("button", { name: /Тёмная тема/ })
          .click();
        await expect(projectTab(page, "Задачи")).toHaveAttribute(
          "aria-selected",
          "true",
        );
        await expect
          .soft(viewTitle(page, "Тёмная тема"), "«Ждёт вас» opens its task")
          .toBeFocused(quick);
        await expect
          .soft(viewTitle(page, "Поиск по адресу"), "the other task is gone")
          .toHaveCount(0, quick);

        // «Агенты» still shows another agent.
        await openAgent(page, "Воркер 1");
        await showTab(page, "Обзор");
        await summaryCard(page, "ПМ (агент)")
          .getByRole("button", { name: "Диалог", exact: true })
          .click();
        await expect(projectTab(page, "Агенты")).toHaveAttribute(
          "aria-selected",
          "true",
        );
        await expect
          .soft(viewTitle(page, "ПМ"), "«Диалог» opens the PM")
          .toBeFocused(quick);
        await expect
          .soft(viewTitle(page, "Воркер 1"), "the other agent is gone")
          .toHaveCount(0, quick);
        expect(
          errors,
          "browser console errors and uncaught exceptions",
        ).toEqual([]);
      });

    test("the overview keeps its height however many tasks there are", async ({
      page,
    }, info) => {
      // The least a task could add: one row of the board.
      await openPage(page, "/?project=demo-lotos&tab=tasks");
      // The load compared: 6 tasks on the demo board, 30 on the worst one.
      await expect(taskCount(page), "tasks on the demo board").toHaveText("6");
      const taskRow = await board(page)
        .getByRole("listitem")
        .first()
        .evaluate((element) => element.getBoundingClientRect().height);
      expect(taskRow).toBeGreaterThan(40);

      await showTab(page, "Обзор");
      const demo = await overviewHeight(page);
      await openPage(
        page,
        "/?data=worst&project=worst-payments-gateway&tab=tasks",
      );
      await expect(taskCount(page), "tasks on the worst board").toHaveText(
        "30",
      );
      await showTab(page, "Обзор");
      // ADE-10e: the PM block's team link marks the overview as loaded.
      await expect(
        summaryCard(page, "ПМ (агент)").getByRole("link", {
          name: "Команда 12",
          exact: true,
        }),
      ).toBeVisible();
      const worst = await overviewHeight(page);
      // 6 tasks against 30: the overview grows by less than one task row.
      expect
        .soft(worst - demo, "the overview grows with the tasks")
        .toBeLessThan(taskRow);
      expect(await horizontalOverflow(page), "worst overview").toEqual([]);
      await capture(page, info, "worst-overview", tabBar(page), true);
    });

    test("the project tabs keep one line and live in the address", async ({
      page,
    }) => {
      const errors = collectErrors(page);
      await openPage(page, "/?project=demo-lotos");
      const tabs = tabBar(page).getByRole("tab");
      await expect(tabs).toHaveText([
        "Обзор",
        "Задачи",
        "Агенты",
        "Код",
        "Worktree",
        "CI",
        "Настройки",
      ]);
      // One line: where the tabs do not fit, the bar scrolls sideways.
      const tops = await tabs.evaluateAll((elements) =>
        elements.map((element) =>
          Math.round(element.getBoundingClientRect().top),
        ),
      );
      expect(new Set(tops).size, "rows of tabs").toBe(1);
      expect(await smallControls(tabBar(page)), "tabs").toEqual([]);
      expect(await horizontalOverflow(page)).toEqual([]);

      // A click selects a tab and writes it to the address; a reload keeps it.
      await projectTab(page, "Агенты").click();
      await expect
        .soft(page, "the address names the tab")
        .toHaveURL(/[?&]tab=agents(&|$)/, quick);
      await expect(roster(page)).toBeVisible();
      await page.reload();
      await expect(page.locator("[data-ui-ready]")).toBeVisible();
      await expect(tabBar(page)).toBeVisible();
      await expect
        .soft(projectTab(page, "Агенты"), "a reload keeps the tab")
        .toHaveAttribute("aria-selected", "true", quick);
      await expect.soft(roster(page), "the reloaded tab's panel").toBeVisible();

      // ADE-10e fills these tabs: each opened from a link shows its panel
      // with its title and one piece of its own content (decision 33).
      for (const [tab, name, title, content] of [
        ["code", "Код", "Код проекта", "/home/user/project/lotos"],
        ["worktree", "Worktree", "Worktree проекта", "f-412-payment-screen"],
        ["ci", "CI", "Прогоны CI", "Прогоны основной ветки"],
        [
          "settings",
          "Настройки",
          "Настройки проекта",
          "Показывать деплой на обзоре",
        ],
      ] as const) {
        await openPage(page, `/?project=demo-lotos&tab=${tab}`);
        await expect
          .soft(panel(page, name), `«${name}» from the address`)
          .toContainText(title, quick);
        await expect
          .soft(panel(page, name), `«${name}» shows its content`)
          .toContainText(content, quick);
      }

      // Arrow keys, Home and End move and select; the selected tab shows.
      await openPage(page, "/?project=demo-lotos");
      await projectTab(page, "Обзор").focus();
      await page.keyboard.press("ArrowRight");
      await expect
        .soft(projectTab(page, "Задачи"), "ArrowRight moves on")
        .toBeFocused(quick);
      await expect(projectTab(page, "Задачи")).toHaveAttribute(
        "aria-selected",
        "true",
      );
      await expect(board(page)).toBeVisible();
      await page.keyboard.press("End");
      const last = projectTab(page, "Настройки");
      await expect.soft(last, "End goes to the last tab").toBeFocused(quick);
      await expect(last).toHaveAttribute("aria-selected", "true");
      await expect(last).toBeInViewport();
      await page.keyboard.press("ArrowRight");
      await expect
        .soft(projectTab(page, "Обзор"), "ArrowRight wraps round")
        .toBeFocused(quick);
      await page.keyboard.press("ArrowLeft");
      await expect.soft(last, "ArrowLeft wraps back").toBeFocused(quick);
      await page.keyboard.press("Home");
      const first = projectTab(page, "Обзор");
      await expect.soft(first, "Home goes to the first tab").toBeFocused(quick);
      await expect(first).toHaveAttribute("aria-selected", "true");
      expect(
        await first.evaluate(
          (element) =>
            element.matches(":focus-visible") &&
            Number.parseFloat(getComputedStyle(element).outlineWidth) >= 2,
        ),
        "the tab's focus ring",
      ).toBe(true);
      // Only the selected tab is in the Tab order.
      await expect(projectTab(page, "Задачи")).toHaveAttribute(
        "tabindex",
        "-1",
      );
      expect(errors, "browser console errors and uncaught exceptions").toEqual(
        [],
      );
    });

    if (width === 390)
      test("Tab goes from the selected tab into a panel with nothing to focus and back", async ({
        page,
      }) => {
        // WAI-ARIA tabs: a panel whose content has no focusable start is a stop
        // of its own, right after its tab.
        for (const [project, tab, name, line] of [
          ["demo-lotos", "code", "Код", "Код проекта"],
          ["demo-lotos", "worktree", "Worktree", "Worktree проекта"],
          ["demo-lotos", "ci", "CI", "Прогоны CI"],
          ["demo-lotos", "settings", "Настройки", "Настройки проекта"],
          ["demo-sinitsa", "tasks", "Задачи", "Пока пусто"],
          ["demo-sinitsa", "agents", "Агенты", "Пока пусто"],
        ] as const) {
          await openPage(page, `/?project=${project}&tab=${tab}`);
          const selected = projectTab(page, name);
          const content = panel(page, name);
          await expect(content).toContainText(line);
          await selected.focus();
          await page.keyboard.press("Tab");
          await expect
            .soft(content, `Tab from «${name}» goes into its panel`)
            .toBeFocused(quick);
          // Shift+Tab starts in the panel whatever Tab reached.
          await content.focus();
          await page.keyboard.press("Shift+Tab");
          await expect
            .soft(
              selected,
              `Shift+Tab from the «${name}» panel goes back to its tab`,
            )
            .toBeFocused(quick);
        }
      });

    if (width === 390)
      test(
        "the ПМ and Команда cards read the team the tabs show",
        { tag: "@nightly-webkit" },
        async ({ page }) => {
          await openPage(page, "/?project=demo-lotos");
          await expect
            .soft(summaryCard(page, "ПМ (агент)"), "the PM card shows the PM")
            .toContainText(
              /Claude · Opus 5\.5.*работает.*аккаунт claude-1/s,
              quick,
            );
          // ADE-10e: the PM block's «Команда N» link counts the agents and opens
          // «Агенты» with all of them.
          const team = summaryCard(page, "ПМ (агент)").getByRole("link", {
            name: "Команда 7",
            exact: true,
          });
          await expect
            .soft(team, "the team link counts the agents")
            .toBeVisible();
          await team.click();
          await expect(projectTab(page, "Агенты")).toHaveAttribute(
            "aria-selected",
            "true",
          );
          await expect(roster(page).getByRole("listitem")).toHaveCount(7);

          // A project without a team keeps the shell's text.
          await openPage(page, "/?project=demo-sinitsa");
          await expect(
            page.getByRole("heading", {
              level: 2,
              name: "Синица",
              exact: true,
            }),
          ).toBeVisible();
          await expect
            .soft(summaryCard(page, "ПМ (агент)"), "no team: the PM card")
            .toContainText("ПМ не назначен", quick);
          await expect
            .soft(summaryCard(page, "ПМ (агент)"), "no team: the PM block")
            .toContainText("Команды пока нет", quick);
        },
      );

    test("a task opens with its path, review, checks, merge and messages", async ({
      page,
    }, info) => {
      const errors = collectErrors(page);
      await openPage(page, "/?project=demo-lotos&tab=tasks");
      const task = await openTask(
        page,
        "F-415 Поиск по адресу",
        "Поиск по адресу",
      );
      if (phone) {
        // ADE-171, tasks.md 9.2: on a phone every part is one line, and the
        // first that needs attention, the returned review, is open untapped.
        await expect(partToggle(task, "Ревью")).toHaveAttribute(
          "aria-expanded",
          "true",
        );
        for (const name of [
          "Путь задачи",
          "Переписка агентов",
          "Проверки",
          "Слияние",
        ])
          await expect(partToggle(task, name), name).toHaveAttribute(
            "aria-expanded",
            "false",
          );
        await openPart(task, "Путь задачи");
      }

      // Where it is on PM → lead → worker → review → merge.
      const path = task.getByRole("list", { name: "Путь задачи" });
      await expect(path.getByRole("listitem")).toHaveText([
        /^ПМ/,
        /^Лид/,
        /^Воркер/,
        /^Ревью/,
        /^Слияние/,
      ]);
      await expect
        .soft(path.locator('[aria-current="step"]'))
        .toHaveText(/^Воркер\s*Воркер 2$/);
      // Who handed it to whom, the return from review included.
      const history = task
        .getByRole("list", { name: "Кто кому передал" })
        .getByRole("listitem");
      await expect(history).toHaveCount(4);
      await expect(history.first()).toContainText("ПМ → Лид");
      await expect(history.last()).toContainText("Ревьюер 1 → Воркер 2");
      await expect(history.last()).toContainText("вернул");

      const review = task.getByRole("region", { name: "Ревью" });
      await expect
        .soft(review, "review verdict")
        .toContainText("не принято", quick);
      await expect
        .soft(
          review.getByRole("list", { name: "Замечания" }).getByRole("listitem"),
          "review findings",
        )
        .toHaveCount(3, quick);
      await expect
        .soft(review, "where a finding points")
        .toContainText("src/address/useAddressSearch.ts:27", quick);
      const checks = task.getByRole("region", { name: "Проверки" });
      if (phone) await openPart(task, "Проверки");
      await expect
        .soft(checks, "checks result")
        .toContainText("не прошли", quick);
      await expect
        .soft(checks, "checks run and commit")
        .toContainText("прогон #319, коммит e19b3f4", quick);
      await expect
        .soft(
          checks.getByRole("listitem").filter({ hasText: "unit" }),
          "the failed check",
        )
        .toContainText("не прошла", quick);
      await expect
        .soft(task.getByRole("region", { name: "Слияние" }), "merge state")
        .toContainText("не готово", quick);

      // The agents' messages on this task, both ways.
      if (phone) await openPart(task, "Переписка агентов");
      const thread = task.getByRole("list", { name: "Переписка агентов" });
      const messages = thread.getByRole("listitem");
      await expect(messages).toHaveCount(4);
      await expect.soft(messages.first()).toContainText("Воркер 2 → Ревьюер 1");
      await expect(messages.nth(1)).toContainText("Ревьюер 1 → Воркер 2");
      await expect(thread).toContainText("5d0b7aa");
      expect(await horizontalOverflow(page)).toEqual([]);

      await capture(page, info, "task", task);
      await capture(page, info, "task-review", review);
      await capture(page, info, "task-messages", thread);

      // The holder opens the agent on «Агенты»; back returns to «Задачи» and
      // the task, then the board, each time to the control that opened the view.
      const holder = task.getByRole("button", {
        name: "Воркер 2",
        exact: true,
      });
      await holder.click();
      await expect
        .soft(projectTab(page, "Агенты"), "the agent opens on «Агенты»")
        .toHaveAttribute("aria-selected", "true", quick);
      await expect(viewTitle(page, "Воркер 2")).toBeFocused();
      await back(page, "К задаче F-415");
      await expect
        .soft(projectTab(page, "Задачи"), "back returns to «Задачи»")
        .toHaveAttribute("aria-selected", "true", quick);
      await expect(holder).toBeFocused();
      await back(page, "Все задачи");
      await expect(
        board(page).getByRole("button", { name: "F-415 Поиск по адресу" }),
      ).toBeFocused();
      expect(errors, "browser console errors and uncaught exceptions").toEqual(
        [],
      );
    });

    test("ADE-1222 measure the dialogue tab after the return", async ({
      page,
    }) => {
      await openPage(page, "/?project=demo-lotos");
      const agent = await openAgent(page, "Воркер 1");
      const tab = agent.getByRole("tab", { name: "Диалог" });
      const root = agentsPanel(page);
      await tab.hover();
      await page.mouse.down();
      await tab.evaluate(async (button) => {
        await Promise.all(
          button.getAnimations().map((motion) => motion.finished),
        );
        button.style.transition = "transform 2s linear";
      });
      await page.mouse.up();
      await expect(agent.getByRole("textbox")).toBeVisible();
      const held = await tab.evaluate((button) => {
        const returning = button
          .getAnimations()
          .find(
            (motion) =>
              motion instanceof CSSTransition &&
              motion.transitionProperty === "transform",
          );
        if (!returning)
          throw new Error("The tab must be returning from a real press");
        returning.currentTime = 0;
        return {
          state: returning.playState,
          height: button.getBoundingClientRect().height,
        };
      });
      console.log("ADE-1222 returning", held);
      expect(held.state).toBe("running");
      expect(held.height).toBeLessThan(44);
      expect(
        await smallControls(root),
        "ADE-1222 dialogue during return",
      ).toEqual([]);
      expect((await tab.boundingBox())?.height).toBeGreaterThanOrEqual(44);

      await tab.evaluate((button) => {
        button.style.transition = "none";
        button.style.minHeight = "0";
        button.style.height = "40px";
        button.style.paddingBlock = "0";
      });
      const small = await smallControls(root);
      console.log("ADE-1222 undersized", small);
      expect(small).toEqual([
        expect.objectContaining({ name: "Диалог", height: 40 }),
      ]);
    });

    test("team controls are 44 px or more and headings keep their order", async ({
      page,
    }) => {
      await openPage(page, "/?project=demo-lotos");
      expect(await smallControls(overview(page)), "overview").toEqual([]);
      expect(await skippedHeadings(page), "overview headings").toEqual([]);
      await showTab(page, "Задачи");
      expect(await smallControls(tasksPanel(page)), "tasks").toEqual([]);
      expect(await skippedHeadings(page), "tasks headings").toEqual([]);

      await openTask(page, "F-415 Поиск по адресу", "Поиск по адресу");
      expect.soft(await smallControls(tasksPanel(page)), "task").toEqual([]);
      expect.soft(await skippedHeadings(page), "task headings").toEqual([]);
      await back(page, "Все задачи");

      await showTab(page, "Агенты");
      expect(await skippedHeadings(page), "agents headings").toEqual([]);
      const agent = await openAgent(page, "Воркер 1");
      expect(await smallControls(agentsPanel(page)), "agent").toEqual([]);
      expect(await skippedHeadings(page), "agent headings").toEqual([]);
      await agent.getByRole("tab", { name: "Диалог" }).click();
      await expect(agent.getByRole("textbox")).toBeVisible();
      expect(await smallControls(agentsPanel(page)), "dialogue").toEqual([]);
      await control(agent, "Сменить аккаунт").click();
      const accounts = page.getByRole("dialog", {
        name: "Аккаунт агента «Воркер 1»",
      });
      await expect(accounts.getByRole("radio")).toHaveCount(2);
      expect(await smallControls(accounts), "account dialog").toEqual([]);
    });

    test("worst-case team data stays readable without overflow", async ({
      page,
    }, info) => {
      const errors = collectErrors(page);
      await openPage(
        page,
        "/?data=worst&project=worst-payments-gateway&tab=tasks",
      );

      const tasks = tasksPanel(page);
      await expect(board(page).getByRole("listitem")).toHaveCount(30);
      await expect(
        board(page)
          .getByRole("list", { name: "Готово", exact: true })
          .getByRole("listitem"),
      ).toHaveCount(11);
      expect.soft(await horizontalOverflow(page), "board").toEqual([]);
      await capture(page, info, "worst-tasks", tabBar(page));
      const search = tasks.getByRole("searchbox");
      await search.fill("PAY-1005");
      await expect(board(page).getByRole("listitem")).toHaveCount(1);
      await expect(board(page).getByRole("button")).toHaveAccessibleName(
        /^PAY-1005 /,
      );
      await search.clear();
      await expect(board(page).getByRole("listitem")).toHaveCount(30);
      // A failed review, a stuck agent, an agent with no account.
      await expect(
        board(page).getByRole("button", {
          name: "PAY-1005 Ключи идемпотентности для вебхуков",
        }),
      ).toHaveAccessibleDescription(/вернули на доработку.*круг ревью 2/);
      await expect(
        board(page).getByRole("button", {
          name: "PAY-1003 Таймаут проверки 3-D Secure 2",
        }),
      ).toHaveAccessibleDescription(/агент завис/);
      await expect(
        board(page).getByRole("button", {
          name: "PAY-1004 Оплата по QR через СБП",
        }),
      ).toHaveAccessibleDescription(/у агента нет аккаунта/);

      await showTab(page, "Агенты");
      await expect(roster(page).getByRole("listitem")).toHaveCount(12);
      await expect(
        roster(page).getByRole("button", { name: "Воркер 3", exact: true }),
      ).toHaveAccessibleDescription(/завис · нет вывода 47 мин/);
      await expect(
        roster(page).getByRole("button", { name: "Воркер 5", exact: true }),
      ).toHaveAccessibleDescription(/Qwen · Qwen3 Coder.*нет аккаунта/);
      await expect(
        roster(page).getByRole("button", {
          name: "Ревьюер безопасности платёжного контура и сверки с банком",
        }),
      ).toHaveAccessibleDescription(
        /aleksandra\.wisniewska-kowalczyk@northwind-industries-holdings\.example\.com/,
      );
      expect(await horizontalOverflow(page), "roster").toEqual([]);
      await capture(page, info, "worst-agents", tabBar(page));

      // The failed review: five findings, four of them blocking, failed
      // checks, long values in the messages.
      const task = await openTask(
        page,
        "PAY-1005 Ключи идемпотентности для вебхуков",
        "Ключи идемпотентности для вебхуков",
      );
      const review = task.getByRole("region", { name: "Ревью" });
      await expect
        .soft(review, "worst case: review verdict")
        .toContainText("не принято", quick);
      await expect(review).toContainText("круг ревью 2");
      await expect
        .soft(
          review.getByRole("list", { name: "Замечания" }).getByRole("listitem"),
          "worst case: review findings",
        )
        .toHaveCount(5, quick);
      await expect
        .soft(
          task.getByRole("region", { name: "Проверки" }),
          "worst case: checks result",
        )
        .toContainText("не прошли", quick);
      if (phone) await openPart(task, "Переписка агентов");
      await expect(
        task.getByRole("list", { name: "Переписка агентов" }),
      ).toContainText("https://acquirer.example.com/api/v3/payments/3ds2");
      expect(await horizontalOverflow(page), "failed review").toEqual([]);
      await capture(page, info, "worst-task", review);
      await back(page, "Все задачи");

      // No account: the view says so and points to the account control.
      const noAccount = await openAgent(page, "Воркер 5");
      await expect(noAccount).toContainText(
        "Агенту не выбран аккаунт, поэтому он не может работать.",
      );
      const choose = control(noAccount, "Выбрать аккаунт");
      await expect(choose).toHaveAttribute("data-suggested", "");
      expect(await horizontalOverflow(page), "no account").toEqual([]);
      await expect(
        noAccount.getByRole("region", { name: "Экран терминала" }),
      ).toHaveAttribute("data-replay", "done", { timeout: 15_000 });
      await capture(page, info, "worst-agent", noAccount);
      await choose.click();
      const accounts = page.getByRole("dialog", {
        name: "Аккаунт агента «Воркер 5»",
      });
      await expect(accounts.getByRole("radio")).toHaveCount(2);
      await accounts
        .getByRole("button", { name: "Сменить аккаунт", exact: true })
        .click();
      const state = noAccount.locator(".agent-head-state");
      await expect
        .soft(state, "an account starts the agent")
        .toContainText("перезапускается", quick);
      await expect(state).toContainText("работает");
      await expect(noAccount).toContainText("qwen-1");

      // Stuck: a restart after confirmation gets it working again.
      await back(page, "Все агенты");
      const stuck = await openAgent(page, "Воркер 3");
      const stuckState = stuck.locator(".agent-head-state");
      await expect(stuckState).toContainText("завис · нет вывода 47 мин");
      await control(stuck, "Перезапустить").click();
      await page
        .getByRole("dialog", { name: "Перезапустить агента «Воркер 3»?" })
        .getByRole("button", { name: "Перезапустить", exact: true })
        .click();
      await expect(stuckState).toContainText("работает");
      await expect
        .soft(stuck.getByRole("status"), "the notice says the restart ended")
        .toHaveText(
          "Агент «Воркер 3» перезапущен: та же сессия, та же вкладка.",
          quick,
        );
      expect(errors, "browser console errors and uncaught exceptions").toEqual(
        [],
      );
    });

    if (!behaviour) return;

    test("an agent opens with a live terminal and its dialogue", async ({
      page,
    }, info) => {
      const errors = collectErrors(page);
      await openPage(page, "/?project=demo-lotos&tab=agents");
      const agent = await openAgent(page, "Воркер 1");

      const tabs = agent.getByRole("tablist", { name: "Вид агента" });
      const terminalTab = tabs.getByRole("tab", { name: "Терминал" });
      const dialogueTab = tabs.getByRole("tab", { name: "Диалог" });
      await expect(terminalTab).toHaveAttribute("aria-selected", "true");
      await expect(dialogueTab).toHaveAttribute("aria-selected", "false");

      // The terminal plays its script: lines keep arriving, then it waits.
      const screen = agent.getByRole("region", { name: "Экран терминала" });
      await expect(screen).toBeVisible();
      const lines = screen.locator(".term-line");
      const early = await lines.count();
      await expect(screen).toContainText("bun run lint", { timeout: 15_000 });
      expect
        .soft(await lines.count(), "lines arrive one by one")
        .toBeGreaterThan(early + 2);
      await expect(screen).toHaveAttribute("data-replay", "done", {
        timeout: 20_000,
      });
      await expect(screen).toContainText("Пишу тест на отказ банка");
      await expect(screen).toContainText("работает…");
      // The cursor and the pulse play a few seconds, then hold still.
      const motion = await screen.evaluate((element) =>
        [...element.querySelectorAll(".term-cursor, .term-busy")].map(
          (item) => {
            const style = getComputedStyle(
              item,
              item.matches(".term-busy") ? "::before" : null,
            );
            const count =
              style.animationIterationCount === "infinite"
                ? Number.POSITIVE_INFINITY
                : Number.parseFloat(style.animationIterationCount);
            return Number.parseFloat(style.animationDuration) * count;
          },
        ),
      );
      expect(motion, "the cursor and the pulse").toHaveLength(2);
      expect
        .soft(
          motion.filter((seconds) => !(seconds <= 5)),
          "animations that run over 5 s",
        )
        .toEqual([]);
      await capture(page, info, "agent-terminal", phone ? tabs : agent);

      // Arrow keys, Home and End move between the tabs.
      await terminalTab.focus();
      await page.keyboard.press("ArrowRight");
      await expect.soft(dialogueTab).toBeFocused();
      await expect.soft(dialogueTab).toHaveAttribute("aria-selected", "true");
      await page.keyboard.press("Home");
      await expect(terminalTab).toHaveAttribute("aria-selected", "true");
      await page.keyboard.press("End");
      await expect.soft(dialogueTab).toHaveAttribute("aria-selected", "true");
      await page.keyboard.press("ArrowLeft");
      await expect(terminalTab).toBeFocused();
      await expect(terminalTab).toHaveAttribute("aria-selected", "true");

      // A click opens the dialogue: the brief from the lead and the replies.
      await dialogueTab.click();
      await expect.soft(dialogueTab).toHaveAttribute("aria-selected", "true");
      const dialogue = agent.getByRole("tabpanel", { name: "Диалог" });
      const entries = dialogue
        .getByRole("list", { name: "Диалог" })
        .getByRole("listitem");
      await expect(entries).toHaveCount(4);
      await expect(screen).toBeHidden();
      await expect(entries.first()).toContainText("Лид → Воркер 1");
      await expect(entries.first()).toContainText("Бриф F-412");

      // A message from the owner joins the dialogue.
      await dialogue
        .getByRole("textbox", { name: "Сообщение агенту «Воркер 1»" })
        .fill("Проверь ещё отказ банка по таймауту");
      await dialogue.getByRole("button", { name: "Отправить" }).click();
      await expect(entries).toHaveCount(5);
      await expect(entries.last()).toContainText("Вы → Воркер 1");
      await expect(entries.last()).toContainText(
        "Проверь ещё отказ банка по таймауту",
      );
      await expect(agent.getByRole("status")).toHaveText(
        "Сообщение для агента «Воркер 1» отправлено.",
      );
      expect(await horizontalOverflow(page)).toEqual([]);
      await capture(page, info, "agent-dialogue", tabs);
      expect(errors, "browser console errors and uncaught exceptions").toEqual(
        [],
      );
    });

    if (width === 390)
      test("stop asks first, then the agent's state changes everywhere", async ({
        page,
      }, info) => {
        const errors = collectErrors(page);
        await openPage(page, "/?project=demo-lotos&tab=agents");
        const agent = await openAgent(page, "Воркер 1");
        const state = agent.locator(".agent-head-state");
        await expect(state).toContainText("работает");

        // Stop opens a confirmation; cancelling changes nothing.
        const stop = control(agent, "Остановить");
        await stop.click();
        const confirm = page.getByRole("dialog", {
          name: "Остановить агента «Воркер 1»?",
        });
        await expect(confirm).toBeVisible();
        await expect(confirm).toContainText("F-412 «Экран оплаты картой»");
        const cancel = confirm.getByRole("button", {
          name: "Отмена",
          exact: true,
        });
        await expect(cancel).toBeFocused();
        await capture(page, info, "agent-confirm", null);
        await cancel.click();
        await expect(confirm).toBeHidden();
        await expect(state).toContainText("работает");
        await expect.soft(stop).toBeFocused();

        // Confirmed: the agent stops and the control turns into Start.
        await stop.click();
        await confirm
          .getByRole("button", { name: "Остановить", exact: true })
          .click();
        await expect(confirm).toBeHidden();
        await expect(state).toContainText("остановлен");
        const start = control(agent, "Запустить");
        await expect(start).toBeFocused();
        await expect(agent.getByRole("status")).toHaveText(
          "Агент «Воркер 1» остановлен.",
        );
        await expect(
          agent.getByRole("region", { name: "Экран терминала" }),
        ).toContainText("■ Остановлен владельцем", { timeout: 15_000 });
        await capture(page, info, "agent-stopped", agent);

        // The roster, the overview's team card and the task board show it too.
        await back(page, "Все агенты");
        await expect(
          roster(page).getByRole("button", { name: "Воркер 1", exact: true }),
        ).toHaveAccessibleDescription(/остановлен/);
        await showTab(page, "Обзор");
        // ADE-10e: the PM block flags the agents that hold work up.
        await expect
          .soft(
            summaryCard(page, "ПМ (агент)").getByRole("list", {
              name: "Агенты, которые держат работу",
            }),
            "the overview flags the stop",
          )
          .toContainText("остановлен: 1", quick);
        await showTab(page, "Задачи");
        await expect(
          board(page).getByRole("button", {
            name: "F-412 Экран оплаты картой",
          }),
        ).toHaveAccessibleDescription(/агент остановлен/);

        // Start brings it back in the same session.
        await openAgent(page, "Воркер 1");
        await control(agent, "Запустить").click();
        await expect(state).toContainText("перезапускается");
        await expect(state).toContainText("работает");
        await expect
          .soft(agent.getByRole("status"), "the notice says the start ended")
          .toHaveText(
            "Агент «Воркер 1» запущен: та же сессия, та же вкладка.",
            quick,
          );

        // Model: chosen in the dialog, shown at once.
        await control(agent, "Сменить модель").click();
        const models = page.getByRole("dialog", {
          name: "Модель агента «Воркер 1»",
        });
        const model = models.getByRole("combobox", {
          name: "Модель",
          exact: true,
        });
        await expect(model).toHaveText("GPT-6.2");
        await model.click();
        await models.getByRole("option", { name: /^GPT-6\.2 mini/ }).click();
        await expect(model).toHaveText("GPT-6.2 mini");
        await models
          .getByRole("button", { name: "Сменить модель", exact: true })
          .click();
        await expect(models).toBeHidden();
        await expect(agent).toContainText("Codex · GPT-6.2 mini");

        // Replace: the role goes on in a new session, and the task says so.
        await control(agent, "Заменить").click();
        const replace = page.getByRole("dialog", {
          name: "Заменить агента «Воркер 1»?",
        });
        await expect(
          replace.getByRole("combobox", {
            name: "Программа агента",
            exact: true,
          }),
        ).toHaveText("Claude");
        await expect(
          replace.getByRole("combobox", { name: "Модель", exact: true }),
        ).toHaveText("По умолчанию · Opus 5.5");
        await replace
          .getByRole("button", { name: "Заменить", exact: true })
          .click();
        await expect(replace).toBeHidden();
        await expect
          .soft(agent.getByRole("status"), "the notice names the new session")
          .toHaveText(
            "Агент «Воркер 1»: новая сессия, Codex · GPT-6.2 mini → Claude · Opus 5.5.",
            quick,
          );
        await expect(state).toContainText("работает");
        // The agent's task opens on «Задачи».
        await agent
          .getByRole("button", {
            name: "F-412 Экран оплаты картой",
            exact: true,
          })
          .click();
        await expect
          .soft(projectTab(page, "Задачи"), "the task opens on «Задачи»")
          .toHaveAttribute("aria-selected", "true", quick);
        await expect(viewTitle(page, "Экран оплаты картой")).toBeFocused();
        await expect(backButton(page, "К агенту «Воркер 1»")).toBeVisible();
        const history = view(page, "Экран оплаты картой")
          .getByRole("list", { name: "Кто кому передал" })
          .getByRole("listitem");
        await expect
          .soft(history.last(), "the history keeps the role")
          .toContainText("Воркер 1: новая сессия", quick);
        expect(
          errors,
          "browser console errors and uncaught exceptions",
        ).toEqual([]);
      });

    test("the team views work from the keyboard with a visible focus ring", async ({
      page,
    }) => {
      await openPage(page, "/?project=demo-lotos&tab=tasks");

      const tasks = await tabWalk(page, tasksPanel(page));
      expect(tasks.reached, "Tab order on «Задачи»").toEqual(tasks.expected);
      expect
        .soft(tasks.withoutRing, "«Задачи» controls without a ring")
        .toEqual([]);

      // A task opens with Enter; its controls follow in order.
      await board(page)
        .getByRole("button", { name: "F-415 Поиск по адресу" })
        .focus();
      await page.keyboard.press("Enter");
      await expect(viewTitle(page, "Поиск по адресу")).toBeFocused();
      const task = await tabWalk(page, view(page, "Поиск по адресу"));
      expect(task.reached, "Tab order in the task").toEqual(task.expected);
      expect(task.withoutRing, "task controls without a ring").toEqual([]);
      await backButton(page, "Все задачи").focus();
      await page.keyboard.press("Enter");

      // «Агенты» from the tab bar, then an agent, its controls and its
      // confirmation dialog.
      await projectTab(page, "Задачи").focus();
      await page.keyboard.press("ArrowRight");
      await expect(projectTab(page, "Агенты")).toHaveAttribute(
        "aria-selected",
        "true",
      );
      const agents = await tabWalk(page, agentsPanel(page));
      expect(agents.reached, "Tab order on «Агенты»").toEqual(agents.expected);
      expect(agents.withoutRing, "«Агенты» controls without a ring").toEqual(
        [],
      );
      await roster(page)
        .getByRole("button", { name: "Воркер 1", exact: true })
        .focus();
      await page.keyboard.press("Enter");
      await expect(viewTitle(page, "Воркер 1")).toBeFocused();
      const agent = view(page, "Воркер 1");
      const walk = await tabWalk(page, agent);
      expect
        .soft(walk.reached, "Tab order in the agent view")
        .toEqual(walk.expected);
      expect(walk.withoutRing, "agent controls without a ring").toEqual([]);

      const stop = control(agent, "Остановить");
      await stop.focus();
      await page.keyboard.press("Enter");
      const confirm = page.getByRole("dialog", {
        name: "Остановить агента «Воркер 1»?",
      });
      await expect(confirm).toBeVisible();
      await expect(
        confirm.getByRole("button", { name: "Отмена", exact: true }),
      ).toBeFocused();
      await page.keyboard.press("Tab");
      const confirmStop = confirm.getByRole("button", {
        name: "Остановить",
        exact: true,
      });
      await expect(confirmStop).toBeFocused();
      expect(
        await confirmStop.evaluate(
          (element) =>
            element.matches(":focus-visible") &&
            Number.parseFloat(getComputedStyle(element).outlineWidth) >= 2,
        ),
        "confirm button ring",
      ).toBe(true);
      await page.keyboard.press("Escape");
      await expect(confirm, "Escape closes the dialog").toBeHidden(quick);
      await expect(stop, "Escape returns focus to Остановить").toBeFocused(
        quick,
      );
      await expect(agent.locator(".agent-head-state")).toContainText(
        "работает",
      );
    });

    if (width === 390)
      test("back returns focus to the control that opened the view", async ({
        page,
      }) => {
        await openPage(page, "/?project=demo-lotos&tab=tasks");
        const task = await openTask(
          page,
          "F-409 Вход по почте",
          "Вход по почте",
        );
        // Ревьюер 1 holds F-409 and writes its review: one control in the head
        // and one in the review card open the same agent.
        const holder = task
          .locator("dd")
          .getByRole("button", { name: "Ревьюер 1", exact: true });
        const reviewer = task
          .getByRole("region", { name: "Ревью" })
          .getByRole("button", { name: "Ревьюер 1", exact: true });
        const toTask = backButton(page, "К задаче F-409");

        await reviewer.focus();
        await page.keyboard.press("Enter");
        await expect(viewTitle(page, "Ревьюер 1")).toBeFocused();
        await toTask.click();
        await expect
          .soft(reviewer, "back to Ревьюер 1 in the review card")
          .toBeFocused(quick);

        await holder.focus();
        await page.keyboard.press("Enter");
        await expect(viewTitle(page, "Ревьюер 1")).toBeFocused();
        await toTask.click();
        await expect
          .soft(holder, "back to Ревьюер 1 in the head")
          .toBeFocused(quick);
      });

    if (width === 390)
      test("back from an agent returns to its task after «Задачи» moved on", async ({
        page,
      }) => {
        await openPage(page, "/?project=demo-lotos&tab=tasks");
        const task = await openTask(
          page,
          "F-409 Вход по почте",
          "Вход по почте",
        );
        const reviewer = task
          .getByRole("region", { name: "Ревью" })
          .getByRole("button", { name: "Ревьюер 1", exact: true });
        await reviewer.click();
        await expect(projectTab(page, "Агенты")).toHaveAttribute(
          "aria-selected",
          "true",
        );
        await expect(viewTitle(page, "Ревьюер 1")).toBeFocused();

        // «Задачи» moves on to another task while «Агенты» keeps the reviewer.
        await showTab(page, "Задачи");
        await back(page, "Все задачи");
        await openTask(page, "F-415 Поиск по адресу", "Поиск по адресу");
        await showTab(page, "Агенты");
        const agent = view(page, "Ревьюер 1");
        await expect(agent).toBeVisible();

        await expect
          .soft(backButton(page, "К задаче F-409"), "back still leads to F-409")
          .toBeVisible(quick);
        await agent.locator(".team-back").click();
        await expect(projectTab(page, "Задачи")).toHaveAttribute(
          "aria-selected",
          "true",
        );
        await expect
          .soft(viewTitle(page, "Вход по почте"), "back lands on F-409")
          .toBeVisible(quick);
        await expect
          .soft(reviewer, "back to Ревьюер 1 in F-409's review card")
          .toBeFocused(quick);
      });

    if (width === 390)
      test(
        "a spent account is marked and leaves the agent at its limit",
        { tag: "@nightly-webkit" },
        async ({ page }) => {
          const errors = collectErrors(page);
          await openPage(
            page,
            "/?data=worst&project=worst-payments-gateway&tab=agents",
          );
          const lead = await openAgent(page, "Лид");
          await control(lead, "Сменить аккаунт").click();
          const accounts = page.getByRole("dialog", {
            name: "Аккаунт агента «Лид»",
          });
          const spent = accounts.getByRole("radio", { name: /^claude-2 / });
          await expect
            .soft(spent, "the spent account is marked")
            .toHaveAccessibleName(/лимит исчерпан, сброс в 13:00$/, quick);
          await expect
            .soft(
              accounts.getByRole("radio", { checked: true }),
              "a working account is offered first",
            )
            .toHaveAccessibleName(/^aleksandra\.wisniewska-kowalczyk@/, quick);

          await spent.check();
          await accounts
            .getByRole("button", { name: "Сменить аккаунт", exact: true })
            .click();
          await expect(accounts).toBeHidden();
          await expect(
            lead.locator(".agent-head-state"),
            "a spent account leaves the agent at its limit",
          ).toContainText("лимит исчерпан · сброс в 13:00");
          await expect(lead).toContainText(
            "Лимит аккаунта claude-2 исчерпан, сброс в 13:00. Можно сменить аккаунт.",
          );
          await expect(control(lead, "Сменить аккаунт")).toHaveAttribute(
            "data-suggested",
            "",
          );
          expect(
            errors,
            "browser console errors and uncaught exceptions",
          ).toEqual([]);
        },
      );
  });
}

test.describe("Overview with a full project limits preview", () => {
  test.use({ viewport: { width: 1440, height: 900 } });

  test(
    "Usage stays beside the limits and follows Load in keyboard order",
    {
      tag: "@chromium",
    },
    async ({ page }) => {
      await openPage(page, "/?project=demo-lotos");
      const limits = summaryCard(page, "Лимиты проекта");
      const rows = limits.locator("[data-account]:visible");
      const load = overview(page).locator('[data-block="load"]');
      const deploy = overview(page).locator('[data-block="deploy"]');
      const usage = overview(page).locator('[data-block="spend"]');
      const usageToggle = usage.getByRole("button", {
        name: /^Расход/,
      });
      const usageLink = usage.getByRole("link", {
        name: "Весь расход",
        exact: true,
      });
      await expect(rows).toHaveCount(3);
      await expect(usageLink).toBeVisible();
      await page.evaluate(() => document.fonts.ready);
      const location = async () => {
        const above = (await load.boundingBox())!;
        const box = (await usage.boundingBox())!;
        return {
          offset: box.y - above.y - above.height,
          x: box.x - above.x,
          width: box.width,
        };
      };
      const folded = await location();
      expect(folded.x).toBe(0);
      expect(folded.width).toBe((await load.boundingBox())?.width);
      expect(folded.offset).toBeCloseTo(12, 0);
      await limits.getByRole("button", { name: "Показать все (4)" }).click();
      await expect(rows).toHaveCount(4);
      expect(await location()).toEqual(folded);
      await limits
        .getByRole("button", { name: "Свернуть", exact: true })
        .click();
      await expect(rows).toHaveCount(3);
      expect(await location()).toEqual(folded);

      await load.getByRole("button", { name: /Нагрузка/ }).focus();
      await page.keyboard.press("Tab");
      await expect(usageToggle).toBeFocused();
      await page.keyboard.press("Tab");
      await expect(usageLink).toBeFocused();
      await page.keyboard.press("Tab");
      await expect(
        deploy.getByRole("button", { name: /Деплой/ }),
      ).toBeFocused();

      await openPage(page, "/?data=worst&project=worst-payments-gateway");
      await expect(limits.locator(".ov-limit-windows:visible")).toHaveCount(0);
      await expect(usageLink).toBeVisible();
      const statusLoad = (await load.boundingBox())!;
      const statusUsage = (await usage.boundingBox())!;
      expect(statusUsage.x).toBe(statusLoad.x);
      expect(statusUsage.width).toBe(statusLoad.width);
      expect(statusUsage.y - statusLoad.y - statusLoad.height).toBeCloseTo(
        12,
        0,
      );
    },
  );
});

test(
  "the Usage link stays on one line and inside its narrow card at 1200px",
  { tag: "@webkit" },
  async ({ page }) => {
    await page.setViewportSize({ width: 1200, height: 900 });
    await openPage(page, "/?project=demo-lotos");
    const limits = summaryCard(page, "Лимиты проекта");
    const usage = overview(page).locator('[data-block="spend"]');
    const load = overview(page).locator('[data-block="load"]');
    const link = usage.getByRole("link", { name: "Весь расход", exact: true });
    await expect(limits.locator(".ov-limit-windows:visible")).toHaveCount(3);
    await expect(link).toBeVisible();
    await page.evaluate(() => document.fonts.ready);
    await expect
      .poll(async () => (await usage.boundingBox())?.width)
      .toBe((await load.boundingBox())?.width);
    expect(
      await link.evaluate((anchor) => {
        const label = Array.from(anchor.childNodes).find(
          (node) =>
            node.nodeType === Node.TEXT_NODE && node.textContent?.trim(),
        );
        if (!label) return false;
        const text = document.createRange();
        text.selectNodeContents(label);
        const bounds = anchor.closest(".ov-card")!.getBoundingClientRect();
        const lines = text.getClientRects();
        const [line] = Array.from(lines);
        return (
          lines.length === 1 &&
          line != null &&
          line.left >= bounds.left &&
          line.right <= bounds.right
        );
      }),
    ).toBe(true);
  },
);

test(
  "Usage follows Load in the narrow Overview column",
  { tag: "@webkit" },
  async ({ page }) => {
    await page.setViewportSize({ width: 1200, height: 900 });
    await openPage(page, "/?project=demo-lotos");
    const limits = summaryCard(page, "Лимиты проекта");
    const load = overview(page).locator('[data-block="load"]');
    const expense = overview(page).locator('[data-block="spend"]');
    await expect(limits.locator(".ov-limit-windows:visible")).toHaveCount(3);
    await expect(expense).toBeVisible();
    await page.evaluate(() => document.fonts.ready);
    await expect
      .poll(async () => {
        const [spend, above] = await Promise.all([
          expense.boundingBox(),
          load.boundingBox(),
        ]);
        return spend && above
          ? { left: spend.x - above.x, width: spend.width - above.width }
          : null;
      })
      .toEqual({ left: 0, width: 0 });
    const spend = (await expense.boundingBox())!;
    const above = (await load.boundingBox())!;
    expect(spend.y - (above.y + above.height)).toBeCloseTo(12, 0);
    await load.getByRole("button", { name: /Нагрузка/ }).focus();
    await page.keyboard.press("Tab");
    await expect(
      expense.getByRole("button", { name: /^Расход/ }),
    ).toBeFocused();
  },
);

test(
  "open Expense fits the narrow Overview column at 1200px",
  {
    annotation: {
      type: "why-engines",
      description:
        "Chromium and WebKit wrap and measure the Expense text inside their own card containers.",
    },
  },
  async ({ page }) => {
    await page.setViewportSize({ width: 1200, height: 900 });
    await openPage(page, "/?project=demo-lotos");
    const expense = overview(page).locator('[data-block="spend"]');
    const toggle = expense.getByRole("button", { name: /^Расход/ });
    await toggle.press("Enter");
    const panel = expense.locator(".ov-row-panel");
    await expect(panel).toBeVisible();
    await expect(panel.locator(".ov-spend-model")).toHaveCount(3);
    await panel.locator("summary").click();
    await page.evaluate(() => document.fonts.ready);

    const content = await expense.evaluate((card) => {
      const area = card.getBoundingClientRect();
      const table = card.querySelector(".ov-spend-table");
      const selectors =
        ".ov-spend-summary, .usage-kinds dt, .usage-kinds dd, .ov-spend-table th, .ov-spend-table td, .ov-spend-model-name";
      const clipped = Array.from(card.querySelectorAll<HTMLElement>(selectors))
        .filter((element) => {
          if (!element.getClientRects().length) return false;
          const bounds = element.getBoundingClientRect();
          if (element.scrollWidth > element.clientWidth + 1) return true;
          return bounds.left < area.left - 1 || bounds.right > area.right + 1;
        })
        .map((element) => element.textContent?.trim());
      return {
        columns: table?.querySelectorAll("thead th").length,
        clipped,
      };
    });
    expect(content).toEqual({ columns: 4, clipped: [] });
  },
);
