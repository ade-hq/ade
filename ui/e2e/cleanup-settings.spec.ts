// ADE-546 (core-ipc 4.4.9): the cleanup of task folders, for the computer in
// «Папка проектов» and for a project in its settings.
import { expect, test, type Page, type TestInfo } from "@playwright/test";
import { addControlCore, teamId } from "./support/control-core";
import { shot } from "./support/core-build";

const labels = {
  ru: {
    locale: "ru-RU",
    folder: "Папка проектов",
    name: "Уборка рабочих папок задач",
    about: "Ветка остаётся всегда.",
    off: "Не убирать",
    suggest: "Предлагать",
    automatic: "Убирать автоматически",
    later: "Пока только на Linux.",
    inherit: (mode: string) => `Как на компьютере: ${mode}`,
    section: "Где лежат проекты, уборка папок задач",
    list: "Список будет на вкладке «Worktree» проекта.",
    phone: (value: string) => `${value}. Меняется на компьютере.`,
    phoneInherit: (mode: string) =>
      `Как на компьютере: ${mode}. Меняется там же.`,
    days: "Сколько дней ждать после закрытия задачи",
  },
  en: {
    locale: "en-US",
    folder: "Projects folder",
    name: "Cleaning up task folders",
    about: "The branch always stays.",
    off: "Do not remove",
    suggest: "Suggest",
    automatic: "Remove automatically",
    later: "Only on Linux for now.",
    inherit: (mode: string) => `Same as on this computer: ${mode}`,
    section: "Where projects live, cleanup of task folders",
    list: "The list is on the project's Worktree tab.",
    phone: (value: string) => `${value}. Change it on the computer.`,
    phoneInherit: (mode: string) =>
      `Same as on the computer: ${mode}. Change it there.`,
    days: "Days to wait after a task closes",
  },
} as const;

type Saved = Record<string, unknown>;
type Change = { id: string; project_id?: string; value: unknown };
type Refusal = { code: string; details: Record<string, unknown> };

/**
 * Lets the fake core of `control-core.ts` know the three settings. It refuses
 * them as unknown; here that answer is replaced on its way to the page, so the
 * order of the frames stays the core's own. The first reads get `refusals`.
 */
function cleanupCore(setup: {
  saved: Saved;
  phone: boolean;
  refusals: Refusal[];
  /** The modes that the core takes, as its answer describes the setting. */
  allowed?: string[] | undefined;
}) {
  const { saved, phone, refusals, allowed } = setup;
  const changes: Change[] = [];
  const reads: string[] = [];
  const answers = new Map<number, unknown>();
  const internals = Reflect.get(window, "__TAURI_INTERNALS__") as {
    transformCallback: (callback: (message: unknown) => void) => number;
    invoke: (command: string, args: unknown) => Promise<unknown>;
  };
  const { transformCallback, invoke } = internals;
  const decode = (bytes: Uint8Array) =>
    JSON.parse(new TextDecoder().decode(bytes.subarray(1))) as {
      t: string;
      id: number;
      ev?: number;
      op?: string;
      args?: Change;
    };
  internals.transformCallback = (callback) =>
    transformCallback((sent) => {
      const { index, message } = sent as { index: number; message: unknown };
      if (message instanceof Uint8Array && message[0] === 0) {
        const frame = decode(message);
        if (frame.t === "res" && answers.has(frame.id)) {
          const answer = answers.get(frame.id);
          answers.delete(frame.id);
          const body = new TextEncoder().encode(
            JSON.stringify({
              t: "res",
              id: frame.id,
              ev: frame.ev,
              ...(answer as object),
            }),
          );
          const changed = new Uint8Array(body.length + 1);
          changed.set(body, 1);
          callback({ index, message: changed });
          return;
        }
      }
      callback(sent);
    });
  internals.invoke = (command, args) => {
    if (command === "core_send" && args instanceof Uint8Array) {
      const frame = decode(args);
      const change = frame.args;
      if (change && String(change.id).startsWith("worktree_cleanup")) {
        if (frame.op === "settings.set") changes.push(change);
        if (frame.op === "settings.set" && !phone)
          saved[change.id] = change.value;
        const refusal =
          frame.op === "settings.get" ? refusals.shift() : undefined;
        if (frame.op === "settings.get") reads.push(change.id);
        if (refusal)
          answers.set(frame.id, {
            ok: false,
            error: {
              message: "Refused",
              retryable: false,
              admitted: false,
              ...refusal,
            },
          });
        else if (frame.op === "settings.get" || !phone)
          answers.set(frame.id, {
            ok: true,
            result: {
              value: saved[change.id],
              configured: true,
              ...(allowed ? { setting: { allowed } } : {}),
            },
          });
      }
    }
    return invoke(command, args);
  };
  Object.assign(window, {
    ADE_CLEANUP_CHANGES: changes,
    ADE_CLEANUP_READS: reads,
  });
}

const changes = (page: Page) =>
  page.evaluate(
    () =>
      (window as unknown as { ADE_CLEANUP_CHANGES: Change[] })
        .ADE_CLEANUP_CHANGES,
  );

const reads = (page: Page) =>
  page.evaluate(
    () =>
      (window as unknown as { ADE_CLEANUP_READS: string[] }).ADE_CLEANUP_READS,
  );

async function open(
  page: Page,
  url: string,
  saved?: Saved,
  phone = false,
  refusals: Refusal[] = [],
  allowed?: string[],
) {
  await addControlCore(page, {
    available: true,
    approvals: [],
    sessions: [],
    consents: [],
    phone,
  });
  if (saved)
    await page.addInitScript(cleanupCore, { saved, phone, refusals, allowed });
  await page.goto(url);
}

const first = {
  worktree_cleanup: "suggest",
  worktree_cleanup_days: 3,
  worktree_cleanup_project: "inherit",
};
const folderPage = "/?section=settings&settings=folder";
const projectPage = `/?project=${teamId}&tab=settings`;

/** By its label alone: the name of an option holds its hint too. */
const option = (page: Page, label: string) =>
  page
    .getByRole("option")
    .filter({ has: page.getByText(label, { exact: true }) });

for (const language of ["ru", "en"] as const) {
  const text = labels[language];

  for (const width of [390, 1024, 1200, 1440]) {
    const height = width === 390 ? 844 : 950;
    const frame = async (page: Page, info: TestInfo, name: string) => {
      await page.evaluate(() => document.fonts.ready);
      expect(
        await page.evaluate(() => document.documentElement.scrollWidth),
      ).toBeLessThanOrEqual(width);
      await shot(page, {
        path: info.outputPath(
          `ade-546-${name}-${language}-${String(width)}.png`,
        ),
        animations: "disabled",
      });
    };

    // On a phone the list is a sheet at the window's lower edge.
    const insideTheWindow = async (page: Page) => {
      const gap = width === 390 ? 0 : 8;
      const list = page.locator(".dropdown[data-open] .dropdown-popup");
      const box = await list.boundingBox();
      if (!box) throw new Error("The list is not open");
      expect(box.x).toBeGreaterThanOrEqual(gap);
      expect(box.y).toBeGreaterThanOrEqual(gap);
      expect(box.x + box.width).toBeLessThanOrEqual(width - gap);
      expect(box.y + box.height).toBeLessThanOrEqual(height - gap);
      // Every choice is in view, none behind a scroll.
      expect(
        await list
          .locator(".dropdown-list")
          .evaluate((all) => all.scrollHeight <= all.clientHeight),
      ).toBe(true);
    };

    test.describe(`folder cleanup, ${language} at ${String(width)}px`, () => {
      test.use({
        locale: text.locale,
        viewport: { width, height },
      });

      test("the computer's mode is chosen and the automatic one is not offered yet", async ({
        page,
      }, info) => {
        await open(page, folderPage, { ...first });
        const row = page.locator(".cleanup-settings");
        const mode = row.getByRole("combobox", { name: text.name });
        await expect(mode).toHaveText(text.suggest);
        await expect(row).toContainText(text.about);
        await expect(
          page.locator('[data-settings-section="folder"]'),
        ).toContainText(text.section);
        await expect(page.getByText(text.days)).toHaveCount(0);
        await row.scrollIntoViewIfNeeded();
        await frame(page, info, "computer-suggest");

        await mode.click();
        const automatic = page.getByRole("option", { name: text.automatic });
        await expect(automatic).toHaveAttribute("aria-disabled", "true");
        await expect(automatic).toContainText(text.later);
        await expect(option(page, text.suggest)).toContainText(text.list);
        await insideTheWindow(page);
        await frame(page, info, "computer-list");
        await automatic.click({ force: true });
        expect(await changes(page)).toEqual([]);

        await option(page, text.off).click();
        await expect(mode).toHaveText(text.off);
        await frame(page, info, "computer-off");
        expect(await changes(page)).toEqual([
          { id: "worktree_cleanup", value: "off" },
        ]);
      });

      test("a project follows the computer until it has its own mode", async ({
        page,
      }, info) => {
        await open(page, projectPage, { ...first });
        const section = page.getByRole("region", { name: text.name });
        const mode = section.getByRole("combobox", { name: text.name });
        await expect(mode).toHaveText(text.inherit(text.suggest));
        // The whole choice is legible, not its beginning.
        expect(
          await mode
            .locator(".dropdown-value")
            .evaluate((value) => value.scrollWidth <= value.clientWidth),
        ).toBe(true);
        await section.scrollIntoViewIfNeeded();
        await frame(page, info, "project-inherit");

        await mode.click();
        const automatic = page.getByRole("option", { name: text.automatic });
        await expect(automatic).toHaveAttribute("aria-disabled", "true");
        await expect(automatic).toContainText(text.later);
        await expect(option(page, text.suggest)).toContainText(text.list);
        await insideTheWindow(page);
        await frame(page, info, "project-list");

        for (const [value, name] of [
          ["suggest", text.suggest],
          ["off", text.off],
        ] as const) {
          if (value === "off") await mode.click();
          await option(page, name).click();
          await expect(mode).toHaveText(name);
          await section.scrollIntoViewIfNeeded();
          await frame(page, info, `project-${value}`);
        }
        const id = "worktree_cleanup_project";
        expect(await changes(page)).toEqual([
          { id, value: "suggest", project_id: teamId },
          { id, value: "off", project_id: teamId },
        ]);
      });
    });
  }

  test.describe(`folder cleanup on a phone, ${language}`, () => {
    test.use({ locale: text.locale, viewport: { width: 390, height: 844 } });

    for (const [place, url, shown] of [
      ["computer", folderPage, text.phone(text.suggest)],
      ["project", projectPage, text.phoneInherit(text.suggest)],
    ] as const) {
      test(`the ${place}'s mode is read and not changed`, async ({
        page,
      }, info) => {
        await open(page, url, { ...first }, true);
        const row = page.locator(".cleanup-settings");
        await expect(row.getByRole("status")).toHaveText(shown);
        await expect(row.getByRole("combobox")).toHaveCount(0);
        await row.scrollIntoViewIfNeeded();
        await page.evaluate(() => document.fonts.ready);
        await shot(page, {
          path: info.outputPath(`ade-546-phone-${place}-${language}-390.png`),
          animations: "disabled",
        });
        expect(await changes(page)).toEqual([]);
      });
    }
  });
}

test("a core without the settings shows no row for them", async ({ page }) => {
  await open(page, folderPage);
  await expect(page.locator(".projects-root-settings")).toBeVisible();
  await expect(page.locator(".cleanup-settings")).toHaveCount(0);
});

test("a refusal that passes does not hide the settings for good", async ({
  page,
}) => {
  await open(page, folderPage, { ...first }, false, [
    { code: "shutting_down", details: {} },
    { code: "internal", details: {} },
  ]);
  // Two reads are refused, and the page asks every two seconds.
  await expect(page.locator(".cleanup-settings")).toBeVisible({
    timeout: 10_000,
  });
  expect((await reads(page)).length).toBeGreaterThanOrEqual(3);
});

test("a core that does not know the setting is asked once", async ({
  page,
}) => {
  const unknown = {
    code: "not_found",
    details: { kind: "setting", id: "worktree_cleanup" },
  };
  await open(
    page,
    folderPage,
    { ...first },
    false,
    Array.from({ length: 5 }, () => unknown),
  );
  await expect.poll(() => reads(page)).toEqual(["worktree_cleanup"]);
  // Longer than the page waits between two reads.
  await page.waitForTimeout(2500);
  expect(await reads(page)).toEqual(["worktree_cleanup"]);
  await expect(page.locator(".cleanup-settings")).toHaveCount(0);
});

/** What a core on Linux answers: it can tell the programs in a folder. */
const onLinux = ["off", "suggest", "automatic"];

const automaticWords = {
  ru: {
    hint: "adehq сам удаляет такие папки, когда пройдёт указанный срок. Проверяет после закрытия задачи и раз в сутки. Папки с несохранённой работой, открытым терминалом или запущенной программой и закреплённые остаются.",
    place: "Срок задаётся в «Настройках» → «Папка проектов».",
    save: "Сохранить",
  },
  en: {
    hint: "adehq removes such folders by itself once the set time has passed. It checks after a task closes and once a day. Folders with unsaved work, an open terminal or a running program stay, and so do pinned ones.",
    place: "The time is set in Settings → Projects folder.",
    save: "Save",
  },
} as const;

for (const language of ["ru", "en"] as const)
  for (const width of [390, 1024, 1200, 1440])
    test.describe(`automatic cleanup, ${language} at ${String(width)}px`, () => {
      const text = labels[language];
      const say = automaticWords[language];
      test.use({
        locale: text.locale,
        viewport: { width, height: width === 390 ? 844 : 950 },
      });

      const frame = async (page: Page, info: TestInfo, name: string) => {
        await page.evaluate(() => document.fonts.ready);
        expect(
          await page.evaluate(() => document.documentElement.scrollWidth),
        ).toBeLessThanOrEqual(width);
        await shot(page, {
          path: info.outputPath(
            `ade-547-${name}-${language}-${String(width)}.png`,
          ),
          animations: "disabled",
        });
      };

      test("the computer takes it, with its days beside it", async ({
        page,
      }, info) => {
        await open(page, folderPage, { ...first }, false, [], onLinux);
        const row = page.locator(".cleanup-settings");
        const mode = row.getByRole("combobox", { name: text.name });
        await mode.click();
        const automatic = option(page, text.automatic);
        await expect(automatic).not.toHaveAttribute("aria-disabled", "true");
        await expect(automatic).toContainText(say.hint);
        await expect(automatic).not.toContainText(text.later);
        await frame(page, info, "computer-list");
        await automatic.click();
        await expect(mode).toHaveText(text.automatic);

        const days = row.getByLabel(text.days);
        await expect(days).toHaveValue("3");
        await row.scrollIntoViewIfNeeded();
        await frame(page, info, "computer-automatic");
        await days.fill("7");
        await row.getByRole("button", { name: say.save }).click();
        await expect
          .poll(() => changes(page))
          .toEqual([
            { id: "worktree_cleanup", value: "automatic" },
            { id: "worktree_cleanup_days", value: 7 },
          ]);
      });

      test("a project shows the days while the mode holds there", async ({
        page,
      }, info) => {
        const saved = { ...first, worktree_cleanup: "automatic" };
        await open(page, projectPage, saved, false, [], onLinux);
        const section = page.getByRole("region", { name: text.name });
        const mode = section.getByRole("combobox", { name: text.name });
        await expect(mode).toHaveText(text.inherit(text.automatic));
        await expect(section).toContainText(say.place);
        await expect(section.getByLabel(text.days)).toHaveText("3");
        await expect(section.locator("input")).toHaveCount(0);
        await section.scrollIntoViewIfNeeded();
        await frame(page, info, "project-automatic");

        await mode.click();
        await option(page, text.suggest).click();
        await expect(mode).toHaveText(text.suggest);
        await expect(section).not.toContainText(text.days);
      });

      // Saved by hand, or by a core on another system. It is shown as it is.
      test("a saved one is shown where the core does not take it", async ({
        page,
      }, info) => {
        const saved = { ...first, worktree_cleanup: "automatic" };
        const elsewhere = onLinux.slice(0, 2);
        await open(page, folderPage, saved, false, [], elsewhere);
        const row = page.locator(".cleanup-settings");
        const mode = row.getByRole("combobox", { name: text.name });
        await expect(mode).toHaveText(text.automatic);
        await expect(row).not.toContainText(text.days);
        await mode.click();
        const automatic = option(page, text.automatic);
        await expect(automatic).toHaveAttribute("aria-disabled", "true");
        await expect(automatic).toContainText(text.later);
        await frame(page, info, "computer-elsewhere");
      });
    });

// The browser can run on another system than the core, so its own name must not
// decide: one of the two answers contradicts it wherever this runs.
for (const [where, allowed] of [
  ["takes", onLinux],
  ["does not take", onLinux.slice(0, 2)],
] as const)
  test(`the search has the days as a core that ${where} the automatic mode says`, async ({
    page,
  }) => {
    const text = labels.ru;
    const saved = { ...first, worktree_cleanup: "automatic" };
    await open(page, "/", saved, false, [], [...allowed]);
    // The list comes from the core, so it is there to be asked.
    await expect(page.locator(".project-list li").first()).toBeVisible();
    expect(await reads(page)).toEqual([]);

    const palette = page.getByRole("dialog", { name: "Палитра команд" });
    const field = palette.getByRole("combobox");
    const found = (name: string) =>
      palette.getByRole("option", { name, exact: true });
    // The second opening asks again, after the first answer has come.
    for (const asked of [1, 2]) {
      await page.keyboard.press("Control+K");
      await expect(field).toBeFocused();
      await expect
        .poll(() => reads(page))
        .toEqual(Array.from({ length: asked }, () => "worktree_cleanup"));
      await field.fill(text.name);
      await expect(found(text.name)).toBeVisible();
      if (asked === 2) break;
      await page.keyboard.press("Control+K");
      await expect(palette).toBeHidden();
    }
    await field.fill(text.days);
    if (where === "does not take") {
      await expect(found(text.days)).toHaveCount(0);
      return;
    }
    await found(text.days).click();
    await expect(page).toHaveURL(/[?&]settings=folder(?:&|$)/);
    await expect(page.getByLabel(text.days)).toHaveValue("3");
  });
