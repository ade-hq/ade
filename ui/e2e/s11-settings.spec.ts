// S11-f (ADE-118): «Настройки → Навыки и MCP», the first-run choice with the
// onboarding questions, the layer dialog and the project's «Настройки» tab on
// demo data, captured at 320, 390 and 1440. Checks the row's acceptance: a
// skipped question installs nothing, a project switch on «Как в каталоге»
// follows a later catalogue change, and each account folder shows its
// revision, its layer status and its waiting or paused state.
import {
  expect,
  test,
  type Locator,
  type Page,
  type TestInfo,
} from "@playwright/test";
import { shot } from "./support/core-build";

const widths = [
  { width: 320, height: 720 },
  { width: 390, height: 844 },
  { width: 1440, height: 900 },
] as const;

async function open(page: Page, url: string) {
  await page.goto(url);
  await expect(page.locator("[data-ui-ready]")).toBeVisible();
}

function catalogue(page: Page): Locator {
  return page.locator('[data-settings="catalogue"]');
}

/** Elements wider than the window: nothing may scroll sideways. */
function sideways(page: Page): Promise<number> {
  return page.evaluate(
    () => document.documentElement.scrollWidth - window.innerWidth,
  );
}

/**
 * A phone scrolls the document under the sticky header, so a phone view is a
 * full-page capture from the top, and a view lower down or an open dialog is
 * a viewport capture after `scrollIntoView`. The desktop scrolls inside the
 * content pane, so every desktop capture is the viewport.
 */
async function capture(
  page: Page,
  info: TestInfo,
  name: string,
  target?: Locator,
) {
  await page.evaluate(async () => {
    await document.fonts.ready;
  });
  const width = page.viewportSize()?.width ?? 0;
  const phone = width < 600;
  if (target) await target.evaluate((element) => element.scrollIntoView());
  else
    await page.evaluate(() => {
      // The desktop's content pane keeps its own scroll after a click lower down.
      for (const element of document.querySelectorAll("*"))
        if (element.scrollTop > 0) element.scrollTop = 0;
      window.scrollTo(0, 0);
    });
  await shot(page, {
    path: info.outputPath(`${info.project.name}-${width}-s11f-${name}.png`),
    fullPage: phone && !target,
    animations: "disabled",
  });
}

for (const size of widths) {
  test.describe(`S11-f at ${size.width}`, () => {
    test.use({ viewport: size });

    test("catalogue, per-home status and the layer dialog", async ({
      page,
    }, info) => {
      await open(page, "/?section=settings&settings=catalogue");
      const section = catalogue(page);
      await expect(
        section.getByRole("heading", { level: 3, name: "Навыки и MCP" }),
      ).toBeVisible();
      await expect(section.locator("[data-first-run]")).toHaveCount(0);

      const home = (id: string) => section.locator(`[data-home="${id}"]`);
      /** A folder's revision, layer status and state, in that order. */
      const fact = (id: string, index: number) =>
        home(id).locator(".catalogue-home-facts dd").nth(index);
      await expect(fact("claude-1", 0)).toHaveText("4c1e9a0, текущая");
      await expect(fact("claude-1", 1)).toHaveText(
        "не нужен, папку пишет adehq",
      );
      await expect(fact("claude-1", 2)).toHaveText("записана");
      await expect(fact("codex-1", 0)).toHaveText(
        "9b07d3e, есть новее 4c1e9a0",
      );
      await expect(fact("codex-1", 2)).toHaveText(
        "ждёт, пока закроется клиент (агентов: 3)",
      );
      await expect(home("qwen-1")).toHaveAttribute("data-state", "paused");
      await expect(fact("qwen-1", 2)).toContainText("пауза:");
      await expect(fact("own-claude", 0)).toHaveText("4c1e9a0, текущая");
      await expect(fact("own-claude", 1)).toHaveText(
        "на месте 9 из 10, изменены: 1",
      );
      await expect(fact("own-claude", 2)).toHaveText("ведёт ваш Rulesync");
      await expect(fact("own-codex", 1)).toHaveText(
        "на месте 0 из 3, изменены: 3",
      );

      await expect(section.locator('[data-server="figma"]')).toContainText(
        "В Codex только «Везде»",
      );
      await expect(
        section.locator('[data-server="chrome-devtools"]'),
      ).toContainText("есть ваш с таким именем");
      expect(await sideways(page)).toBe(0);
      await capture(page, info, "catalogue");
      await capture(
        page,
        info,
        "catalogue-homes",
        section.getByRole("heading", { level: 4, name: "Папки аккаунтов" }),
      );

      const dialog = page.locator("[data-layer-dialog]");
      await section.locator("[data-open-layer]").click();
      await expect(dialog).toBeVisible();
      await expect(dialog.locator("[data-layer-state]")).toHaveText(
        "Слой подключён, файл создан",
      );
      await dialog.getByRole("button", { name: "Отключить слой" }).click();
      await expect(dialog).toBeHidden();
      await expect(
        section.locator('.catalogue-layer [data-layer-state="off"]'),
      ).toBeVisible();
      await expect(fact("own-claude", 0)).toHaveText("нет, слоя здесь нет");
      await expect(fact("own-claude", 1)).toHaveText("выключен");

      await section.locator("[data-open-layer]").click();
      await expect(dialog.locator("[data-condition][data-ok]")).toHaveCount(4);
      await expect(dialog.locator("pre")).toContainText(
        "/home/user/.local/share/ade/rulesync-layer",
      );
      await capture(page, info, "layer", dialog);
      await dialog.getByRole("button", { name: "Создать файл" }).click();
      await expect(dialog).toBeHidden();
      await expect(
        section.locator('.catalogue-layer [data-layer-state="written"]'),
      ).toBeVisible();
    });

    test("the layer line he adds himself names its blockers", async ({
      page,
    }, info) => {
      await open(page, "/?section=settings&settings=catalogue&data=worst");
      const section = catalogue(page);
      await section.locator("[data-open-layer]").click();
      const dialog = page.locator("[data-layer-dialog]");
      await expect(dialog).toBeVisible();
      await expect(dialog.locator("[data-layer-manual]")).toBeVisible();
      for (const blocker of [
        "relative_entry",
        "second_base_file",
        "global_key",
        "version_unknown",
      ])
        await expect(
          dialog.locator(`[data-blocker="${blocker}"]`),
        ).toBeVisible();
      await expect(
        dialog.getByRole("button", { name: "Создать файл" }),
      ).toHaveCount(0);
      await capture(page, info, "layer-blocked", dialog);
      await dialog.getByRole("button", { name: "Закрыть" }).click();
      expect(await sideways(page)).toBe(0);
      await capture(page, info, "catalogue-worst");
    });

    test("first-run choice and onboarding: a skipped question installs nothing", async ({
      page,
    }, info) => {
      await open(page, "/?section=settings&settings=catalogue");
      const section = catalogue(page);
      await section.locator("[data-reopen-setup]").click();
      const firstRun = section.locator("[data-first-run]");
      await expect(firstRun).toBeVisible();
      await expect(firstRun.locator('[data-found="rulesync"]')).toContainText(
        "Rulesync 43.20.0",
      );
      await expect(
        firstRun.locator('[data-own-server="basic-memory"]'),
      ).toContainText("Остаётся как есть");
      await expect(
        firstRun.locator('input[name="layer"][value="layer"]'),
      ).toBeChecked();
      await expect(
        firstRun.locator('input[name="memory"][value="owner"]'),
      ).toBeChecked();
      expect(await sideways(page)).toBe(0);
      await capture(page, info, "first-run");

      // A machine with nothing found: no layer to choose, his memory closed.
      await open(page, "/?section=settings&settings=catalogue&data=empty");
      const fresh = catalogue(page).locator("[data-first-run]");
      await expect(fresh).toBeVisible();
      await expect(fresh.locator('input[name="layer"]')).toHaveCount(0);
      await expect(
        fresh.locator('input[name="memory"][value="owner"]'),
      ).toBeDisabled();
      await expect(fresh.locator("[data-next]")).toBeDisabled();
      await capture(page, info, "first-run-empty");
      await fresh.locator('input[name="memory"][value="bundled"]').check();
      await fresh.locator("[data-next]").click();

      await expect(fresh.locator('[data-question="work"]')).toBeVisible();
      await expect(fresh.locator("[data-add]")).toBeDisabled();
      await capture(page, info, "question");
      await fresh.locator("[data-skip]").click();
      await expect(fresh.locator('[data-question="memory"]')).toBeVisible();
      await fresh.locator("[data-skip]").click();

      const done = catalogue(page);
      await expect(done.locator("[data-first-run]")).toHaveCount(0);
      const sets = done.locator("[data-set] input");
      await expect(sets).toHaveCount(5);
      for (const set of await sets.all()) await expect(set).not.toBeChecked();
      await expect(
        done.locator("[data-memory-default] input"),
      ).not.toBeChecked();
      await expect(
        done.getByRole("switch", { name: "figma", exact: true }),
      ).not.toBeChecked();
    });

    test("a project switch on «Как в каталоге» follows a later catalogue change", async ({
      page,
    }, info) => {
      await open(page, "/?project=demo-lotos&tab=settings");
      const block = page.locator('[data-project-catalogue="lotos"]');
      await expect(block).toBeVisible();
      const context7 = block.locator('[data-project-server="context7"]');
      await expect(context7.locator('[data-choice="inherit"]')).toHaveAttribute(
        "aria-pressed",
        "true",
      );
      await expect(context7.locator("[data-effective]")).toHaveAttribute(
        "data-effective",
        "on",
      );
      await expect(
        block.locator('[data-project-server="chrome-devtools"]'),
      ).toContainText("из вашей папки");
      await expect(block.locator("[data-everywhere]")).toContainText("github");
      expect(await sideways(page)).toBe(0);
      await capture(page, info, "project", block);

      await block.getByRole("link", { name: "Открыть каталог" }).click();
      const section = catalogue(page);
      await expect(section).toBeVisible();
      await section
        .getByRole("switch", { name: "context7", exact: true })
        .uncheck();
      await page.goBack();

      await expect(block).toBeVisible();
      await expect(context7.locator("[data-effective]")).toHaveAttribute(
        "data-effective",
        "off",
      );
      await expect(context7).toContainText("Сейчас выключен, как в каталоге");
      // figma keeps the project's own «Вкл».
      await expect(
        block.locator('[data-project-server="figma"] [data-effective]'),
      ).toHaveAttribute("data-effective", "on");
    });
  });
}
