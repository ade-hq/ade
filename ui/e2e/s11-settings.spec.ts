// S11-f (ADE-118): «Настройки → Навыки и MCP», the first-run choice with the
// onboarding questions, the layer dialog, the project's «Настройки» tab and
// the memory consent on demo data, captured at 320, 390 and 1440. Checks the
// row's acceptance: a skipped question installs nothing and leaves every MCP
// server off, a project switch on «Как в каталоге» follows a later catalogue
// change, each account folder shows its revision, its layer status and its
// waiting or paused state, each skill and rule switches on its own, and
// memory in his Basic Memory waits for consent.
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

/** Moves inside the app, as its own links do, so the demo state stays. */
async function go(page: Page, url: string) {
  await page.evaluate((href) => {
    history.pushState(null, "", href);
    window.dispatchEvent(new PopStateEvent("popstate"));
  }, url);
}

function catalogue(page: Page): Locator {
  return page.locator('[data-settings="catalogue"]');
}

/** Opens a collapsed group of the catalogue by its title. */
async function openSection(section: Locator, id: string): Promise<Locator> {
  const group = section.locator(`[data-section="${id}"]`);
  await group.locator(":scope > h4 > button").click();
  await expect(group.locator(".catalogue-section-body")).toBeVisible();
  return group;
}

/** Opens a row's details by its name. */
async function openEntry(row: Locator) {
  await row.locator(".catalogue-toggle").first().click();
  await expect(row.locator(".catalogue-entry-details").first()).toBeVisible();
}

/** Elements wider than the window: nothing may scroll sideways. */
function sideways(page: Page): Promise<number> {
  return page.evaluate(
    () => document.documentElement.scrollWidth - window.innerWidth,
  );
}

/** A dialog opens at its top with focus on its title, not scrolled to its actions. */
async function expectOpenedAtTop(dialog: Locator) {
  const title = dialog.locator("[data-dialog-title]");
  await expect(title).toBeFocused();
  await expect
    .poll(() => dialog.evaluate((element) => element.scrollTop))
    .toBe(0);
  await expect(title).toBeInViewport();
}

/**
 * A phone scrolls the document under the sticky header, so a phone view is a
 * full-page capture from the top, and a view lower down is a viewport capture
 * after `scrollIntoView`. An open dialog is captured as it opened, with no
 * scrolling. The desktop scrolls inside the content pane, so every desktop
 * capture is the viewport.
 */
async function capture(
  page: Page,
  info: TestInfo,
  name: string,
  target?: Locator | "as-opened",
) {
  await page.evaluate(async () => {
    await document.fonts.ready;
  });
  const width = page.viewportSize()?.width ?? 0;
  const phone = width < 600;
  if (target === "as-opened") {
    // Captured exactly as it is on screen.
  } else if (target)
    await target.evaluate((element) => element.scrollIntoView());
  else
    await page.evaluate(() => {
      // The desktop's content pane keeps its own scroll after a click lower down.
      for (const element of document.querySelectorAll("*"))
        if (element.scrollTop > 0) element.scrollTop = 0;
      window.scrollTo(0, 0);
    });
  await shot(page, {
    path: info.outputPath(`${info.project.name}-${width}-s11f-${name}.png`),
    fullPage: phone && target === undefined,
    animations: "disabled",
  });
}

for (const size of widths) {
  test.describe(`S11-f at ${size.width}`, () => {
    test.use({ viewport: size });

    test("catalogue, per-home status, items and the layer dialog", async ({
      page,
    }, info) => {
      await open(page, "/?section=settings&settings=catalogue");
      const section = catalogue(page);
      await expect(
        section.getByRole("heading", { level: 3, name: "Навыки и MCP" }),
      ).toBeVisible();
      await expect(section.locator("[data-first-run]")).toHaveCount(0);
      // Every group starts collapsed with its summary.
      await expect(section.locator("[data-section]")).toHaveCount(5);
      await expect(section.locator(".catalogue-section-body")).toHaveCount(5);
      for (const body of await section.locator(".catalogue-section-body").all())
        await expect(body).toBeHidden();
      await expect(section.locator('[data-section="homes"] h4')).toContainText(
        "на паузе: 1 · ждут: 1 · записаны: 1 · ваших: 2",
      );
      await expect(section.locator('[data-section="found"] h4')).toContainText(
        "Rulesync 43.20.0, слой подключён",
      );
      expect(await sideways(page)).toBe(0);
      await capture(page, info, "catalogue");

      const homes = await openSection(section, "homes");
      const home = (id: string) => homes.locator(`[data-home="${id}"]`);
      await expect(home("qwen-1")).toHaveAttribute("data-state", "paused");
      await expect(home("qwen-1").locator(".catalogue-chip")).toHaveText(
        "пауза",
      );
      await expect(home("codex-1").locator(".catalogue-chip")).toHaveText(
        "ждёт",
      );
      for (const id of [
        "claude-1",
        "codex-1",
        "qwen-1",
        "own-claude",
        "own-codex",
      ])
        await openEntry(home(id));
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
      await expect(fact("qwen-1", 2)).toContainText("пауза:");
      await expect(fact("own-claude", 0)).toHaveText("4c1e9a0, текущая");
      await expect(fact("own-claude", 1)).toHaveText(
        "на месте 9 из 10, изменены: 1",
      );
      await expect(fact("own-claude", 2)).toHaveText("ведёт ваш Rulesync");
      await expect(fact("own-codex", 1)).toHaveText(
        "на месте 0 из 3, изменены: 3",
      );
      expect(await sideways(page)).toBe(0);
      await capture(page, info, "catalogue-homes", homes);

      // Each skill and rule on its own, his own items marked as his.
      const skills = await openSection(section, "skills");
      await expect(skills.locator("[data-item]")).toHaveCount(9);
      const review = skills.locator('[data-item="code-review"]');
      await openEntry(review);
      await expect(review).toContainText(
        "/.local/share/ade/source/.rulesync/skills/code-review/SKILL.md",
      );
      await expect(review.locator("[data-shadowed]")).toBeVisible();
      const debugging = skills.getByRole("switch", {
        name: "debugging",
        exact: true,
      });
      await expect(debugging).toBeChecked();
      await debugging.uncheck();
      await expect(
        skills.getByRole("switch", { name: "code-review", exact: true }),
      ).toBeChecked();
      await expect(skills.locator("h4")).toContainText("Включено 4 из 9");
      const mine = skills.locator('[data-own-items="skill"]');
      await openEntry(mine);
      await expect(mine.locator("li")).toHaveCount(6);
      await expect(mine.locator("li").first()).toContainText(
        "из вашего Rulesync",
      );
      expect(await sideways(page)).toBe(0);
      await capture(page, info, "catalogue-items", skills);

      const servers = await openSection(section, "servers");
      const figma = servers.locator('[data-server="figma"]');
      await openEntry(figma);
      await expect(figma).toContainText("В Codex только «Везде»");
      const devtools = servers.locator('[data-server="chrome-devtools"]');
      await openEntry(devtools);
      await expect(devtools).toContainText(
        "В ~/.claude есть ваш с таким именем",
      );

      await openSection(section, "found");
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
      await expectOpenedAtTop(dialog);
      await capture(page, info, "layer", "as-opened");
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
      expect(await sideways(page)).toBe(0);
      await capture(page, info, "catalogue-worst");

      await openSection(section, "found");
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
      await expectOpenedAtTop(dialog);
      await capture(page, info, "layer-blocked", "as-opened");
      await dialog.getByRole("button", { name: "Закрыть" }).click();

      // Long names and paths wrap inside their rows.
      const homes = await openSection(section, "homes");
      await openEntry(homes.locator('[data-home="codex-2"]'));
      const skills = await openSection(section, "skills");
      await openEntry(
        skills.locator(
          '[data-item="integrations-with-payment-gateways-of-farm-cooperatives-and-regional-marketplaces"]',
        ),
      );
      await openEntry(skills.locator('[data-own-items="skill"]'));
      expect(await sideways(page)).toBe(0);
      await capture(page, info, "catalogue-worst-open", homes);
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
      await expect(fresh.locator('[data-question="work"]')).toContainText(
        "context7",
      );
      await expect(fresh.locator("[data-add]")).toBeDisabled();
      await capture(page, info, "question");
      await fresh.locator("[data-skip]").click();
      await expect(fresh.locator('[data-question="memory"]')).toBeVisible();
      await fresh.locator("[data-skip]").click();

      const done = catalogue(page);
      await expect(done.locator("[data-first-run]")).toHaveCount(0);
      for (const id of ["skills", "rules"]) {
        const group = await openSection(done, id);
        const switches = group.locator("[data-item] input");
        await expect(switches).not.toHaveCount(0);
        for (const item of await switches.all())
          await expect(item).not.toBeChecked();
      }
      // No MCP server is on, context7 included, and memory stays off.
      const servers = await openSection(done, "servers");
      await expect(servers.locator("h4")).toContainText(
        "Память в новых проектах выкл · серверов включено 0 из 4",
      );
      await expect(
        servers.locator("[data-memory-default] input"),
      ).not.toBeChecked();
      const switches = servers.locator("[data-server] input[role='switch']");
      await expect(switches).toHaveCount(4);
      for (const item of await switches.all())
        await expect(item).not.toBeChecked();
      await expect(
        servers.getByRole("switch", { name: "context7", exact: true }),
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
      // His chrome-devtools runs in ~/.claude; the switch stays for the others.
      const devtools = block.locator('[data-project-server="chrome-devtools"]');
      await expect(devtools.locator("[data-owner-homes]")).toContainText(
        "~/.claude",
      );
      await devtools.locator('[data-choice="on"]').click();
      await expect(devtools.locator("[data-effective]")).toHaveAttribute(
        "data-effective",
        "on",
      );
      await expect(block.locator("[data-everywhere]")).toContainText("github");
      expect(await sideways(page)).toBe(0);
      await capture(page, info, "project", block);

      await block.getByRole("link", { name: "Открыть каталог" }).click();
      const section = catalogue(page);
      await expect(section).toBeVisible();
      const servers = await openSection(section, "servers");
      await servers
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

    test("memory in his Basic Memory waits for his consent", async ({
      page,
    }, info) => {
      await open(page, "/?section=settings&settings=catalogue");
      const servers = await openSection(catalogue(page), "servers");
      await servers.locator("[data-memory-default] input").check();

      await go(page, "/?project=demo-sinitsa&tab=settings");
      const block = page.locator('[data-project-catalogue="sinitsa"]');
      await expect(block).toBeVisible();
      const memory = block.locator("[data-project-memory] [data-effective]");
      await expect(memory).toHaveAttribute("data-effective", "consent");
      await expect(memory).toContainText("Ждёт вашего согласия");
      await expect(block.locator("[data-memory-scope]")).toHaveCount(0);

      await block.locator("[data-open-consent]").click();
      const dialog = page.locator("[data-memory-consent]");
      await expect(dialog).toBeVisible();
      // It opens at its top: the title and the exact command are on screen
      // before any scrolling, and approval is not what the owner sees first.
      await expectOpenedAtTop(dialog);
      const command = dialog.locator("pre");
      await expect(command).toContainText("project add ade-sinitsa");
      await expect(command).toBeInViewport({ ratio: 1 });
      await capture(page, info, "consent", "as-opened");
      const writes = dialog.locator(".catalogue-writes li");
      await expect(writes).toHaveCount(5);
      await expect(dialog).toContainText("проиндексирует заметки");
      await expect(dialog).toContainText("сверит проекты из config.json");
      await dialog.getByRole("button", { name: "Включить память" }).click();
      await expect(dialog).toBeHidden();
      await expect(memory).toHaveAttribute("data-effective", "on");
      await expect(block.locator("[data-memory-scope]")).toBeVisible();
    });
  });
}

for (const [width, height] of [
  [390, 844],
  [800, 600],
] as const) {
  test(`@webkit ADE-889 frame English memory setup at ${width}px`, async ({
    page,
  }, info) => {
    await page.setViewportSize({ width, height });
    await page.addInitScript(() =>
      localStorage.setItem("ade.ui.language.v1", "en"),
    );
    await open(page, "/?section=settings&settings=catalogue&data=empty");
    const fresh = page.locator("[data-first-run]");
    await fresh.locator('input[name="memory"][value="bundled"]').check();
    await fresh.locator("[data-next]").click();
    await fresh.locator("[data-skip]").click();
    const memory = fresh.locator('[data-question="memory"]');
    await expect(memory).toContainText(
      "Shared memory for all agents in the project, whichever program they use. Each project can choose its own settings later.",
    );
    await memory.scrollIntoViewIfNeeded();
    await shot(page, {
      path: info.outputPath(`catalogue-memory-en-${width}.png`),
    });
  });
}
