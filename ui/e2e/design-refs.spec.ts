import { expect, test, type Locator, type Page } from "@playwright/test";
import { shot } from "./support/core-build";

// ADE-73: the screens of the chosen layout's references (Проекты, a team
// project's Обзор and Агенты, «Новый проект», Настройки), captured for the
// side-by-side set, and the frame checked at the widths the owner uses:
// nothing wider than the window and no text cut off without an ellipsis.
// ADE-206 adds «Лимиты» and an agent's terminal, and captures every screen
// at 1024 and 1200 too, the owner's window beside the rail and the projects
// list.

type Screen = {
  name: string;
  open: (page: Page) => Promise<void>;
};

async function ready(page: Page, url: string, target: (page: Page) => Locator) {
  await page.goto(url);
  await expect(page.locator("[data-ui-ready]")).toBeVisible();
  await expect(target(page).first()).toBeVisible();
}

const screens: readonly Screen[] = [
  {
    name: "projects",
    open: (page) =>
      ready(page, "/", (current) =>
        current.getByRole("heading", {
          level: 2,
          name: "Проекты",
          exact: true,
        }),
      ),
  },
  {
    name: "overview",
    open: (page) =>
      ready(page, "/?project=demo-lotos", (current) =>
        current.getByRole("heading", { level: 3, name: "Ждёт вас" }),
      ),
  },
  {
    name: "single",
    open: (page) =>
      ready(page, "/?project=demo-sinitsa", (current) =>
        current.getByRole("heading", { level: 2, name: "Синица" }),
      ),
  },
  {
    name: "agents",
    open: (page) =>
      ready(page, "/?project=demo-lotos&tab=agents", (current) =>
        current.getByRole("tab", { name: "Агенты", selected: true }),
      ),
  },
  {
    name: "new",
    open: async (page) => {
      await ready(page, "/", (current) =>
        current.getByRole("button", { name: "Новый проект" }),
      );
      await page.getByRole("button", { name: "Новый проект" }).click();
      await page.getByRole("textbox", { name: "Название" }).fill("Сокол");
      await page.getByRole("button", { name: "Далее", exact: true }).click();
      await expect(page).toHaveURL(/[?&]new=code(&|$)/);
    },
  },
  {
    name: "settings",
    open: (page) =>
      ready(page, "/?section=settings", (current) =>
        current.getByRole("navigation", { name: "Разделы настроек" }),
      ),
  },
  {
    name: "settings-general",
    open: (page) =>
      ready(page, "/?section=settings&settings=general", (current) =>
        current.getByRole("combobox", { name: "Язык" }),
      ),
  },
  {
    name: "limits",
    open: (page) =>
      ready(page, "/?section=limits", (current) =>
        current.locator("[data-account]"),
      ),
  },
  {
    name: "terminal",
    open: async (page) => {
      await ready(page, "/?project=demo-lotos&tab=agents", (current) =>
        current.getByRole("tab", { name: "Агенты", selected: true }),
      );
      await page
        .getByRole("list", { name: "Агенты", exact: true })
        .getByRole("button", { name: "Воркер 1", exact: true })
        .click();
      // The replay has played its script and holds still.
      await expect(
        page.getByRole("region", { name: "Экран терминала" }),
      ).toHaveAttribute("data-replay", "done", { timeout: 30_000 });
    },
  },
];

/** The document, scroll containers and text boxes that do not fit. */
function problems(page: Page): Promise<string[]> {
  return page.evaluate(() => {
    const found: string[] = [];
    const describe = (element: Element) =>
      `${element.tagName.toLowerCase()}.${String(element.className).trim().replace(/\s+/g, ".")} «${(element.textContent ?? "").trim().slice(0, 40)}»`;
    const widest = document.documentElement.scrollWidth;
    if (widest > window.innerWidth)
      found.push(`document ${widest} > ${window.innerWidth}`);
    for (const element of document.querySelectorAll<HTMLElement>("body *")) {
      if (element.closest("[hidden], dialog:not([open]), .xterm")) continue;
      const style = getComputedStyle(element);
      if (style.display === "none" || style.visibility === "hidden") continue;
      const box = element.getBoundingClientRect();
      if (box.width === 0 || box.height === 0) continue;
      if (
        (style.overflowX === "auto" || style.overflowX === "scroll") &&
        !element.matches('[role="tablist"]') &&
        element.scrollWidth > element.clientWidth + 1
      )
        found.push(`scrolls sideways: ${describe(element)}`);
      const ownText = [...element.childNodes].some(
        (node) =>
          node.nodeType === Node.TEXT_NODE && (node.textContent ?? "").trim(),
      );
      if (!ownText || element.classList.contains("visually-hidden")) continue;
      if (
        (style.overflowX === "hidden" || style.overflowX === "clip") &&
        style.textOverflow !== "ellipsis" &&
        element.scrollWidth > element.clientWidth + 1
      )
        found.push(`text cut: ${describe(element)}`);
    }
    return found;
  });
}

const sizes = [
  { width: 390, height: 844, shot: true },
  { width: 1024, height: 768, shot: true },
  { width: 1200, height: 800, shot: true },
  { width: 1440, height: 960, shot: true },
  { width: 2400, height: 1350, shot: false },
] as const;

for (const size of sizes) {
  const phone = size.width < 704;
  test.describe(`Reference screens at ${size.width}px`, () => {
    test.use({
      viewport: { width: size.width, height: size.height },
      isMobile: phone,
      hasTouch: phone,
    });

    for (const screen of screens) {
      test(`${screen.name} fits the window`, async ({
        page,
        browserName,
      }, info) => {
        test.skip(browserName !== "chromium", "one browser draws the set");
        // The terminal's replay plays about 20 s before it holds still.
        test.setTimeout(60_000);
        await screen.open(page);
        await page.evaluate(async () => {
          await document.fonts.ready;
        });
        if (size.shot || screen.name === "overview")
          await shot(page, {
            path: info.outputPath(`refs-${screen.name}-${size.width}.png`),
            animations: "disabled",
          });
        expect.soft(await problems(page)).toEqual([]);
      });
    }
  });
}

for (const width of [390, 1024, 1200, 1440]) {
  test(`ADE-208 demo catalogue and settings index at ${width}px`, async ({
    page,
    browserName,
  }, info) => {
    test.skip(browserName !== "chromium", "one browser draws the comparison");
    await page.setViewportSize({ width, height: width === 390 ? 844 : 900 });
    for (const [name, query, target] of [
      ["index", "", ".settings-nav"],
      ["catalogue", "&settings=catalogue", '[data-settings="catalogue"]'],
    ] as const) {
      await ready(page, `/?section=settings${query}`, (current) =>
        current.locator(target),
      );
      if (width >= 1200)
        await expect(page.locator(".workspace > .sections")).toBeVisible();
      if (width === 1024)
        await expect(page.locator(".workspace > .sections")).toBeHidden();
      await page.evaluate(async () => {
        await document.fonts.ready;
      });
      expect(await problems(page)).toEqual([]);
      await shot(page, {
        path: info.outputPath(`ade-208-settings-${name}-${width}.png`),
        animations: "disabled",
      });
      if (width === 1024) {
        await page.locator(".topbar-menu").click();
        await expect(page.locator("dialog.drawer[open]")).toBeVisible();
        await shot(page, {
          path: info.outputPath(`ade-208-settings-${name}-1024-drawer.png`),
          animations: "disabled",
        });
      }
    }
  });
}

for (const width of [390, 1440]) {
  test(`probe frame of the first run of the catalogue at ${width}px`, async ({
    page,
  }, info) => {
    await page.setViewportSize({ width, height: width === 390 ? 844 : 900 });
    const take = (name: string) =>
      shot(page, {
        path: info.outputPath(`ade-583-catalogue-${name}-ru-${width}.png`),
        animations: "disabled",
      });
    await ready(
      page,
      "/?data=empty&section=settings&settings=catalogue",
      (at) => at.locator("[data-first-run]"),
    );
    const bundled = page.locator(
      '[data-setup="memory"] input[value="bundled"]',
    );
    await bundled.check();
    await bundled.scrollIntoViewIfNeeded();
    await take("memory");
    await page.locator("[data-first-run] [data-next]").click();
    const boxes = page.locator("[data-question] input[type=checkbox]");
    await boxes.first().check();
    await boxes.first().scrollIntoViewIfNeeded();
    await take("question");
  });
}
