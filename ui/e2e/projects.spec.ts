import { expect, test, type Page, type TestInfo } from "@playwright/test";
import { shot } from "./support/core-build";

function collectErrors(page: Page): string[] {
  const errors: string[] = [];
  page.on("pageerror", (error) => errors.push(error.message));
  page.on("console", (message) => {
    if (message.type() === "error") errors.push(message.text());
  });
  return errors;
}

/**
 * The document and every scroll container that is wider than its visible box.
 * The document is measured against the test's viewport width: under mobile
 * emulation Chromium widens the layout viewport to fit wide content, so
 * `innerWidth` grows with the overflow and cannot reveal it.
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
      // The project page's tab bar scrolls sideways on purpose.
      if (element.matches('[role="tablist"]')) continue;
      if (element.scrollWidth > element.clientWidth + 1)
        found.push(
          `${element.tagName.toLowerCase()}.${element.className} ${element.scrollWidth} > ${element.clientWidth}`,
        );
    }
    return found;
  }, width);
}

async function capture(page: Page, info: TestInfo, name: string) {
  await page.evaluate(async () => {
    await document.fonts.ready;
  });
  const width = page.viewportSize()?.width ?? 0;
  await shot(page, {
    path: info.outputPath(`${info.project.name}-${width}-${name}.png`),
    fullPage: true,
    animations: "disabled",
  });
}

function projectList(page: Page) {
  return page.getByRole("list", { name: "Список проектов" });
}

function projectLink(page: Page, name: string) {
  return projectList(page).getByRole("link", { name, exact: true });
}

/** The open project's page. The main landmark also holds the rail. */
function projectPage(page: Page) {
  return page.getByRole("article");
}

function projectTitle(page: Page, name: string) {
  return projectPage(page).getByRole("heading", {
    level: 2,
    name,
    exact: true,
  });
}

async function openReady(page: Page, url: string) {
  await page.goto(url);
  await expect(page.locator("[data-ui-ready]")).toBeVisible();
  await expect(
    url.includes("project=")
      ? page.getByRole("heading", { level: 2, name: "Лотос", exact: true })
      : projectLink(page, "Лотос"),
  ).toBeVisible();
}

for (const { width, height } of [
  { width: 320, height: 568 },
  { width: 390, height: 844 },
  { width: 768, height: 1024 },
  { width: 1440, height: 900 },
]) {
  const phone = width < 704;

  test.describe(`Projects at ${width}px`, () => {
    test.use({
      viewport: { width, height },
      isMobile: phone,
      hasTouch: width < 1000,
    });

    test("shows the empty list without console errors or horizontal overflow", async ({
      page,
    }, info) => {
      const errors = collectErrors(page);

      await page.goto("/?data=empty");
      await expect(page.locator("[data-ui-ready]")).toBeVisible();
      await expect(
        page.getByRole("heading", { name: "Проекты", exact: true }),
      ).toBeVisible();
      await expect(
        page.getByRole("region", { name: "Список проектов" }),
      ).toContainText("Здесь появятся ваши проекты и их команды.");
      // On demo data «Новый проект» opens the wizard concept (ADE-10m).
      const addProject = page.getByRole("button", { name: "Новый проект" });
      await expect(addProject).toBeEnabled();
      await expect(addProject).toBeVisible();

      const box = await addProject.boundingBox();
      expect(box).not.toBeNull();
      expect(box?.width).toBeGreaterThanOrEqual(44);
      expect(box?.height).toBeGreaterThanOrEqual(44);

      const layout = await page.evaluate(async () => {
        await document.fonts.ready;
        return {
          viewport: window.innerWidth,
          scrollWidth: document.documentElement.scrollWidth,
          supportsDvh: CSS.supports("min-height", "100dvh"),
          shellHeight: document
            .querySelector(".workspace")
            ?.getBoundingClientRect().height,
          fontsReady: document.fonts.check("16px Inter", "Проекты"),
        };
      });
      expect(layout.viewport).toBe(width);
      expect(layout.scrollWidth).toBeLessThanOrEqual(width);
      expect(layout.supportsDvh).toBe(true);
      expect(layout.shellHeight).toBeGreaterThanOrEqual(height);
      expect(layout.fontsReady).toBe(true);

      await capture(page, info, "zero-projects");
      expect(errors, "browser console errors and uncaught exceptions").toEqual(
        [],
      );
    });

    test("lists the demo projects with name, path and state", async ({
      page,
    }, info) => {
      const errors = collectErrors(page);
      await openReady(page, "/");

      await expect(projectList(page).getByRole("listitem")).toHaveCount(4);
      const lotos = projectLink(page, "Лотос");
      await expect(lotos).toHaveAttribute(
        "href",
        /[?&]project=demo-lotos(&|$)/,
      );
      // ADE-73 (d): the branch and the agent on the card, the path in its
      // tooltip.
      await expect(lotos).toHaveAttribute(
        "title",
        /\/home\/user\/project\/lotos$/,
      );
      await expect(lotos).toContainText("main · Claude Code работает");
      await expect(lotos).toContainText("3 worktree · 3 терминала работают");
      await expect(projectLink(page, "Гранит")).toContainText(
        "1 worktree · 1 терминал работает",
      );
      await expect(projectLink(page, "Синица")).toContainText("нет worktree");
      await expect(projectLink(page, "Бриз")).toContainText("Папка не найдена");
      // ADE-73: the demo data switch left the top bar for Настройки.
      await expect(
        page.getByRole("group", { name: "Демо-данные" }),
      ).toHaveCount(0);
      expect(await horizontalOverflow(page)).toEqual([]);

      await capture(page, info, "list");
      await page.goto("/?section=settings&settings=developer");
      await expect(
        page
          .getByRole("group", { name: "Демо-данные" })
          .getByRole("button", { name: "Демо", exact: true }),
      ).toHaveAttribute("aria-pressed", "true");
      expect(errors, "browser console errors and uncaught exceptions").toEqual(
        [],
      );
    });

    test("selecting a project opens its page", async ({ page }) => {
      const errors = collectErrors(page);
      await openReady(page, "/");

      await projectLink(page, "Лотос").click();
      await expect(page).toHaveURL(/[?&]project=demo-lotos(&|$)/);
      await expect(projectTitle(page, "Лотос")).toBeVisible();
      await expect(page).toHaveTitle("Лотос | adehq");
      const main = projectPage(page);
      await expect(main).toContainText("/home/user/project/lotos");
      // The overview's blocks (ADE-10e): the team's size moved into the PM
      // block's «Команда N» link, its work into «Ждёт вас» and «Задачи».
      for (const name of [
        "ПМ (агент)",
        "Ждёт вас",
        "CI",
        "Лимиты проекта",
        "Worktree",
        "Нагрузка (ПК)",
        "Деплой (сервер)",
        "Модели",
        "Расход",
      ]) {
        await expect(
          main.getByRole("heading", { level: 3, name, exact: true }),
        ).toBeVisible();
      }
      if (phone) {
        await expect(
          page.getByRole("navigation", { name: "Проекты" }),
        ).toBeHidden();
      } else {
        await expect(projectLink(page, "Лотос")).toHaveAttribute(
          "aria-current",
          "page",
        );
      }
      expect(errors, "browser console errors and uncaught exceptions").toEqual(
        [],
      );
    });

    // ADE-10e: the overview's Worktree block shows three rows and opens the
    // «Worktree» tab with the whole list, instead of expanding in place.
    // What no width changes runs at one width.
    if (width === 390)
      test("the worktree list opens from the keyboard", async ({
        page,
      }, info) => {
        await openReady(page, "/?project=demo-lotos");

        const all = page.getByRole("link", {
          name: "Все 4 Worktree",
          exact: true,
        });
        await all.focus();
        await page.keyboard.press("Enter");
        const tab = page.getByRole("tab", { name: "Worktree", exact: true });
        await expect(tab).toHaveAttribute("aria-selected", "true");
        await expect(tab).toBeFocused();
        const panel = page.getByRole("tabpanel", {
          name: "Worktree",
          exact: true,
        });
        const items = panel.getByRole("listitem");
        await expect(items).toHaveCount(4);
        await expect(items.nth(1)).toContainText("f-412-payment-screen");
        await expect(items.nth(1)).toContainText("lotos/f-412-payment-screen");
        await items.last().scrollIntoViewIfNeeded();
        await capture(page, info, "project-worktrees");
      });

    // ADE-10e: «Деплой» shows only for a project with a deploy
    // set up (worst-case payments-gateway and the long-named project), and
    // «Скрыть блок» removes it; the switch in «Настройки» brings it back.
    if (width === 390)
      test("a hidden deploy block stays hidden after a reload", async ({
        page,
      }, info) => {
        const payments = "/?data=worst&project=worst-payments-gateway";
        const longName =
          "/?data=worst&project=worst-integratsiya-platezhnogo-shlyuza-fermerskikh-khozyaystv";
        await page.goto(payments);
        await expect(page.locator("[data-ui-ready]")).toBeVisible();
        await expect(projectTitle(page, "payments-gateway")).toBeVisible();
        const main = projectPage(page);
        const deploy = main.getByRole("heading", {
          level: 3,
          name: "Деплой (сервер)",
          exact: true,
        });
        const show = main.getByRole("switch", {
          name: "Показывать деплой на обзоре",
        });
        await expect(deploy).toBeVisible();

        await main.getByRole("button", { name: "Деплой (сервер)" }).click();
        await main
          .getByRole("button", { name: "Скрыть блок «Деплой»" })
          .click();
        await expect(deploy).toHaveCount(0);

        await page.reload();
        await expect(projectTitle(page, "payments-gateway")).toBeVisible();
        await expect(deploy).toHaveCount(0);
        await capture(page, info, "deploy-hidden");

        // The choice is per project.
        await page.goto(longName);
        await expect(
          main.getByRole("heading", { level: 3, name: "Ждёт вас" }),
        ).toBeVisible();
        await expect(deploy).toBeVisible();

        await page.goto(`${payments}&tab=settings`);
        await expect(show).not.toBeChecked();
        await show.check();
        await page.goto(payments);
        await expect(deploy).toBeVisible();
        await page.reload();
        await expect(projectTitle(page, "payments-gateway")).toBeVisible();
        await expect(deploy).toBeVisible();
      });

    test("worst-case data stays readable without overflow", async ({
      page,
    }, info) => {
      const errors = collectErrors(page);
      await openReady(page, "/");

      // ADE-73: the switch is in Настройки, «Для разработчика».
      await page.goto("/?section=settings&settings=developer");
      await page
        .getByRole("group", { name: "Демо-данные" })
        .getByRole("button", { name: "Худший случай" })
        .click();
      await expect(page).toHaveURL(/[?&]data=worst(&|$)/);
      await expect(projectList(page).getByRole("listitem")).toHaveCount(40);
      await expect(projectList(page)).toContainText("数据同步服务");
      await expect(projectLink(page, "Я")).toContainText(
        "1 worktree · 1 терминал работает",
      );
      expect(await horizontalOverflow(page)).toEqual([]);
      await capture(page, info, "worst-list");
      // A row's link keeps the dataset, so a copied link opens the same view.
      const ya = projectLink(page, "Я");
      await expect(ya).toHaveAttribute("href", /[?&]data=worst(&|$)/);
      await expect(ya).toHaveAttribute("href", /[?&]project=worst-ya(&|$)/);

      await projectLink(page, "payments-gateway").click();
      // ADE-10e: the whole list is on the «Worktree» tab, main included.
      const worktreeTab = page.getByRole("tab", {
        name: "Worktree",
        exact: true,
      });
      await worktreeTab.click();
      const panel = page.getByRole("tabpanel", {
        name: "Worktree",
        exact: true,
      });
      await expect(panel.getByRole("listitem")).toHaveCount(31);
      expect(await horizontalOverflow(page)).toEqual([]);
      await worktreeTab.scrollIntoViewIfNeeded();
      await capture(page, info, "worst-project");

      await page.goto(
        "/?data=worst&project=worst-integratsiya-platezhnogo-shlyuza-fermerskikh-khozyaystv",
      );
      await expect(
        projectPage(page).getByRole("heading", { level: 2 }),
      ).toContainText("Ленинградской области");
      await page.getByRole("tab", { name: "Worktree", exact: true }).click();
      await expect(
        page
          .getByRole("tabpanel", { name: "Worktree", exact: true })
          .getByRole("listitem"),
      ).toHaveCount(3);
      await expect(projectPage(page)).toContainText("21 терминал работает");
      expect(await horizontalOverflow(page)).toEqual([]);
      await projectPage(page)
        .getByRole("heading", { level: 2 })
        .scrollIntoViewIfNeeded();
      await capture(page, info, "worst-long-name");
      expect(errors, "browser console errors and uncaught exceptions").toEqual(
        [],
      );
    });

    test("every control is reachable by Tab and shows a focus ring", async ({
      page,
    }) => {
      for (const url of ["/", "/?project=demo-lotos"]) {
        await openReady(page, url);
        const expected = await page.evaluate(() => {
          // Tabs other than the selected one leave the Tab order (arrow keys
          // reach them).
          const controls = [
            // The top bar's search field takes focus too (ADE-10e).
            ...document.querySelectorAll<HTMLElement>(
              'a[href], button:not(:disabled):not([tabindex="-1"]), input:not(:disabled), select:not(:disabled)',
            ),
          ].filter((element) => element.getClientRects().length > 0);
          controls.forEach((element, index) =>
            element.setAttribute("data-tab-probe", String(index)),
          );
          return controls.map((_, index) => String(index));
        });
        expect(expected.length).toBeGreaterThan(4);

        const reached: string[] = [];
        const withoutRing: string[] = [];
        for (let step = 0; step < expected.length; step++) {
          await page.keyboard.press("Tab");
          const focused = await page.evaluate(() => {
            const element = document.activeElement;
            if (!(element instanceof HTMLElement)) return null;
            const style = getComputedStyle(element);
            return {
              probe: element.getAttribute("data-tab-probe") ?? element.tagName,
              label: (element.textContent ?? "").trim().slice(0, 40),
              ring:
                element.matches(":focus-visible") &&
                style.outlineStyle !== "none" &&
                Number.parseFloat(style.outlineWidth) >= 2,
            };
          });
          reached.push(focused?.probe ?? "nothing");
          if (focused && !focused.ring) withoutRing.push(focused.label);
        }
        expect(reached, `Tab order on ${url}`).toEqual(expected);
        expect(withoutRing, `controls without a focus ring on ${url}`).toEqual(
          [],
        );
      }
    });

    test("every control is at least 44 CSS pixels each way", async ({
      page,
    }) => {
      for (const url of ["/", "/?project=demo-lotos"]) {
        await openReady(page, url);
        const small = await page.evaluate(() =>
          [...document.querySelectorAll<HTMLElement>("a[href], button")]
            .filter((element) => element.getClientRects().length > 0)
            .map((element) => {
              const box = element.getBoundingClientRect();
              return {
                name: (
                  element.getAttribute("aria-label") ??
                  element.textContent ??
                  ""
                )
                  .trim()
                  .slice(0, 40),
                width: box.width,
                height: box.height,
              };
            })
            .filter((control) => control.width < 44 || control.height < 44),
        );
        expect(small, `controls under 44 px on ${url}`).toEqual([]);
      }
    });

    test("landmarks and headings are in order", async ({ page }) => {
      for (const url of ["/", "/?project=demo-lotos"]) {
        await openReady(page, url);
        const levels = await page.evaluate(() =>
          [...document.querySelectorAll("h1, h2, h3, h4, h5, h6")]
            .filter((heading) => heading.getClientRects().length > 0)
            .map((heading) => Number(heading.tagName.slice(1))),
        );
        expect(levels[0], `first heading on ${url}`).toBe(1);
        expect(levels.filter((level) => level === 1)).toHaveLength(1);
        const skipped = levels
          .slice(1)
          .filter((level, index) => level > (levels[index] ?? 0) + 1);
        expect(skipped, `heading levels skipped on ${url}`).toEqual([]);

        const listShown = !phone || url === "/";
        await expect(page.getByRole("banner")).toHaveCount(1);
        await expect(
          page.getByRole("navigation", { name: "Проекты" }),
        ).toHaveCount(listShown ? 1 : 0);
        // One main landmark in every view, the phone's list view included.
        await expect(page.getByRole("main")).toHaveCount(1);
      }
    });

    test("the skip link takes focus past the header to the open view", async ({
      page,
    }) => {
      for (const { url, name, target } of [
        {
          url: "/",
          name: "К списку проектов",
          target: page.getByRole("heading", {
            level: 2,
            name: "Проекты",
            exact: true,
          }),
        },
        {
          url: "/?project=demo-lotos",
          name: "К странице проекта",
          target: projectTitle(page, "Лотос"),
        },
      ]) {
        await openReady(page, url);
        await page.keyboard.press("Tab");
        const skip = page.getByRole("link", { name, exact: true });
        await expect(skip, `skip link on ${url}`).toBeFocused();
        await expect(skip).toBeInViewport();
        await page.keyboard.press("Enter");
        await expect(target, `skip target on ${url}`).toBeFocused();
        // Focus moved without a `#fragment` history entry.
        expect(new URL(page.url()).hash).toBe("");
      }
    });

    if (width === 1440) {
      test("a project opens in a new tab on Ctrl+click", async ({
        page,
        context,
        browserName,
      }) => {
        test.skip(browserName !== "chromium", "new tabs checked in Chromium");
        await openReady(page, "/");
        const [tab] = await Promise.all([
          context.waitForEvent("page"),
          projectLink(page, "Гранит").click({ modifiers: ["ControlOrMeta"] }),
        ]);
        await expect(projectTitle(tab, "Гранит")).toBeVisible();
        await expect(tab).toHaveURL(/[?&]project=demo-granit(&|$)/);
        // The list it was opened from stays as it was.
        await expect(page).not.toHaveURL(/[?&]project=/);
        await expect(projectTitle(page, "Гранит")).toHaveCount(0);
      });
    }

    if (width === 390) {
      test("the phone shows the list and the page as separate views with a way back", async ({
        page,
      }) => {
        await openReady(page, "/");
        const rail = page.getByRole("navigation", { name: "Проекты" });
        await expect(rail).toBeVisible();
        await expect(page.getByRole("main")).toBeVisible();

        await projectLink(page, "Лотос").click();
        const title = projectTitle(page, "Лотос");
        await expect(title).toBeVisible();
        await expect(title).toBeFocused();
        await expect(rail).toBeHidden();

        await page.getByRole("button", { name: "Все проекты" }).click();
        await expect(rail).toBeVisible();
        await expect(page.getByRole("main")).toBeVisible();
        await expect(page).not.toHaveURL(/[?&]project=/);
        await expect(projectLink(page, "Лотос")).toBeFocused();

        // The system back gesture returns to the list as well.
        await projectLink(page, "Гранит").click();
        await expect(projectTitle(page, "Гранит")).toBeVisible();
        await page.goBack();
        await expect(rail).toBeVisible();
        await expect(page).not.toHaveURL(/[?&]project=/);
      });
    }
  });
}
