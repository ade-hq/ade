import {
  expect,
  test,
  type Locator,
  type Page,
  type TestInfo,
} from "@playwright/test";
import { shot } from "./support/core-build";

// ADE-171 (S3-T6): the parts of a task that the task journal adds, on demo
// data (tasks.md 9.2). Гранит carries a task for each state: every status,
// every delivery state, a stale and a carried review, the lead's check of a
// fix, the same-maker exception, a replaced author, the nine merge items
// failing, a stack of two, a merge without approval, a closed task of each
// outcome and one with missing fields, the owner's questions and the merge
// policy. 数据同步服务 (worst) has 300 tasks and the longest values. Each
// state is captured at 390 x 844 and 1440 x 900 in both browsers.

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

/**
 * Elements that stick out of the part they are in, sideways: a long title,
 * finding, branch or path that does not wrap.
 */
function outOfCells(root: Locator): Promise<string[]> {
  return root.evaluate((element) => {
    const found: string[] = [];
    for (const cell of element.querySelectorAll<HTMLElement>(
      ".task-part, .team-view-head",
    )) {
      const box = cell.getBoundingClientRect();
      if (box.width === 0) continue;
      for (const inner of cell.querySelectorAll<HTMLElement>("*")) {
        const rect = inner.getBoundingClientRect();
        if (rect.width === 0 || rect.height === 0) continue;
        if (rect.left < box.left - 1 || rect.right > box.right + 1)
          found.push(
            `${inner.tagName.toLowerCase()}.${inner.className} in ${cell.className}`,
          );
      }
    }
    return found.slice(0, 10);
  });
}

async function capture(
  page: Page,
  info: TestInfo,
  name: string,
  target: Locator | null = null,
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
    path: info.outputPath(`${info.project.name}-${width}-tasks-${name}.png`),
    animations: "disabled",
  });
}

function tabBar(page: Page) {
  return page.getByRole("tablist", { name: "Разделы проекта", exact: true });
}

function projectTab(page: Page, name: string) {
  return tabBar(page).getByRole("tab", { name, exact: true });
}

function tasksPanel(page: Page) {
  return page.getByRole("tabpanel", { name: "Задачи", exact: true });
}

function overview(page: Page) {
  return page.getByRole("tabpanel", { name: "Обзор", exact: true });
}

function board(page: Page) {
  return tasksPanel(page).locator(".board-columns");
}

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

/** Opens a task from its board column. */
async function openTask(page: Page, key: string, title: string) {
  await showTab(page, "Задачи");
  const tasks = tasksPanel(page);
  const row = tasks.getByRole("button", {
    name: `${key} ${title}`,
    exact: true,
  });
  await row.click();
  await expect(viewTitle(page, title)).toBeFocused();
  return view(page, title);
}

function part(task: Locator, name: string) {
  return task.getByRole("region", { name, exact: true });
}

/** On a phone a part is one line until it is opened. */
async function openPart(task: Locator, name: string) {
  const toggle = part(task, name).locator(".task-part-toggle");
  if ((await toggle.count()) === 0) return;
  if ((await toggle.getAttribute("aria-expanded")) === "false")
    await toggle.click();
  await expect(toggle).toHaveAttribute("aria-expanded", "true");
}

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
      control.setAttribute("data-tasks-probe", String(index)),
    );
    return controls.map((_, index) => String(index));
  });
  expect(expected.length).toBeGreaterThan(2);
  await root.locator('[data-tasks-probe="0"]').focus();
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
        probe: element.getAttribute("data-tasks-probe") ?? element.tagName,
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

const granit = "/?project=demo-granit";

for (const { width, height } of [
  { width: 390, height: 844 },
  { width: 1440, height: 900 },
]) {
  const phone = width < 704;

  test.describe(`Task parts at ${width}px`, () => {
    test.use({
      viewport: { width, height },
      isMobile: phone,
      hasTouch: phone,
    });
    test.describe.configure({ timeout: 90_000 });

    test("the board and a task in each status", async ({ page }, info) => {
      await openPage(page, `${granit}&tab=tasks`);
      await expect(
        board(page).getByRole("button", { name: /^F-90 Ответы об ошибках/ }),
      ).toBeVisible();
      await expect(
        board(page)
          .getByRole("list", { name: "Готово", exact: true })
          .getByRole("listitem"),
      ).toHaveCount(4);
      expect(await horizontalOverflow(page), "board").toEqual([]);
      await capture(page, info, "board", tabBar(page));

      for (const [key, title, status, name] of [
        ["F-91", "Ключи API с ограничением по IP", "агент работает", "working"],
        ["F-94", "Идемпотентность POST /v2/payments", "ждёт", "waiting"],
        ["F-90", "Ответы об ошибках в формате RFC 9457", "ждёт вас", "owner"],
        [
          "F-93",
          "Вебхуки о смене статуса заказа",
          "вернули на доработку",
          "returned",
        ],
        [
          "F-103",
          "Ограничение размера тела запроса",
          "проверки не прошли",
          "failed",
        ],
        ["F-99", "Заголовок X-Request-Id во всех ответах", "влита", "merged"],
        ["F-100", "Экспорт заказов в XML", "отменена", "closed"],
      ] as const) {
        const task = await openTask(page, key, title);
        await expect(
          task.locator(".team-view-head .team-badges"),
          key,
        ).toContainText(status);
        expect(await horizontalOverflow(page), key).toEqual([]);
        await capture(page, info, `status-${name}`, task);
        await page
          .getByRole("article")
          .getByRole("button", { name: "Все задачи", exact: true })
          .click();
      }
    });

    // What no width changes runs at one width.
    if (width === 390)
      test(
        "on a phone the first part that needs attention is open",
        { tag: "@nightly-webkit" },
        async ({ page }) => {
          await openPage(page, `${granit}&tab=tasks`);
          // F-90 asks the owner a question: the messages come first.
          let task = await openTask(
            page,
            "F-90",
            "Ответы об ошибках в формате RFC 9457",
          );
          const toggle = (name: string) =>
            part(task, name).locator(".task-part-toggle");
          await expect(toggle("Переписка агентов")).toHaveAttribute(
            "aria-expanded",
            "true",
          );
          for (const name of ["Путь задачи", "Запрос", "Ревью", "Проверки"])
            await expect(toggle(name), name).toHaveAttribute(
              "aria-expanded",
              "false",
            );
          // Each folded part says in one line what is in it.
          await expect(toggle("Путь задачи")).toContainText("сейчас: Лид");
          await page
            .getByRole("article")
            .getByRole("button", { name: "Все задачи", exact: true })
            .click();
          // F-92's worker stopped without returning it: the path comes first.
          task = await openTask(
            page,
            "F-92",
            "Пагинация курсором в /v2/orders",
          );
          await expect(toggle("Путь задачи")).toHaveAttribute(
            "aria-expanded",
            "true",
          );
          await expect(part(task, "Путь задачи")).toContainText(
            "ход закончен, задача не сдана",
          );
        },
      );

    test("the request and how far each message got", async ({ page }, info) => {
      await openPage(page, `${granit}&tab=tasks`);
      const task = await openTask(
        page,
        "F-91",
        "Ключи API с ограничением по IP",
      );
      await openPart(task, "Запрос");
      const request = part(task, "Запрос");
      await expect(request.locator("blockquote")).toContainText(
        "партнёры просят чтобы ключ работал только с их серверов",
      );
      await expect(request).toContainText("вчера, 17:40, чат с ПМ");
      await expect(request).toContainText("CIDR");

      await openPart(task, "Переписка агентов");
      const thread = task.getByRole("list", { name: "Переписка агентов" });
      await expect(thread.getByRole("listitem")).toHaveCount(6);
      for (const delivery of [
        "прочитано",
        "доставлено",
        "ждёт паузы агента",
        "прочтёт, когда проверит почту",
        "агент остановлен, прочтёт после запуска",
        "не дошло",
      ])
        await expect(thread, delivery).toContainText(delivery);
      expect(await horizontalOverflow(page), "thread").toEqual([]);
      await capture(page, info, "delivery", part(task, "Переписка агентов"));

      // The owner writes to the holder; it waits until the agent reads mail.
      await part(task, "Переписка агентов")
        .getByRole("textbox", { name: "Кому: Воркер 2" })
        .fill("Проверь ещё адреса за NAT.");
      await part(task, "Переписка агентов")
        .getByRole("button", { name: "Отправить", exact: true })
        .click();
      await expect(thread.getByRole("listitem")).toHaveCount(7);
      await expect(thread.getByRole("listitem").last()).toContainText(
        "Проверь ещё адреса за NAT.",
      );
      await expect(thread.getByRole("listitem").last()).toContainText(
        "прочтёт, когда проверит почту",
      );
    });

    test("review rounds: stale, carried, the lead's check, the same maker", async ({
      page,
    }, info) => {
      await openPage(page, `${granit}&tab=tasks`);
      let task = await openTask(page, "F-93", "Вебхуки о смене статуса заказа");
      await openPart(task, "Ревью");
      let review = part(task, "Ревью");
      await expect(review).toContainText("кругов в этом открытии: 2 из 2");
      await expect(review).toContainText("для старого коммита 3f2a9c1");
      await expect(review).toContainText(
        "не названы в отчёте: src/webhooks/retry.rs",
      );
      const findings = review.getByRole("list", { name: "Замечания" });
      await expect(findings.getByRole("listitem")).toHaveCount(3);
      await expect(findings.getByRole("listitem").first()).toContainText(
        "мелкое",
      );
      await expect(findings.getByRole("listitem").first()).toContainText(
        "блокирует",
      );
      await expect(findings.getByRole("listitem").first()).toContainText(
        "не закрыто",
      );
      await expect(findings).toContainText("снято: так в соседних модулях");
      // A round's report opens in place.
      await review
        .getByRole("button", { name: "Отчёт: Круг 2", exact: true })
        .click();
      await expect(review.locator(".review-report-text")).toBeVisible();
      await capture(page, info, "review-stale", review);

      await page
        .getByRole("article")
        .getByRole("button", { name: "Все задачи", exact: true })
        .click();
      task = await openTask(page, "F-94", "Идемпотентность POST /v2/payments");
      await openPart(task, "Ревью");
      review = part(task, "Ревью");
      await expect(review).toContainText(
        "ревью перенесено с c41d7e2, изменение то же",
      );
      await expect(review).toContainText("правку проверил лид");
      await expect(review).toContainText("исправлено: c41d7e2");
      await expect(review).toContainText("отложено в F-104");
      await capture(page, info, "review-carried", review);

      await page
        .getByRole("article")
        .getByRole("button", { name: "Все задачи", exact: true })
        .click();
      task = await openTask(page, "F-95", "Кэш ответов каталога");
      await openPart(task, "Ревью");
      review = part(task, "Ревью");
      await expect(review).toContainText(
        "тот же поставщик модели: на проекте только аккаунты Claude",
      );
      await expect(review).toContainText(
        "файлы вне проверенного изменения: src/cache/ttl.rs",
      );
      await expect(review).toContainText("почему правка всё ещё одна:");
      expect(await horizontalOverflow(page), "review").toEqual([]);
      await capture(page, info, "review-same-maker", review);
    });

    test("check attempts, the nine merge items, a stack and a merge without approval", async ({
      page,
    }, info) => {
      await openPage(page, `${granit}&tab=tasks`);
      let task = await openTask(page, "F-95", "Кэш ответов каталога");
      await openPart(task, "Проверки");
      const checks = part(task, "Проверки");
      const attempts = checks.getByRole("list", { name: "Попытки" });
      await expect(attempts).toHaveCount(2);
      await expect(attempts.first().getByRole("listitem")).toHaveCount(3);
      await expect(checks).toContainText("не считается: заменена перезапуском");
      await expect(checks).toContainText(
        "не считается: прогон другого коммита",
      );
      await expect(checks).toContainText("не считается: прогон из форка");
      await expect(attempts.first().getByRole("link").first()).toHaveAttribute(
        "href",
        /\/actions\/runs\/518\/attempts\/2$/,
      );
      await capture(page, info, "check-attempts", checks);

      await page
        .getByRole("article")
        .getByRole("button", { name: "Все задачи", exact: true })
        .click();
      task = await openTask(page, "F-96", "Перенос заказов в схему v2");
      await openPart(task, "Слияние");
      const merge = part(task, "Слияние");
      const items = merge.locator(".merge-item");
      await expect(items).toHaveCount(9);
      for (const reason of [
        "ветка main ушла вперёд",
        "проверка не прошла",
        "в ветке есть коммит новее",
        "в рабочей папке есть несохранённое",
        "ревью просит правок",
        "ревьюер от того же поставщика, нужен от другого",
        "есть незакрытые замечания",
        "не все файлы названы в отчёте",
        "в коммите подпись ИИ",
      ])
        await expect(merge, reason).toContainText(reason);
      await expect(merge.locator('.merge-item[data-state="fail"]')).toHaveCount(
        9,
      );
      // The policy's target by its name, not «основная ветка».
      await expect(merge).toContainText("ветка содержит свежий main");
      expect(await horizontalOverflow(page), "merge items").toEqual([]);
      await capture(page, info, "merge-failing", merge);

      await page
        .getByRole("article")
        .getByRole("button", { name: "Все задачи", exact: true })
        .click();
      task = await openTask(page, "F-98", "Схема v2: перенос данных");
      await expect(task.locator(".team-facts")).toContainText("F-97");
      await openPart(task, "Слияние");
      const stack = part(task, "Слияние");
      await expect(stack).toContainText("Стопка: F-97 → F-98");
      await expect(stack.locator(".merge-member")).toHaveCount(2);
      await expect(stack).toContainText("проверки ещё идут");
      await expect(stack).toContainText("ветка содержит свежий main");
      await capture(page, info, "merge-stack", stack);

      await page
        .getByRole("article")
        .getByRole("button", { name: "Все задачи", exact: true })
        .click();
      task = await openTask(
        page,
        "F-99",
        "Заголовок X-Request-Id во всех ответах",
      );
      await openPart(task, "Слияние");
      const merged = part(task, "Слияние");
      await expect(merged).toContainText("влито без проверки");
      await expect(merged).toContainText("Слияние никто не одобрял.");
      await expect(merged).toContainText("способ: перемотка ветки");
      await expect(merged).toContainText("коммиты: a17c3e0");
      await capture(page, info, "merge-unapproved", merged);

      // The author changed in mid-task: Воркер 3 went on for Воркер 2.
      await openPart(task, "Путь задачи");
      // A step names its holder only where that adds a name: «Лид» once.
      await expect(
        task.getByRole("list", { name: "Путь задачи" }).getByRole("listitem"),
      ).toHaveText([
        /^ПМ$/,
        /^Лид$/,
        /^Воркер\s*Воркер 3$/,
        /^Ревью\s*Ревьюер 1$/,
        /^Слияние$/,
      ]);
      const history = task.getByRole("list", { name: "Кто кому передал" });
      await expect(history).toContainText("Воркер 3 продолжил за Воркер 2");
      await expect(history).toContainText("кончился лимит");
      await capture(page, info, "replaced-author", part(task, "Путь задачи"));
    });

    test("a required job without a result keeps the head from passing", async ({
      page,
    }, info) => {
      await openPage(page, `${granit}&tab=tasks`);
      const task = await openTask(page, "F-97", "Схема v2: таблицы");
      const checks = part(task, "Проверки");
      // The core's state, not the jobs that have a result: on a phone the
      // folded line, on a wide screen the part's badge.
      await expect(
        checks.locator(
          phone ? ".task-part-summary" : ".team-card-head .team-badge",
        ),
      ).toHaveText("нет результата");
      await openPart(task, "Проверки");
      // Each required job by the result the core decides by.
      const jobs = checks.getByRole("list", { name: "Нужные проверки" });
      await expect(jobs.locator(":scope > li.check")).toHaveCount(2);
      await expect(
        jobs.locator('li.check[data-status="passed"]'),
      ).toContainText("gate");
      await expect(
        jobs.locator('li.check[data-status="missing"]'),
      ).toContainText("e2e");
      // Why it has no result, where it says so.
      await expect(
        jobs.locator('li.check[data-status="missing"]'),
      ).toContainText("нужен прогон ветки: прогон для pull request не в счёт");
      // Every run stays in its own list: e2e's pull-request run is there,
      // and it says the rules do not count it.
      const history = checks.getByRole("list", {
        name: "Все прогоны этого коммита",
      });
      await expect(history.locator(":scope > li.check")).toHaveCount(2);
      await expect(history.locator(".check-attempt").last()).toContainText(
        "не считается: этот прогон был для pull request, а для слияния нужен прогон ветки",
      );
      expect(await horizontalOverflow(page), "missing job").toEqual([]);
      await capture(page, info, "checks-missing", checks);
    });

    if (width === 390)
      test(
        "the owner writes the first note of an empty thread",
        { tag: "@nightly-webkit" },
        async ({ page }, info) => {
          await openPage(page, `${granit}&tab=tasks`);
          const task = await openTask(page, "F-97", "Схема v2: таблицы");
          await openPart(task, "Переписка агентов");
          const messages = part(task, "Переписка агентов");
          await expect(messages).toContainText(
            "Агенты пока не писали друг другу по этой задаче.",
          );
          const field = messages.getByRole("textbox", { name: "Кому: Лид" });
          await expect(field).toBeVisible();
          await capture(page, info, "write-first", messages);
          await field.fill("Сначала таблицы, потом перенос данных.");
          await messages
            .getByRole("button", { name: "Отправить", exact: true })
            .click();
          const thread = messages.getByRole("list", {
            name: "Переписка агентов",
          });
          await expect(thread.getByRole("listitem")).toHaveCount(1);
          await expect(thread).toContainText(
            "Сначала таблицы, потом перенос данных.",
          );
        },
      );

    test("closed tasks of each outcome and the owner's actions", async ({
      page,
    }, info) => {
      await openPage(page, `${granit}&tab=tasks`);
      for (const [key, title, outcome, name] of [
        ["F-99", "Заголовок X-Request-Id во всех ответах", "влита", "merged"],
        ["F-100", "Экспорт заказов в XML", "отменена", "abandoned"],
        [
          "F-101",
          "Старый поиск по артикулу",
          "заменена задачей F-104",
          "superseded",
        ],
        [
          "F-102",
          "Импорт заказов из старой учётной системы",
          "исход неизвестен",
          "unknown",
        ],
      ] as const) {
        const task = await openTask(page, key, title);
        const close = part(task, "Как закрыта");
        await expect(
          close.locator(".task-part-toggle, .team-card-head"),
        ).toContainText(outcome);
        await openPart(task, "Как закрыта");
        if (key === "F-102") {
          // Brought over from another tracker: most fields were never recorded.
          await expect(close.locator("dd[data-missing]")).toHaveCount(8);
          await expect(close.getByText("не записано")).toHaveCount(8);
          await expect(close.getByText("введено вручную")).toHaveCount(2);
        }
        expect(await horizontalOverflow(page), key).toEqual([]);
        await capture(page, info, `closed-${name}`, close);
        await page
          .getByRole("article")
          .getByRole("button", { name: "Все задачи", exact: true })
          .click();
      }

      // Reopen: Esc leaves the form, then the reason is required.
      let task = await openTask(page, "F-100", "Экспорт заказов в XML");
      const reopen = task.getByRole("button", {
        name: "Открыть снова",
        exact: true,
      });
      await reopen.click();
      const form = task.getByRole("form", { name: "Открыть F-100 снова" });
      await expect(
        form.getByRole("textbox", { name: "Причина" }),
      ).toBeFocused();
      await page.keyboard.press("Escape");
      await expect(form).toHaveCount(0);
      await expect(reopen).toBeFocused();
      await reopen.click();
      await form
        .getByRole("textbox", { name: "Причина" })
        .fill("Клиент снова просит XML");
      await capture(page, info, "reopen-form", form);
      await form.getByRole("button", { name: "Открыть снова" }).click();
      await expect(task.locator(".team-view-head .team-badges")).toContainText(
        "ждёт",
      );
      await openPart(task, "Путь задачи");
      await expect(
        task.getByRole("list", { name: "Кто кому передал" }),
      ).toContainText("открыл снова");

      // Close as replaced by another task.
      await page
        .getByRole("article")
        .getByRole("button", { name: "Все задачи", exact: true })
        .click();
      task = await openTask(page, "F-91", "Ключи API с ограничением по IP");
      await task.getByRole("button", { name: "Закрыть задачу" }).click();
      const closeForm = task.getByRole("form", { name: "Закрыть F-91" });
      await closeForm.getByRole("radio", { name: "заменена" }).check();
      await closeForm
        .getByRole("textbox", { name: "Ключ задачи, которая её заменила" })
        .fill("F-104");
      await capture(page, info, "close-form", closeForm);
      await closeForm
        .getByRole("button", { name: "Закрыть", exact: true })
        .click();
      await expect(task.locator(".team-view-head .team-badges")).toContainText(
        "заменена задачей F-104",
      );

      // Recall a task whose worker stopped without returning it.
      await page
        .getByRole("article")
        .getByRole("button", { name: "Все задачи", exact: true })
        .click();
      task = await openTask(page, "F-92", "Пагинация курсором в /v2/orders");
      await expect(task.locator(".team-view-head")).toContainText(
        "ход закончен, задача не сдана",
      );
      await task.getByRole("button", { name: "Отозвать", exact: true }).click();
      const recall = task.getByRole("form", { name: "Отозвать F-92" });
      await recall
        .getByRole("textbox", { name: "Причина" })
        .fill("Воркер молчит полчаса");
      await recall
        .getByRole("button", { name: "Отозвать", exact: true })
        .click();
      await expect(task.locator(".team-facts")).toContainText("Лид");
      await expect(task.locator(".team-view-head")).not.toContainText(
        "ход закончен, задача не сдана",
      );
    });

    test("«Ждёт вас» shows the questions, and an answer takes one away", async ({
      page,
    }, info) => {
      await openPage(page, granit);
      const waiting = overview(page).getByRole("region", {
        name: "Ждёт вас",
        exact: true,
      });
      const questions = waiting.getByRole("list", { name: "Вопросы вам" });
      await expect(questions.getByRole("listitem")).toHaveCount(2);
      const row = questions.getByRole("button", {
        name: /^Поле instance.* Лид/,
      });
      await row.click();
      await expect(row).toHaveAttribute("aria-expanded", "true");
      const field = questions.getByRole("textbox", {
        name: "Ваш ответ роли «Лид»",
      });
      await expect(field).toBeFocused();
      await expect(
        questions.getByRole("button", {
          name: "Открыть задачу F-90",
          exact: true,
        }),
      ).toBeVisible();
      await expect(questions).not.toContainText("F-90 · Лид");
      expect(await horizontalOverflow(page), "question").toEqual([]);
      await capture(page, info, "waiting-question", waiting);

      await field.fill("id запроса: путь клиенты и так знают");
      await questions
        .getByRole("button", { name: "Ответить", exact: true })
        .click();
      await expect(questions.getByRole("listitem")).toHaveCount(1);
      await expect(waiting).not.toContainText("Поле instance");

      // The answer is in the task's thread, and nothing asks there any more.
      const task = await openTask(
        page,
        "F-90",
        "Ответы об ошибках в формате RFC 9457",
      );
      await openPart(task, "Переписка агентов");
      const thread = task.getByRole("list", { name: "Переписка агентов" });
      await expect(thread.getByRole("listitem")).toHaveCount(2);
      await expect(thread.getByRole("listitem").last()).toContainText(
        "id запроса: путь клиенты и так знают",
      );
      await expect(
        thread.getByRole("textbox", { name: "Ваш ответ роли «Лид»" }),
      ).toHaveCount(0);
    });

    test("the merge policy in «Настройки»", async ({ page }, info) => {
      await openPage(page, `${granit}&tab=settings`);
      const policy = page.getByRole("region", { name: "Слияние", exact: true });
      await expect(
        policy.getByRole("combobox", { name: "Кто проверяет" }),
      ).toContainText("Модель другого поставщика");
      const rounds = policy.getByRole("combobox", { name: "Кругов ревью" });
      await expect(rounds).toContainText("2 круга");
      await expect(
        policy.getByRole("combobox", { name: "Какие проверки нужны" }),
      ).toContainText("Только названные");
      await expect(
        policy.getByRole("textbox", { name: "Названия проверок" }),
      ).toHaveValue("gate");
      await expect(
        policy.getByRole("textbox", { name: "Целевая ветка" }),
      ).toHaveValue("main");
      expect(await horizontalOverflow(page), "policy").toEqual([]);
      await capture(page, info, "policy", policy);

      await rounds.click();
      await page.getByRole("option", { name: "3 круга" }).click();
      await expect(rounds).toContainText("3 круга");
      const walk = await tabWalk(page, policy);
      expect(walk.reached, "Tab order in «Слияние»").toEqual(walk.expected);
      expect(walk.withoutRing, "controls without a ring").toEqual([]);
    });

    test("the worst case stays in its cells", async ({ page }, info) => {
      await openPage(
        page,
        "/?data=worst&project=worst-shuju-tongbu-fuwu&tab=tasks",
      );
      await expect(
        tasksPanel(page).locator(".board-heading .count"),
      ).toHaveText("300");
      const done = board(page).locator('[data-column="done"]');
      await expect(done.locator(".count")).toHaveText("260");
      const doneCards = done
        .getByRole("list", { name: "Готово", exact: true })
        .getByRole("listitem");
      await expect(doneCards).toHaveCount(50);
      await expect(board(page).locator("[data-board-card]")).toHaveCount(90);
      // The board's first screen on a phone needs no sideways scroll.
      expect(await horizontalOverflow(page), "board").toEqual([]);
      await capture(page, info, "worst-board", tabBar(page));

      await done
        .getByRole("button", { name: "Показать ещё", exact: true })
        .click();
      await expect(doneCards).toHaveCount(100);
      await expect(done.locator(".count")).toHaveText("260");
      await tasksPanel(page).getByRole("searchbox").fill("SYNC-300");
      await expect(board(page).locator("[data-board-card]")).toHaveCount(1);
      await expect(
        tasksPanel(page).locator(".board-heading .count"),
      ).toHaveText("300");
      const row = board(page).getByRole("button", { name: /^SYNC-300 / });
      await expect(row).toHaveAccessibleName(/^SYNC-300 /);
      await row.click();
      const task = page.getByRole("article").getByRole("group").first();
      await expect(task.getByRole("heading", { level: 3 })).toBeFocused();
      for (const name of [
        "Путь задачи",
        "Запрос",
        "Переписка агентов",
        "Ревью",
        "Проверки",
        "Слияние",
      ])
        await openPart(task, name);
      const review = part(task, "Ревью");
      await expect(
        review
          .getByRole("list", { name: "Круги ревью" })
          .locator('[data-kind="review"]'),
      ).toHaveCount(20);
      await expect(
        review.getByRole("list", { name: "Замечания" }).getByRole("listitem"),
      ).toHaveCount(20);
      expect(
        (await review.locator(".finding-text").first().textContent())?.length,
      ).toBe(4000);
      await expect(
        task
          .getByRole("list", { name: "Переписка агентов" })
          .getByRole("listitem"),
      ).toHaveCount(101);
      expect(
        (await task.getByRole("heading", { level: 3 }).textContent())?.length,
      ).toBe(200);
      expect(await horizontalOverflow(page), "task").toEqual([]);
      expect(await outOfCells(task), "out of a cell").toEqual([]);
      await capture(page, info, "worst-task", task);
      await capture(page, info, "worst-review", review);
      await capture(page, info, "worst-merge", part(task, "Слияние"));
    });

    test("every task control is reachable by keyboard with a ring", async ({
      page,
    }) => {
      await openPage(page, `${granit}&tab=tasks`);
      const task = await openTask(page, "F-95", "Кэш ответов каталога");
      for (const name of [
        "Путь задачи",
        "Переписка агентов",
        "Ревью",
        "Проверки",
        "Слияние",
      ])
        await openPart(task, name);
      const walk = await tabWalk(page, task);
      expect(walk.reached, "Tab order in the task").toEqual(walk.expected);
      expect(walk.withoutRing, "task controls without a ring").toEqual([]);
    });
  });
}
