// ADE-281: the command palette on demo data. Its keys, a disabled row with
// its reason, a project's actions, the phone's sheet, and its four states at
// four widths in both languages for the PM's read.
import { expect, test, type Locator, type Page } from "@playwright/test";
import { writeFile } from "node:fs/promises";
import { fileURLToPath } from "node:url";
import { ru } from "../src/i18n/ru";
import type { Result } from "../src/ipc/wire";
import type {
  Common_AdapterRole,
  Common_Project,
  Common_TaskDetail,
  Common_TaskMail,
  Common_Terminal,
  Projects_run_binding,
  Search_hit,
} from "../src/ipc/wire.generated";
import {
  addCoreBridge,
  FIXTURE_BUILD,
  shot,
  type FixtureBuild,
} from "./support/core-build";
import { expectColumns } from "./support/columns";
import {
  accounts,
  addControlCore,
  controlPaletteSearch,
  controlRequests,
  leadRole,
  mainAccount,
  roles as controlRoles,
  singleId,
  teamId,
  terminals as controlTerminals,
  workerTerminal,
} from "./support/control-core";
import {
  addLateAnswers,
  answerIsLate,
  releaseAnswers,
} from "./support/late-answer";

test.describe.configure({ mode: "parallel" });

const words = {
  ru: {
    locale: "ru-RU",
    palette: "Палитра команд",
    field: "Поиск и команды",
    projects: "Проекты",
    recent: "Недавние",
    clear: "Очистить недавние",
    noRecent: "Недавних пока нет.",
    tasks: "Задачи",
    back: "Назад",
    settings: "Настройки",
    app: "Приложение",
    navigation: "Навигация",
    sections: "Разделы",
  },
  en: {
    locale: "en-US",
    palette: "Command palette",
    field: "Search and commands",
    projects: "Projects",
    recent: "Recent",
    clear: "Clear recent",
    noRecent: "Nothing recent yet.",
    tasks: "Tasks",
    back: "Back",
    settings: "Settings",
    app: "App",
    navigation: "Navigation",
    sections: "Sections",
  },
};

const project = "Лотос";

async function ready(page: Page, path = "/") {
  await page.goto(path);
  await expect(page.locator("[data-ui-ready]")).toBeVisible();
}

async function noSideScroll(page: Page, width: number) {
  expect(
    await page.evaluate(() => document.documentElement.scrollWidth),
  ).toBeLessThanOrEqual(width);
}

/** No word of a row is split over two lines inside its letters. */
async function wholeWords(page: Page) {
  const split = await page.evaluate(() =>
    [
      ...document.querySelectorAll<HTMLElement>(
        ".command-palette[open] :is(.palette-label, .palette-chip, .palette-detail, .palette-reason, .palette-group-title)",
      ),
    ].flatMap((element) => {
      const text = element.textContent ?? "";
      const range = document.createRange();
      const broken: string[] = [];
      for (const match of text.matchAll(/\S+/g)) {
        const node = [...element.childNodes].find(
          (child) => child.nodeType === Node.TEXT_NODE,
        );
        if (!node || element.childNodes.length !== 1) continue;
        range.setStart(node, match.index);
        range.setEnd(node, match.index + match[0].length);
        if (range.getClientRects().length > 1) broken.push(match[0]);
      }
      return broken;
    }),
  );
  expect(split, "words broken across lines").toEqual([]);
}

test("a held Run option activates across an empty search reply (ADE-329)", async ({
  page,
}, testInfo) => {
  const query = "Dev server";
  const label = `Запустить: ${query}`;
  const palette = racePalette(page);
  const field = palette.getByRole("combobox");
  const option = palette.getByRole("option", { name: label, exact: true });
  const command = page.locator(
    `[data-project-page="${raceProject.id}"] .run-tooltip [role="tooltip"]`,
  );
  const selectedTerminal = (id: string) =>
    page.locator(`.project-terminals [role="tab"][data-terminal="${id}"]`);
  const starts = () => page.evaluate(() => window.adePaletteRun.starts);
  const intendedStart = [
    { project_id: raceProject.id, revision: raceBinding.revision },
  ];
  const expectActiveOption = async () => {
    await expect(option).toHaveAttribute("aria-selected", "true");
    await expect(option).not.toHaveAttribute("aria-disabled", "true");
    await expect(option.locator(".palette-chip")).toHaveText(raceProject.name);
    await expect(field).toHaveAttribute(
      "aria-activedescendant",
      await option.evaluate((element) => element.id),
    );
    await expect(command).toHaveText(raceBinding.command);
  };

  let readEvidence: (() => Promise<object>) | undefined;
  let failed = false;
  const writeEvidence = async () => {
    try {
      const evidence = await readEvidence?.().catch(() => null);
      await writeFile(
        testInfo.outputPath("ade-329-palette-press.json"),
        JSON.stringify(
          { command: raceBinding.command, evidence: evidence ?? null },
          null,
          2,
        ),
      );
    } catch (error) {
      if (!failed) throw error;
    }
  };

  try {
    await addCoreBridge(page, runBridge, { ...raceBridge, holdSearch: query });
    await ready(page, `/?project=${raceProject.id}&tab=terminals`);
    const probe = await page.evaluateHandle(() => {
      const identify = (row: Element | null) =>
        row && {
          id: row.id,
          label: row.getAttribute("aria-label"),
          project: row.querySelector(".palette-chip")?.textContent,
        };
      const asOption = (target: EventTarget | null) =>
        target instanceof Element
          ? target.closest('.command-palette [role="option"]')
          : null;
      let pressed: Element | null = null;
      let releaseOption: Element | null = null;
      let pressPoint: { x: number; y: number } | undefined;
      let beforeUp: {
        option: ReturnType<typeof identify>;
        hit: ReturnType<typeof identify>;
        pressedConnected: boolean;
        sameAsPressed: boolean;
        startCount: number;
      } | null = null;
      const events: {
        type: string;
        at: number;
        trusted: boolean;
        option: ReturnType<typeof identify>;
        sameAsPressed: boolean;
        sameAsReleaseOption: boolean;
      }[] = [];
      for (const type of [
        "pointerdown",
        "mousedown",
        "pointerup",
        "mouseup",
        "click",
      ] as const) {
        document.addEventListener(
          type,
          (event) => {
            const option = asOption(event.target);
            if (type === "pointerdown") {
              pressed = option;
              pressPoint = { x: event.clientX, y: event.clientY };
            }
            events.push({
              type,
              at: performance.now(),
              trusted: event.isTrusted,
              option: identify(option),
              sameAsPressed: option !== null && option === pressed,
              sameAsReleaseOption: option !== null && option === releaseOption,
            });
          },
          true,
        );
      }
      return {
        beforeUp(option: Element) {
          releaseOption = option;
          const hit =
            pressPoint && document.elementFromPoint(pressPoint.x, pressPoint.y);
          beforeUp = {
            option: identify(option),
            hit: identify(asOption(hit ?? null)),
            pressedConnected: pressed?.isConnected ?? false,
            sameAsPressed: option === pressed,
            startCount: window.adePaletteRun.starts.length,
          };
        },
        read() {
          const { search, starts } = window.adePaletteRun;
          return {
            search: search && {
              heldAt: search.heldAt,
              releasedAt: search.releasedAt,
            },
            events,
            beforeUp,
            paletteOpen:
              document.querySelector(".command-palette[open]") !== null,
            startCount: starts.length,
            starts,
          };
        },
      };
    });
    const read = () => probe.evaluate((state) => state.read());
    readEvidence = read;

    await expect(selectedTerminal(raceShell.id)).toHaveAttribute(
      "aria-selected",
      "true",
    );
    await page.keyboard.press("Control+K");
    await field.fill(query);
    await expect
      .poll(() =>
        page.evaluate(() => window.adePaletteRun.search?.heldAt ?? null),
      )
      .not.toBeNull();
    await option.hover();
    await expectActiveOption();
    await page.mouse.down();
    expect((await read()).events).toContainEqual(
      expect.objectContaining({
        type: "pointerdown",
        trusted: true,
        option: expect.objectContaining({ label, project: raceProject.name }),
      }),
    );

    await page.evaluate(async () => {
      window.adePaletteRun.search?.release();
      // The reply resolves the real search promise. Observe the following render.
      await new Promise<void>((resolve) =>
        requestAnimationFrame(() => resolve()),
      );
    });
    await expectActiveOption();
    await option.evaluate((element, state) => state.beforeUp(element), probe);
    const held = await read();
    expect(held.search?.releasedAt).toEqual(expect.any(Number));
    expect(held.beforeUp?.startCount).toBe(0);
    await page.mouse.up();

    await expect(palette).toBeHidden();
    expect((await read()).events).toEqual(
      expect.arrayContaining([
        expect.objectContaining({
          type: "pointerup",
          trusted: true,
          sameAsReleaseOption: true,
        }),
        expect.objectContaining({
          type: "click",
          trusted: true,
          sameAsReleaseOption: true,
        }),
      ]),
    );
    await expect.poll(starts).toEqual(intendedStart);
    await expect(selectedTerminal(raceShell.id)).toHaveAttribute(
      "aria-selected",
      "true",
    );
    await answerStart(page);
    await expect(selectedTerminal(runTerminal.id)).toHaveAttribute(
      "aria-selected",
      "true",
    );
    expect(await starts()).toEqual(intendedStart);
  } catch (error) {
    failed = true;
    throw error;
  } finally {
    await writeEvidence();
  }
});

test.describe("the palette's keys", () => {
  test.use({ viewport: { width: 1440, height: 900 } });

  test("Ctrl+K, the top bar field and Ctrl+, open what they say", async ({
    page,
  }) => {
    const text = words.ru;
    await ready(page);
    const palette = page.getByRole("dialog", { name: text.palette });
    const field = palette.getByRole("combobox", { name: text.field });

    await page.keyboard.press("Control+K");
    await expect(field).toBeFocused();
    // The same chord closes it again.
    await page.keyboard.press("Control+K");
    await expect(palette).toBeHidden();

    const opener = page.getByRole("button", { name: text.field });
    await expect(opener).toHaveAttribute("aria-keyshortcuts", "Control+K");
    await opener.click();
    await expect(field).toBeFocused();
    await page.keyboard.press("Escape");
    await expect(palette).toBeHidden();
    await expect(opener).toBeFocused();

    await page.keyboard.press("Control+,");
    await expect(page).toHaveURL(/[?&]section=settings(?:&|$)/);
    await expect(
      page.getByRole("heading", { level: 2, name: text.settings, exact: true }),
    ).toBeFocused();
  });
});

test.describe("the palette's rows", () => {
  test.use({ viewport: { width: 1440, height: 900 } });

  test("a disabled row stays in the list and says why", async ({ page }) => {
    const text = words.ru;
    await ready(page);
    await page.keyboard.press("Control+K");
    const palette = page.getByRole("dialog", { name: text.palette });
    await palette.getByRole("combobox").fill("очистить");
    const row = palette.getByRole("option", { name: text.clear });
    await expect(row).toHaveAttribute("aria-disabled", "true");
    await expect(row).toHaveAttribute("aria-selected", "true");
    await expect(row).toContainText(text.noRecent);
    // Said once, in its row, as a note: an empty list is normal (ADE-281).
    // The field still reads it.
    await expect(palette.locator(".palette-foot")).not.toContainText(
      text.noRecent,
    );
    await expect(palette.getByRole("combobox")).toHaveAccessibleDescription(
      text.noRecent,
    );
    const colour = (selector: string) =>
      row
        .locator(selector)
        .evaluate((element) => getComputedStyle(element).color);
    expect(await colour(".palette-reason")).toBe(
      await colour(".palette-label"),
    );
    await row.hover();
    await expect(row).toHaveCSS("background-color", "rgba(0, 0, 0, 0)");
    await expect(
      palette.locator(".palette-row").filter({
        has: page.getByRole("option", { name: text.clear }),
      }),
    ).toHaveCSS("background-color", "rgba(0, 0, 0, 0)");
    // Enter on it runs nothing and reads the reason out.
    await page.keyboard.press("Enter");
    await expect(palette).toBeVisible();
    await expect(
      palette.locator('[role="status"][aria-live="polite"]'),
    ).toHaveText(text.noRecent);
  });

  test("a project's actions open with → and go back with ←", async ({
    page,
  }) => {
    const text = words.ru;
    await ready(page);
    await page.keyboard.press("Control+K");
    const palette = page.getByRole("dialog", { name: text.palette });
    const field = palette.getByRole("combobox");
    await field.fill("лот");
    const found = palette.getByRole("group", {
      name: text.projects,
      exact: true,
    });
    await expect(found.getByRole("option", { name: project })).toHaveAttribute(
      "aria-selected",
      "true",
    );
    await page.keyboard.press("ArrowRight");
    await expect(palette.locator(".palette-crumb")).toHaveText(`${project} ›`);
    await expect(field).toHaveValue("");
    await expect(
      palette.getByRole("option", { name: text.tasks, exact: true }),
    ).toBeVisible();
    await page.keyboard.press("ArrowLeft");
    await expect(palette.locator(".palette-crumb")).toHaveCount(0);

    await field.fill("лот");
    await page.keyboard.press("Tab");
    await field.fill(text.tasks);
    await page.keyboard.press("Enter");
    await expect(palette).toBeHidden();
    await expect(page).toHaveURL(/[?&]project=demo-lotos(?:&|$)/);
    await expect(page).toHaveURL(/[?&]tab=tasks(?:&|$)/);

    // What was chosen comes back first under «Недавние».
    await page.keyboard.press("Control+K");
    await expect(
      palette
        .getByRole("group", { name: text.recent, exact: true })
        .getByRole("option")
        .first(),
    ).toHaveAccessibleName(text.tasks);
  });
});

test.describe("the palette on a phone", () => {
  test.use({
    viewport: { width: 390, height: 844 },
    hasTouch: true,
    reducedMotion: "reduce",
  });

  test("is a sheet from the bottom with the field at its top", async ({
    page,
  }) => {
    const text = words.ru;
    await ready(page);
    await page.getByRole("button", { name: text.palette }).click();
    const palette = page.getByRole("dialog", { name: text.palette });
    await expect(palette.getByRole("combobox")).toBeFocused();
    const box = await palette.boundingBox();
    expect(box).not.toBeNull();
    if (!box) return;
    expect(Math.round(box.x)).toBe(0);
    expect(Math.round(box.width)).toBe(390);
    expect(Math.round(box.y + box.height)).toBe(844);
    await palette.getByRole("combobox").fill("лот");
    const row = palette.getByRole("option", { name: project });
    const height = (await row.boundingBox())?.height ?? 0;
    expect(height).toBeGreaterThanOrEqual(44);
    // No → key on a phone: the «⋯» beside the row opens its actions.
    await palette
      .getByRole("button", { name: new RegExp(project) })
      .first()
      .click();
    await expect(palette.locator(".palette-crumb")).toHaveText(`${project} ›`);
    await palette.getByRole("button", { name: text.back }).click();
    await expect(palette.locator(".palette-crumb")).toHaveCount(0);
  });
});

for (const language of ["ru", "en"] as const) {
  const text = words[language];
  for (const width of [390, 1024, 1200, 1440]) {
    test.describe(`palette states in ${language} at ${width}px`, () => {
      test.use({
        locale: text.locale,
        viewport: { width, height: width === 390 ? 844 : 900 },
      });

      test("empty, typed, disabled and a project's actions", async ({
        page,
      }, info) => {
        await ready(page);
        const palette = page.getByRole("dialog", { name: text.palette });
        const field = palette.getByRole("combobox");
        const open = async () => {
          await page.getByRole("button", { name: text.palette }).click();
          await expect(field).toBeFocused();
        };
        const capture = async (state: string) => {
          await page.evaluate(() => document.fonts.ready);
          await noSideScroll(page, width);
          await wholeWords(page);
          await expectColumns(page);
          await shot(page, {
            path: info.outputPath(`palette-${state}-${language}-${width}.png`),
            animations: "disabled",
          });
        };

        // The rail's «Настройки» icon, read while nothing covers the rail;
        // the rail shows from 1200 px (75rem).
        const railIcon =
          width >= 1200
            ? await page
                .getByRole("navigation", { name: text.sections, exact: true })
                .getByRole("link", { name: text.settings, exact: true })
                .locator("svg")
                .first()
                .evaluate((icon) => icon.innerHTML)
            : undefined;

        // Before anything is opened «Очистить недавние» has nothing to clear.
        await open();
        await field.fill(language === "ru" ? "очистить" : "clear");
        await expect(
          palette.getByRole("option", { name: text.clear }),
        ).toHaveAttribute("aria-disabled", "true");
        await capture("disabled");
        await page.keyboard.press("Escape");

        // A project opened from the palette fills «Недавние».
        await open();
        await field.fill("лот");
        await page.keyboard.press("Enter");
        await expect(page).toHaveURL(/[?&]project=demo-lotos(?:&|$)/);

        await open();
        await expect(
          palette.getByRole("group", { name: text.recent, exact: true }),
        ).toBeVisible();
        await capture("empty");

        // ADE-281, the PM's points. 2: the project's row names it once.
        const recentRow = palette
          .getByRole("group", { name: text.recent, exact: true })
          .getByRole("option")
          .first();
        await expect(recentRow).toHaveAccessibleName(project);
        await expect(recentRow.locator(".palette-chip")).toHaveCount(0);
        // Point 4: the app's «Настройки» has the rail's icon.
        const appSettings = palette
          .getByRole("group", { name: text.app, exact: true })
          .getByRole("option", { name: text.settings, exact: true });
        if (railIcon !== undefined) {
          expect(
            await appSettings
              .locator(".palette-mark svg")
              .evaluate((icon) => icon.innerHTML),
          ).toBe(railIcon);
        }
        // Point 6: no key chips on touch; the keyboard's widths keep them.
        if (width === 390) {
          await expect(palette.locator("kbd:visible")).toHaveCount(0);
        } else {
          await expect(palette.locator("kbd:visible").first()).toBeVisible();
        }
        // The nit, at every width: the highlighted row's «⋯» is inside its
        // highlight.
        await expect(recentRow).toHaveAttribute("aria-selected", "true");
        // Review B23: the row is the option's own wrapper.
        const line = recentRow.locator("xpath=..");
        const [box, more] = await Promise.all([
          line.boundingBox(),
          line.locator(".palette-more").boundingBox(),
        ]);
        if (!box || !more) throw new Error("No Recent row or its «⋯»");
        expect(more.x).toBeGreaterThanOrEqual(box.x);
        expect(more.x + more.width).toBeLessThanOrEqual(box.x + box.width);
        expect(
          await line.evaluate(
            (element) => getComputedStyle(element).backgroundColor,
          ),
        ).not.toBe("rgba(0, 0, 0, 0)");

        await field.fill(language === "ru" ? "на" : "se");
        await expect(palette.getByRole("option").first()).toBeVisible();
        await capture("typed");
        await page.keyboard.press("Escape");

        await open();
        await field.fill("лот");
        await field.press("ArrowRight");
        await expect(palette.locator(".palette-crumb")).toHaveText(
          `${project} ›`,
        );
        await capture("actions");
        // Point 4: each tab's row has that tab's icon, not one for all.
        const marks = await palette
          .getByRole("group", { name: text.navigation, exact: true })
          .locator(".palette-mark")
          .evaluateAll((icons) => icons.map((icon) => icon.innerHTML));
        expect(marks.length).toBeGreaterThan(1);
        expect(new Set(marks).size).toBe(marks.length);
      });
    });
  }
}

// Review B16 and B17: a role's form chosen in the palette opens where its
// «⋯» opens it and keeps the keyboard; the chosen tab does not take it back.
test.describe("a role's forms from the palette", () => {
  test.use({ locale: "ru-RU", viewport: { width: 1440, height: 900 } });

  test("«Изменить права роли» and «Восстановление» keep the focus in their forms", async ({
    page,
  }) => {
    await addControlCore(page, {
      available: true,
      approvals: [],
      sessions: [],
      consents: [],
    });
    await page.goto(
      `/?project=${teamId}&tab=terminals&terminal=${workerTerminal}`,
    );
    const header = page.locator(".project-terminals .role-tab-header");
    await expect(header).toBeVisible();
    const palette = page.getByRole("dialog", { name: words.ru.palette });
    const choose = async (label: string) => {
      await page.keyboard.press("Control+K");
      await palette.getByRole("combobox").fill(label);
      await palette
        .getByRole("option", { name: label, exact: true })
        .filter({ hasText: "Разработчик 2" })
        .first()
        .click();
      await expect(palette).toBeHidden();
    };
    /** Enough frames for any focus the palette queued to land. */
    const frames = () =>
      page.evaluate(
        () =>
          new Promise<void>((done) => {
            let left = 6;
            const tick = () =>
              --left > 0 ? requestAnimationFrame(tick) : done();
            requestAnimationFrame(tick);
          }),
      );

    await choose("Права в adehq");
    const sets = header.getByRole("form", { name: "Права в adehq" });
    await expect(sets).toBeVisible();
    await expect(sets.locator("input:checked")).toBeFocused();
    await frames();
    await expect(sets).toBeVisible();
    await expect(sets.locator("input:checked")).toBeFocused();
    await page.keyboard.press("Escape");
    await expect(sets).toHaveCount(0);

    await choose("Восстановление");
    const recovery = header.getByRole("form", {
      name: "Восстановление без вас",
    });
    await expect(recovery).toBeVisible();
    const first = recovery.getByRole("switch").first();
    await expect(first).toBeFocused();
    await frames();
    await expect(recovery).toBeVisible();
    await expect(first).toBeFocused();
  });
});

// Review B22: ADE-269's «Запустить» from the palette. A core with two
// projects: Reverie has a bound command the owner has not confirmed yet,
// Atlas has none.
type RunSetup = FixtureBuild & {
  locale: "ru" | "en";
  at: string;
  projects: Common_Project[];
  /** Each bound project's command, by the project's id. */
  bindings: Record<string, Projects_run_binding>;
  /** The projects whose command runs from the start. */
  live?: string[];
  /** The core holds its answers to `project.run.show` until `release()`. */
  held?: boolean;
  /** Hold one search answer for this exact query. */
  holdSearch?: string;
  terminals?: Common_Terminal[];
  /** A start waits for `answerStart()`, which opens the first terminal. */
  holdStarts?: boolean;
  runTerminal?: Common_Terminal;
  /** The shell a `terminal.create` opens: added, then answered with. */
  created?: Common_Terminal;
  /** The projects' agents; the core then has the agents feature. */
  roles?: Common_AdapterRole[];
  /** How the core meets an agent's start: kept waiting, or refused. */
  agentStarts?: "hold" | "refuse" | "no_account";
  /** The core offers the owner's pages: «Агенты» has its sections. */
  ownerPages?: boolean;
  sandbox?: boolean;
  thread?: {
    task: Common_TaskDetail;
    message: Common_TaskMail;
    hit: Search_hit;
  };
  phone?: boolean;
};

declare global {
  interface Window {
    adePaletteRun: {
      starts: Record<string, unknown>[];
      stops: Record<string, unknown>[];
      /** The tabs asked for; each stays waiting for the core's answer. */
      creates: Record<string, unknown>[];
      /** The restarts asked for, waiting in the same way. */
      respawns: Record<string, unknown>[];
      /** The closes asked for, waiting in the same way. */
      closes: Record<string, unknown>[];
      /** The agents' starts asked for (`agent.start`, `agent.relaunch`). */
      agents: { op: string; args: Record<string, unknown> }[];
      /** A run of the project's bound command starts going, with a new id. */
      goLive(projectId: string): void;
      /** The project's run ends by itself. */
      finish(projectId: string): void;
      /** The project's button gets another command. */
      rebind(projectId: string, label: string): void;
      /** The core tells of a tab as it is now. */
      tell(terminal: Common_Terminal): void;
      /** The held answers go out, and the next ones at once. */
      release(): void;
      search?: {
        heldAt: number | null;
        releasedAt: number | null;
        release(): void;
      };
      /** The held start succeeds: the core opened its terminal. */
      answerStart(): void;
      threadReads: number;
      answerThread(refused?: boolean): void;
      updateThread(): void;
      phoneStream(): {
        send_frame(bytes: Uint8Array): Promise<unknown>;
        receive_frame(): Promise<Uint8Array>;
        close(): void;
      };
      revoke(): void;
    };
    /** What the desktop window was asked to open in an editor (ADE-268). */
    adePaletteEditor: { opened: Record<string, unknown>[] };
  }
}

/** Runs in the page: everything it needs comes in `setup`. */
function runBridge(setup: RunSetup) {
  localStorage.setItem("ade.ui.language.v1", setup.locale);
  const epoch = "01a254bc-f780-7000-8000-b22000000000";
  const core = {
    version: setup.build,
    build: setup.build,
    instance_id: epoch,
    boot: "fixture",
    state: "ready",
    started_at: setup.at,
  };
  const limits = {
    max_frame_bytes: 4194304,
    max_inflight: 64,
    max_input_bytes: 65536,
    input_queue_bytes: 1048576,
    max_snapshot_bytes: 2097152,
    max_outbound_bytes: 16777216,
    journal_events: 10000,
    journal_ms: 600000,
    max_sub_pending: 2000,
    hello_timeout_ms: 5000,
  };
  const status = {
    core,
    limits,
    store: {
      state: "ok",
      schema_version: 24,
      path: "/state/ade.sqlite3",
      last_backup: null,
      last_backup_missing: false,
    },
    environment: { source: "inherited", warning: null, read_at: setup.at },
    git: { available: true, version: null },
    projects_root: "/home/user/project",
  };
  type Run = NonNullable<Result<"project.run.show">["run"]>;
  const bindings = new Map(Object.entries(setup.bindings));
  const runs = new Map<string, Run>();
  let launches = 0;
  const going = (): Run => ({
    id: `01a254bc-f780-7002-8001-b22${String(++launches).padStart(9, "0")}`,
    terminal_id: null,
    state: "active",
    exit_code: null,
    signal: null,
    start_error: null,
    finished_at: null,
    delivery: "none",
    recipient: null,
  });
  for (const projectId of setup.live ?? []) runs.set(projectId, going());
  let held = setup.held === true;
  const holding: (() => void)[] = [];
  let answerSearch: (() => void) | undefined;
  const starting: (() => void)[] = [];
  const readingThread: ((refused: boolean) => void)[] = [];
  let threadAvailable = false;
  const encoder = new TextEncoder();
  const decoder = new TextDecoder();
  const callbacks = new Map<number, (message: unknown) => void>();
  const subscriptions = new Set<number>();
  let nextCallback = 0;
  let channel: ((message: unknown) => void) | undefined;
  let index = 0;
  let ev = 1;
  const send = (frame: object) => {
    const body = encoder.encode(JSON.stringify(frame));
    const message = new Uint8Array(body.length + 1);
    message.set(body, 1);
    channel?.({ message, index: index++ });
  };
  const updated = (projectId: string) => {
    const project = setup.projects.find((each) => each.id === projectId);
    ++ev;
    for (const sub of subscriptions)
      send({ t: "evt", sub, ev, name: "project.updated", data: { project } });
  };
  window.adePaletteRun = {
    starts: [],
    stops: [],
    creates: [],
    respawns: [],
    closes: [],
    agents: [],
    threadReads: 0,
    goLive(projectId) {
      runs.set(projectId, going());
      updated(projectId);
    },
    finish(projectId) {
      const run = runs.get(projectId);
      if (run)
        runs.set(projectId, {
          ...run,
          state: "succeeded",
          exit_code: 0,
          finished_at: Date.parse(setup.at) + 60_000,
        });
      updated(projectId);
    },
    rebind(projectId, label) {
      const binding = bindings.get(projectId);
      if (binding)
        bindings.set(projectId, {
          ...binding,
          label,
          revision: binding.revision.replace("-7003-", "-7004-"),
        });
      updated(projectId);
    },
    tell(terminal) {
      setup.terminals = (setup.terminals ?? []).map((each) =>
        each.id === terminal.id ? terminal : each,
      );
      ++ev;
      for (const sub of subscriptions)
        send({
          t: "evt",
          sub,
          ev,
          name: "terminal.updated",
          data: { terminal },
        });
    },
    release() {
      held = false;
      for (const answer of holding.splice(0)) answer();
    },
    ...(setup.holdSearch === undefined
      ? {}
      : {
          search: {
            heldAt: null,
            releasedAt: null,
            release() {
              const search = window.adePaletteRun.search;
              if (!search || !answerSearch) return;
              search.releasedAt = performance.now();
              answerSearch();
              answerSearch = undefined;
            },
          },
        }),
    answerStart() {
      for (const answer of starting.splice(0)) answer();
    },
    answerThread(refused = false) {
      for (const answer of readingThread.splice(0)) answer(refused);
    },
    updateThread() {
      threadAvailable = true;
      ++ev;
      for (const sub of subscriptions)
        send({
          t: "evt",
          sub,
          ev,
          name: "mail.updated",
          data: { message: setup.thread?.message },
        });
    },
    phoneStream() {
      const frames: Uint8Array[] = [];
      let read: ((frame: Uint8Array) => void) | undefined;
      channel = (event) => {
        const { message } = event as { message: Uint8Array };
        if (!read) frames.push(message);
        else {
          const deliver = read;
          read = undefined;
          deliver(message);
        }
      };
      return {
        send_frame: (bytes) =>
          desktop.__TAURI_INTERNALS__.invoke("core_send", bytes),
        receive_frame: () =>
          new Promise((resolve) => {
            const first = frames.shift();
            if (first) resolve(first);
            else read = resolve;
          }),
        close() {
          channel = undefined;
          read = undefined;
        },
      };
    },
    revoke() {
      send({
        t: "bye",
        code: "capability_revoked",
        message: "Fixture revocation",
        reconnect_after_ms: null,
      });
    },
  };
  const desktop = {
    isTauri: true,
    __TAURI_INTERNALS__: {
      transformCallback(callback: (message: unknown) => void) {
        const id = ++nextCallback;
        callbacks.set(id, callback);
        return id;
      },
      unregisterCallback(id: number) {
        callbacks.delete(id);
      },
      async invoke(command: string, args: unknown) {
        switch (command) {
          case "core_open":
            channel = callbacks.get(
              (args as { channel: { id: number } }).channel.id,
            );
            index = 0;
            return { conn: 1 };
          case "desktop_build":
            return setup.desktop;
          case "list_repositories":
            return [];
          case "core_send":
            break;
          default:
            return null;
        }
        const data = JSON.parse(
          decoder.decode((args as Uint8Array).subarray(1)),
        ) as {
          t: string;
          op: string;
          id: number;
          args: Record<string, unknown>;
        };
        if (data.t === "hello") {
          send({
            t: "welcome",
            protocol: 1,
            core,
            // Roles reach the client through the control topic.
            features: (setup.roles
              ? ["project_run", "agents", "control"]
              : ["project_run"]
            ).concat(
              setup.ownerPages ? ["owner_pages"] : [],
              setup.thread ? ["tasks"] : [],
              setup.sandbox ? ["sandbox"] : [],
            ),
            limits,
            principal: setup.phone
              ? { kind: "phone", via: "phone-session" }
              : { kind: "owner", via: "peer" },
            grants: [{ ops: ["*"], scope: { kind: "all" } }],
          });
          return null;
        }
        if (data.t !== "req") return null;
        const reply = (result: object) =>
          send({ t: "res", id: data.id, ev, ok: true, result });
        const refuse = (code: string, admitted: boolean) =>
          send({
            t: "res",
            id: data.id,
            ev,
            ok: false,
            error: {
              code,
              message: `fixture: ${code}`,
              retryable: false,
              admitted,
              details: {},
            },
          });
        const projectId = String(data.args.project_id);
        switch (data.op) {
          case "core.status":
            reply(status);
            break;
          case "events.subscribe":
            subscriptions.add(data.id);
            reply({
              sub: data.id,
              cursor: { epoch, ev },
              snapshot: {
                core: status,
                projects: setup.projects,
                terminals: setup.terminals ?? [],
                operations: [],
                worktrees: [],
              },
            });
            break;
          case "events.unsubscribe":
            subscriptions.delete(Number(data.args.sub));
            reply({});
            break;
          case "project.list":
            reply({ projects: setup.projects });
            break;
          case "terminal.list":
            reply({
              terminals: (setup.terminals ?? []).filter(
                (terminal) => terminal.project_id === projectId,
              ),
            });
            break;
          case "role.list":
            reply({
              roles: (setup.roles ?? []).filter(
                (role) =>
                  data.args.project_id === undefined ||
                  role.project_id === projectId,
              ),
            });
            break;
          case "worktree.list":
            reply({ worktrees: [] });
            break;
          case "task.list":
            reply({
              tasks:
                setup.thread?.task.project_id === projectId
                  ? [setup.thread.task]
                  : [],
              next: null,
            });
            break;
          case "task.get":
            reply({ task: setup.thread?.task });
            break;
          case "task.events":
            reply({ events: [], next: null });
            break;
          case "mail.list": {
            const message = setup.thread?.message;
            if (!message || data.args.task_id !== message.task_id) {
              reply({ messages: [], next: null });
            } else if (threadAvailable) {
              reply({ messages: [message], next: null });
            } else {
              window.adePaletteRun.threadReads++;
              readingThread.push((refused) =>
                refused
                  ? refuse("unavailable", false)
                  : reply({ messages: [message], next: null }),
              );
            }
            break;
          }
          case "search.query": {
            const answer = () =>
              reply({
                hits: setup.thread ? [setup.thread.hit] : [],
                skipped: [],
                truncated: [],
              });
            const search = window.adePaletteRun.search;
            if (
              search &&
              search.heldAt === null &&
              data.args.text === setup.holdSearch
            ) {
              search.heldAt = performance.now();
              answerSearch = answer;
            } else answer();
            break;
          }
          case "project.run.show": {
            const answer = () =>
              reply({
                binding: bindings.get(projectId) ?? null,
                run: runs.get(projectId) ?? null,
              });
            if (held) holding.push(answer);
            else answer();
            break;
          }
          case "project.run.start": {
            // The start is recorded; the command itself is not run here.
            window.adePaletteRun.starts.push(data.args);
            const binding = bindings.get(projectId);
            if (binding)
              bindings.set(projectId, { ...binding, confirmed: true });
            const terminal = setup.runTerminal ?? setup.terminals?.[0];
            if (setup.holdStarts && terminal)
              starting.push(() => {
                if (setup.runTerminal) {
                  setup.terminals?.push(terminal);
                  ++ev;
                  for (const sub of subscriptions)
                    send({
                      t: "evt",
                      sub,
                      ev,
                      name: "terminal.added",
                      data: { terminal },
                    });
                }
                reply({ terminal });
              });
            else refuse("unavailable", true);
            break;
          }
          case "terminal.create": {
            // Recorded; without `created` left waiting, so the tab stays as
            // it is.
            window.adePaletteRun.creates.push(data.args);
            const terminal = setup.created;
            if (!terminal) break;
            ++ev;
            for (const sub of subscriptions)
              send({
                t: "evt",
                sub,
                ev,
                name: "terminal.added",
                data: { terminal },
              });
            reply({ terminal });
            break;
          }
          case "terminal.respawn":
            window.adePaletteRun.respawns.push(data.args);
            break;
          case "terminal.close":
            window.adePaletteRun.closes.push(data.args);
            break;
          case "agent.start":
          case "agent.stop":
          case "agent.relaunch":
            window.adePaletteRun.agents.push({ op: data.op, args: data.args });
            if (setup.agentStarts === "refuse") refuse("unavailable", false);
            if (setup.agentStarts === "no_account") refuse("no_account", false);
            break;
          case "project.run.stop": {
            window.adePaletteRun.stops.push(data.args);
            const run = runs.get(projectId);
            if (run)
              runs.set(projectId, { ...run, state: "stopped", finished_at: 1 });
            reply({});
            updated(projectId);
            break;
          }
          default:
            refuse("unsupported", false);
        }
        return null;
      },
    },
  };
  if (!setup.phone) Object.assign(window, desktop);
}

async function expectWindow(page: Page, width: number) {
  if (width === 390) return;
  await expectColumns(page);
  await expect(page.locator(".rail .project-list")).toBeVisible();
}

const runProject = (
  id: string,
  key: string,
  name: string,
  at: string,
): Common_Project => ({
  id,
  key,
  name,
  path: `/home/user/project/${name}`,
  canonical_path: `/home/user/project/${name}`,
  common_dir: `/home/user/project/${name}/.git`,
  default_branch: "main",
  agent_mode: "team",
  state: "ok",
  summary: {
    worktrees: {
      total: 1,
      sibling: 0,
      external: 0,
      missing: 0,
      possible_survivors: 0,
    },
    terminals: { running: 0 },
  },
  added_at: at,
});

/** A description that ends with `line`, after the row's project. */
const ending = (line: string) =>
  new RegExp(`${line.replace(/[.*+?^${}()|[\]\\]/g, "\\$&")}$`);

const runBinding = (
  project: Common_Project,
  label: string,
  at: string,
  confirmed: boolean,
): Projects_run_binding => ({
  revision: project.id.replace("-7001-", "-7003-"),
  label,
  command: "bun run dev",
  worktree_id: null,
  bound_by: null,
  bound_at: Date.parse(at),
  terms: { cwd: project.path, shell: "/bin/bash" },
  confirmed,
});

for (const language of ["ru", "en"] as const) {
  const text = words[language];
  const ru = language === "ru";
  const run = {
    label: "Dev server",
    bound: ru ? "Запустить: Dev server" : "Run: Dev server",
    stop: ru ? "Остановить: Dev server" : "Stop: Dev server",
    unbound: ru ? "Запустить" : "Run",
    asks: ru ? "Сначала спросит подтверждение" : "Asks before it runs",
    live: ru ? "Выполняется" : "Running",
    // No desktop window here: the browser runs it on the computer.
    computer: ru ? "на компьютере" : "on the computer",
    why: ru
      ? "Команду для «Запустить» ещё не выбрали. Выберите её в настройках проекта."
      : "No command has been chosen for Run yet. Choose one in the project's settings.",
    confirm: ru ? "Запустить «Dev server»?" : "Run “Dev server”?",
    start: ru ? "Запустить" : "Run",
    more: (name: string) => (ru ? `Действия: ${name}` : `Actions: ${name}`),
    settings: ru ? "Кнопка «Запустить»" : "Project Run button",
    projectSettings: ru ? "Настройки проекта" : "Project settings",
    where: ru ? "Запустить: где" : "Run: where",
  };
  for (const width of [390, 1024, 1200, 1440]) {
    test.describe(`the project's «Запустить» in ${language} at ${width}px (review B22)`, () => {
      test.use({
        locale: text.locale,
        viewport: { width, height: width === 390 ? 844 : 900 },
      });

      test("runs, asks first, stops, and says what to do when nothing is bound", async ({
        page,
      }, info) => {
        const at = "2026-12-18T02:00:00.000Z";
        const reverie = runProject(
          "01a254bc-f780-7001-8001-b22000000001",
          "reverie",
          "Reverie",
          at,
        );
        const atlas = runProject(
          "01a254bc-f780-7001-8001-b22000000002",
          "atlas",
          "Atlas",
          at,
        );
        await addCoreBridge(page, runBridge, {
          locale: language,
          at,
          projects: [reverie, atlas],
          bindings: { [reverie.id]: runBinding(reverie, run.label, at, false) },
        });
        await page.goto(`/?project=${reverie.id}`);
        await expectWindow(page, width);
        // The header's own button, which the palette presses.
        await expect(
          page.locator(".run-control").getByRole("button", { name: run.label }),
        ).toBeVisible();
        const palette = page.getByRole("dialog", { name: text.palette });
        const field = palette.getByRole("combobox");
        const open = async () => {
          await page.getByRole("button", { name: text.palette }).click();
          await expect(field).toBeFocused();
        };
        const capture = async (state: string) => {
          await page.evaluate(() => document.fonts.ready);
          await noSideScroll(page, width);
          await wholeWords(page);
          await shot(page, {
            path: info.outputPath(`palette-${state}-${language}-${width}.png`),
            animations: "disabled",
          });
        };

        // «Здесь» on the project: the bound command, which asks first.
        // «Недавние» lists it too once it has run, so the rows are read in
        // «Здесь».
        await open();
        const here = palette.getByRole("group", {
          name: ru ? "Здесь: Reverie" : "Here: Reverie",
          exact: true,
        });
        const bound = here.getByRole("option", {
          name: run.bound,
          exact: true,
        });
        await expect(bound).toHaveAccessibleDescription(
          `${run.asks} · ${run.computer}`,
        );
        await expect(bound).not.toHaveAttribute("aria-disabled", "true");
        await expect(
          palette.locator(".palette-group:not(:has([role=option]))"),
        ).toHaveCount(0);
        await capture("run");
        await bound.click();
        await expect(palette).toBeHidden();
        const confirm = page.getByRole("dialog", { name: run.confirm });
        await expect(confirm).toBeVisible();
        await confirm
          .getByRole("button", { name: run.start, exact: true })
          .click();
        await expect
          .poll(() => page.evaluate(() => window.adePaletteRun.starts.length))
          .toBe(1);
        expect(
          await page.evaluate(() => window.adePaletteRun.starts[0]?.confirm),
        ).toBeTruthy();

        // Confirmed now, once the button's request has settled: it runs at
        // once.
        await open();
        await expect(bound).toHaveAccessibleDescription(run.computer);
        await expect(bound).not.toHaveAttribute("aria-disabled", "true");
        await bound.click();
        await expect
          .poll(() => page.evaluate(() => window.adePaletteRun.starts.length))
          .toBe(2);
        expect(
          await page.evaluate(
            () => "confirm" in window.adePaletteRun.starts[1]!,
          ),
        ).toBe(false);
        await expect(confirm).toBeHidden();

        // A run going: the row stops it, as the button does.
        await page.evaluate(
          (id) => window.adePaletteRun.goLive(id),
          reverie.id,
        );
        await expect(
          page.locator(".run-control").getByRole("button", {
            name: ru ? "Остановить" : "Stop",
            exact: true,
          }),
        ).toBeVisible();
        await open();
        const stop = here.getByRole("option", {
          name: run.stop,
          exact: true,
        });
        await expect(stop).toHaveAccessibleDescription(
          `${run.live} · ${run.computer}`,
        );
        await stop.click();
        await expect
          .poll(() => page.evaluate(() => window.adePaletteRun.stops.length))
          .toBe(1);

        // Atlas has nothing bound: its row stays, says what to do, and
        // leads to the project's settings.
        await open();
        await field.fill("Atlas");
        await palette.getByRole("button", { name: run.more("Atlas") }).click();
        const unbound = palette.getByRole("option", {
          name: run.unbound,
          exact: true,
        });
        await expect(unbound).toHaveAttribute("aria-disabled", "true");
        await expect(unbound).toHaveAccessibleDescription(run.why);
        // Review B27: a disabled option takes no click. Chosen, it offers
        // its way out as the footer's button.
        await unbound.hover();
        await expect(unbound).toHaveAttribute("aria-selected", "true");
        const fix = palette.getByRole("button", {
          name: run.projectSettings,
          exact: true,
        });
        await expect(fix).toBeVisible();
        await capture("run-unbound");
        await fix.click();
        await expect(palette).toBeHidden();
        await expect(page).toHaveURL(
          new RegExp(`[?&]project=${atlas.id}(?:&|$)`),
        );
        await expect(page).toHaveURL(/[?&]tab=settings(?:&|$)/);
        await expect(
          page.getByRole("heading", { name: run.settings, exact: true }),
        ).toBeVisible();
      });
    });
  }

  // What no language changes runs in one.
  if (ru)
    test.describe(`the projects' «Запустить» from «Настройки» in ${language} (reviews B25, B26, B28)`, () => {
      test.use({ locale: text.locale, viewport: { width: 1440, height: 900 } });

      test("lists every project while the core answers and runs nothing a row no longer offers", async ({
        page,
      }) => {
        const at = "2026-12-18T02:00:00.000Z";
        const reverie = runProject(
          "01a254bc-f780-7001-8001-b22000000001",
          "reverie",
          "Reverie",
          at,
        );
        const atlas = runProject(
          "01a254bc-f780-7001-8001-b22000000002",
          "atlas",
          "Atlas",
          at,
        );
        const cobalt = runProject(
          "01a254bc-f780-7001-8001-b22000000003",
          "cobalt",
          "Cobalt",
          at,
        );
        await addCoreBridge(page, runBridge, {
          locale: language,
          at,
          projects: [reverie, atlas, cobalt],
          bindings: {
            [reverie.id]: runBinding(reverie, run.label, at, false),
            [cobalt.id]: runBinding(cobalt, "Build", at, true),
          },
          live: [cobalt.id],
          held: true,
        });
        await page.goto("/?section=settings");
        await expect(page.locator("[data-ui-ready]")).toBeVisible();
        const palette = page.getByRole("dialog", { name: text.palette });
        const field = palette.getByRole("combobox");
        await page.getByRole("button", { name: text.palette }).click();
        await expect(field).toBeFocused();

        // No project on screen: one step lists them, each still read.
        await field.fill(run.unbound);
        await palette
          .getByRole("option", { name: run.unbound, exact: true })
          .click();
        const where = palette.getByRole("group", {
          name: run.where,
          exact: true,
        });
        const listed = where.getByRole("option");
        await expect(listed).toHaveCount(3);
        for (const option of await listed.all())
          await expect(option).toHaveAccessibleDescription(
            ending("Проверяю, какая команда привязана к «Запустить»."),
          );

        // Review B26: the answers come while the list is open, and it keeps
        // every project under its own label.
        await page.evaluate(() => window.adePaletteRun.release());
        await expect(
          where.getByRole("option", { name: run.bound, exact: true }),
        ).toBeVisible();
        await expect(
          where.getByRole("option", { name: run.unbound, exact: true }),
        ).toHaveAttribute("aria-disabled", "true");
        const stale = where.getByRole("option", {
          name: "Остановить: Build",
          exact: true,
        });
        await expect(stale).toHaveAccessibleDescription(
          ending(`${run.live} · ${run.computer}`),
        );
        await expect(listed).toHaveCount(3);

        // Review B25: Cobalt's run ends while its row still reads
        // «Остановить». The header reads the core, shows what it does now and
        // takes the focus; nothing starts or stops.
        await page.evaluate((id) => window.adePaletteRun.finish(id), cobalt.id);
        await stale.click();
        await expect(palette).toBeHidden();
        await expect(page).toHaveURL(
          new RegExp(`[?&]project=${cobalt.id}(?:&|$)`),
        );
        await expect(
          page.locator(".run-control").getByRole("button", { name: "Build" }),
        ).toBeFocused();
        const sent = () =>
          page.evaluate(() => [
            window.adePaletteRun.starts.length,
            window.adePaletteRun.stops.length,
          ]);
        expect(await sent()).toEqual([0, 0]);

        // Review B28: back in «Настройки» Cobalt's command runs again and its
        // row reads «Остановить». That run ends and another starts from the
        // computer before the row is chosen: the header shows the new run's
        // «Остановить» and takes the focus; it is not stopped.
        await page.keyboard.press("Control+,");
        await expect(page).toHaveURL(/[?&]section=settings(?:&|$)/);
        await page.evaluate((id) => window.adePaletteRun.goLive(id), cobalt.id);
        await page.getByRole("button", { name: text.palette }).click();
        await expect(field).toBeFocused();
        await field.fill(run.unbound);
        await palette
          .getByRole("option", { name: run.unbound, exact: true })
          .click();
        await expect(stale).toHaveAccessibleDescription(
          ending(`${run.live} · ${run.computer}`),
        );
        await page.evaluate((id) => {
          window.adePaletteRun.finish(id);
          window.adePaletteRun.goLive(id);
        }, cobalt.id);
        await stale.click();
        await expect(palette).toBeHidden();
        await expect(page).toHaveURL(
          new RegExp(`[?&]project=${cobalt.id}(?:&|$)`),
        );
        await expect(
          page.locator(".run-control").getByRole("button", {
            name: "Остановить",
            exact: true,
          }),
        ).toBeFocused();
        expect(await sent()).toEqual([0, 0]);
      });
    });

  // ADE-1024: a row of the open palette stays as it was read. A press on one
  // that is old by now does nothing and says why, and the next opening has
  // the new state.
  const late = [
    {
      name: "a stop of a run that has ended",
      live: true,
      since: ["finish"],
      row: ru ? "Остановить: Build" : "Stop: Build",
      next: ru ? "Запустить: Build" : "Run: Build",
      line: ru ? "Команда уже завершилась." : "The command has already ended.",
      button: "Build",
    },
    {
      name: "a stop of a run that another one has followed",
      live: true,
      since: ["finish", "goLive"],
      row: ru ? "Остановить: Build" : "Stop: Build",
      next: ru ? "Остановить: Build" : "Stop: Build",
      line: ru
        ? "Тот запуск уже завершился. Сейчас идёт новый, он не остановлен."
        : "That run has already ended. A new one is running and was not stopped.",
      button: ru ? "Остановить" : "Stop",
    },
    {
      name: "a start of what runs already",
      live: false,
      since: ["goLive"],
      row: ru ? "Запустить: Build" : "Run: Build",
      next: ru ? "Остановить: Build" : "Stop: Build",
      line: ru ? "Команда уже выполняется." : "The command is already running.",
      button: ru ? "Остановить" : "Stop",
    },
    {
      name: "a start of a command that was changed",
      live: false,
      since: ["rebind"],
      row: ru ? "Запустить: Build" : "Run: Build",
      next: ru ? "Запустить: Test" : "Run: Test",
      line: ru
        ? "Команду этой кнопки изменили. Ничего не запущено."
        : "This button’s command has changed. Nothing was started.",
      button: "Test",
    },
  ] as const;
  for (const width of [390, 1440])
    test.describe(`an old row of the palette in ${language} at ${width}px (ADE-1024)`, () => {
      test.use({
        locale: text.locale,
        viewport: { width, height: width === 390 ? 844 : 900 },
      });
      for (const [index, each] of late.entries())
        test(`${each.name} says so and does nothing`, async ({
          page,
        }, info) => {
          const at = "2026-12-18T02:00:00.000Z";
          const reverie = runProject(
            "01a254bc-f780-7001-8001-b22000000001",
            "reverie",
            "Reverie",
            at,
          );
          const cobalt = runProject(
            "01a254bc-f780-7001-8001-b22000000003",
            "cobalt",
            "Cobalt",
            at,
          );
          await addCoreBridge(page, runBridge, {
            locale: language,
            at,
            projects: [reverie, cobalt],
            bindings: { [cobalt.id]: runBinding(cobalt, "Build", at, true) },
            live: each.live ? [cobalt.id] : [],
          });
          await page.goto("/?section=settings");
          await expect(page.locator("[data-ui-ready]")).toBeVisible();
          const palette = page.getByRole("dialog", { name: text.palette });
          const field = palette.getByRole("combobox");
          const where = palette.getByRole("group", {
            name: run.where,
            exact: true,
          });
          const rowOf = (name: string) =>
            where.getByRole("option", { name, exact: true });
          const opens = async (name: string) => {
            await page.keyboard.press("Control+K");
            await expect(field).toBeFocused();
            await field.fill(run.unbound);
            await palette
              .getByRole("option", { name: run.unbound, exact: true })
              .click();
            await expect(rowOf(name)).toBeVisible();
          };
          const changes = () =>
            page.evaluate(
              ([id, since]) => {
                for (const step of since)
                  if (step === "rebind")
                    window.adePaletteRun.rebind(id, "Test");
                  else window.adePaletteRun[step](id);
              },
              [cobalt.id, each.since] as const,
            );

          await opens(each.row);
          await changes();
          await expect(rowOf(each.row), "the row stays").toBeVisible();
          await rowOf(each.row).click();
          await expect(palette).toBeHidden();
          const said = page.locator(".run-notice[aria-live=polite] > .notice");
          await expect(said, "the press is silent").toHaveText(each.line);
          await expect(said).toBeInViewport({ ratio: 1 });
          await expect(
            page
              .locator(".run-control")
              .getByRole("button", { name: each.button, exact: true }),
          ).toBeFocused();
          expect(
            await page.evaluate(() => [
              window.adePaletteRun.starts.length,
              window.adePaletteRun.stops.length,
            ]),
            "nothing starts or stops",
          ).toEqual([0, 0]);
          expect(
            await page.evaluate(() => document.documentElement.scrollWidth),
          ).toBeLessThanOrEqual(width);
          await shot(page, {
            path: info.outputPath(`late-${index + 1}-${language}-${width}.png`),
            animations: "disabled",
          });
          if (index === 0)
            await expect(said, "the line goes after ten seconds").toHaveCount(
              0,
              { timeout: 12_000 },
            );
        });

      test("the next opening has the new state", async ({ page }) => {
        const at = "2026-12-18T02:00:00.000Z";
        const cobalt = runProject(
          "01a254bc-f780-7001-8001-b22000000003",
          "cobalt",
          "Cobalt",
          at,
        );
        const reverie = runProject(
          "01a254bc-f780-7001-8001-b22000000001",
          "reverie",
          "Reverie",
          at,
        );
        await addCoreBridge(page, runBridge, {
          locale: language,
          at,
          projects: [reverie, cobalt],
          bindings: { [cobalt.id]: runBinding(cobalt, "Build", at, true) },
          live: [cobalt.id],
        });
        await page.goto("/?section=settings");
        await expect(page.locator("[data-ui-ready]")).toBeVisible();
        const palette = page.getByRole("dialog", { name: text.palette });
        const field = palette.getByRole("combobox");
        const opens = async () => {
          await page.keyboard.press("Control+K");
          await expect(field).toBeFocused();
          await field.fill(run.unbound);
          await palette
            .getByRole("option", { name: run.unbound, exact: true })
            .click();
        };
        const row = (name: string) =>
          palette
            .getByRole("group", { name: run.where, exact: true })
            .getByRole("option", { name, exact: true });
        const ended = late[0];
        await opens();
        await expect(row(ended.row)).toBeVisible();
        await page.evaluate((id) => window.adePaletteRun.finish(id), cobalt.id);
        await expect(row(ended.row), "the row stays").toBeVisible();
        await page.keyboard.press("Control+K");
        await expect(palette).toBeHidden();
        await opens();
        await expect(
          row(ended.next),
          "the next opening is as old as the last one",
        ).toBeVisible();
        await expect(row(ended.row)).toHaveCount(0);
      });

      test("an agent that stops right after the press says so", async ({
        page,
      }) => {
        const at = "2026-12-18T02:00:00.000Z";
        const reverie = runProject(
          "01a254bc-f780-7001-8001-b22000000001",
          "reverie",
          "Reverie",
          at,
        );
        const { roles, tab } = reverieRoles(reverie, at);
        const works: Common_Terminal = {
          ...tab,
          state: "running",
          exit: null,
          ...(tab.agent
            ? { agent: { ...tab.agent, state: "waiting_input" } }
            : {}),
        };
        await addCoreBridge(page, runBridge, {
          locale: language,
          at,
          projects: [reverie],
          bindings: {},
          terminals: [works],
          roles: roles.map((role) =>
            role.id === reviewerRole
              ? { ...role, state: "waiting_input" }
              : role,
          ),
        });
        await page.goto("/?section=settings");
        await expect(page.locator("[data-ui-ready]")).toBeVisible();
        const palette = page.getByRole("dialog", { name: text.palette });
        const field = palette.getByRole("combobox");
        await page.keyboard.press("Control+K");
        await expect(field).toBeFocused();
        const stop = ru ? "Остановить агента" : "Stop agent";
        await field.fill(stop);
        const row = palette.getByRole("option", { name: stop, exact: true });
        await row.click();
        // The agents' rows carry the action's name; the agent is their text.
        const agent = row.filter({ hasText: "Ревьюер" });
        await expect(agent).not.toHaveAttribute("aria-disabled", "true");
        // The press and the end of the agent, before its page is drawn.
        await agent.evaluate((option: HTMLElement, ended) => {
          option.click();
          window.adePaletteRun.tell(ended);
        }, tab);
        await expect(palette).toBeHidden();
        await expect(
          page.locator(".notice-region[role=status] > p.notice"),
          "the press is silent",
        ).toHaveText(ru ? "Агент уже остановлен." : "The agent has stopped.");
        expect(
          await page.evaluate(() => window.adePaletteRun.agents),
          "nothing is sent",
        ).toEqual([]);
      });
    });

  if (ru)
    test.describe(`the project's «Открыть в IDE» in ${language} (ADE-268)`, () => {
      test.use({ locale: text.locale });
      const ide = {
        label: "Открыть в IDE",
        choose: "Выберите редактор",
        editor: "Редактор",
        only: "Открывается только на компьютере.",
        where: "Открыть в IDE: где",
      };

      test("opens the project in the editor from the desktop window", async ({
        page,
      }) => {
        await page.setViewportSize({ width: 1440, height: 900 });
        await page.addInitScript(
          ({ language, locale }) => {
            localStorage.setItem("ade.ui.language.v1", language);
            const opened: Record<string, unknown>[] = [];
            Object.assign(window, {
              adePaletteEditor: { opened },
              isTauri: true,
              __ADE_DESKTOP__: {
                locale,
                ownFrame: true,
                editorSupported: true,
              },
              __TAURI_INTERNALS__: {
                async invoke(command: string, args: Record<string, unknown>) {
                  if (command === "editor_options")
                    return [{ id: "code", label: "Visual Studio Code" }];
                  if (command === "open_editor") opened.push(args);
                  if (command === "window_maximized") return false;
                  return null;
                },
              },
            });
          },
          { language, locale: text.locale },
        );
        await page.goto("/?data=demo&project=demo-lotos&tab=overview");
        await expect(page.locator(".project-head-ide")).toBeVisible();
        const palette = page.getByRole("dialog", { name: text.palette });
        // «Недавние» lists it too once it has run.
        const row = palette
          .getByRole("group", { name: /^Здесь: / })
          .getByRole("option", { name: ide.label, exact: true });
        const opened = () =>
          page.evaluate(() =>
            window.adePaletteEditor.opened.map((each) => each.id),
          );

        // The first time it asks for the editor, as the header's button does.
        await page.keyboard.press("Control+K");
        await expect(row).not.toHaveAttribute("aria-disabled", "true");
        await row.click();
        await expect(palette).toBeHidden();
        const dialog = page.getByRole("dialog", { name: ide.choose });
        await expect(dialog).toBeVisible();
        await dialog.getByRole("combobox", { name: ide.editor }).click();
        await dialog
          .getByRole("option", { name: "Visual Studio Code" })
          .click();
        await dialog.getByRole("button", { name: ide.label }).click();
        await expect.poll(opened).toEqual(["code"]);

        // On «Код» the tab's own button opens it, with the editor kept.
        await page
          .locator(".project-tabs")
          .getByRole("tab", { name: /^(Code|Код)$/ })
          .click();
        await expect(page.locator(".project-head-ide")).toHaveCount(0);
        await page.keyboard.press("Control+K");
        await row.click();
        await expect(palette).toBeHidden();
        await expect.poll(opened).toEqual(["code", "code"]);
        await expect(dialog).toHaveCount(0);
      });

      test(
        "says on the phone that it opens only on the computer",
        { tag: "@nightly-webkit" },
        async ({ page }) => {
          await page.setViewportSize({ width: 390, height: 844 });
          await page.addInitScript((language) => {
            localStorage.setItem("ade.ui.language.v1", language);
          }, language);
          await page.goto("/?project=demo-lotos&tab=overview");
          await expect(page.locator("[data-ui-ready]")).toBeVisible();
          await page.getByRole("button", { name: text.palette }).click();
          const palette = page.getByRole("dialog", { name: text.palette });
          const row = palette.getByRole("option", {
            name: ide.label,
            exact: true,
          });
          await expect(row).toHaveAttribute("aria-disabled", "true");
          await expect(row).toHaveAccessibleDescription(ide.only);
        },
      );

      // Review B29: with no project on screen the command lists the projects.
      test("lists the projects from «Настройки» on the phone, each saying why", async ({
        page,
      }) => {
        await page.setViewportSize({ width: 390, height: 844 });
        await page.addInitScript((language) => {
          localStorage.setItem("ade.ui.language.v1", language);
        }, language);
        await page.goto("/?section=settings");
        await expect(page.locator("[data-ui-ready]")).toBeVisible();
        await page.getByRole("button", { name: text.palette }).click();
        const palette = page.getByRole("dialog", { name: text.palette });
        await palette.getByRole("combobox").fill("IDE");
        await palette
          .getByRole("option", { name: ide.label, exact: true })
          .click();
        const where = palette.getByRole("group", {
          name: ide.where,
          exact: true,
        });
        const listed = where.getByRole("option");
        await expect(listed.filter({ hasText: project })).toHaveCount(1);
        for (const option of await listed.all()) {
          await expect(option).toHaveAttribute("aria-disabled", "true");
          await expect(option).toHaveAccessibleDescription(ending(ide.only));
        }
        // The chosen project shows why under its name, and choosing it only
        // says so.
        const lotos = listed.filter({ hasText: project });
        await lotos.hover();
        await expect(lotos).toHaveAttribute("aria-selected", "true");
        await expect(lotos.locator(".palette-reason")).toBeVisible();
        await expect(lotos.locator(".palette-reason")).toHaveText(ide.only);
        await page.keyboard.press("Enter");
        await expect(
          palette.locator('[role="status"][aria-live="polite"]'),
        ).toHaveText(ide.only);
        await expect(palette).toBeVisible();
        await expect(page).toHaveURL(/[?&]section=settings(?:&|$)/);
      });

      test("opens the project chosen from the projects list in the editor (review B29)", async ({
        page,
      }) => {
        await page.setViewportSize({ width: 1440, height: 900 });
        await page.addInitScript(
          ({ language, locale }) => {
            localStorage.setItem("ade.ui.language.v1", language);
            const opened: Record<string, unknown>[] = [];
            Object.assign(window, {
              adePaletteEditor: { opened },
              isTauri: true,
              __ADE_DESKTOP__: {
                locale,
                ownFrame: true,
                editorSupported: true,
              },
              __TAURI_INTERNALS__: {
                async invoke(command: string, args: Record<string, unknown>) {
                  if (command === "editor_options")
                    return [{ id: "code", label: "Visual Studio Code" }];
                  if (command === "open_editor") opened.push(args);
                  if (command === "window_maximized") return false;
                  return null;
                },
              },
            });
          },
          { language, locale: text.locale },
        );
        // The projects list: no project open.
        await page.goto("/?data=demo");
        await expect(page.locator("[data-ui-ready]")).toBeVisible();
        const palette = page.getByRole("dialog", { name: text.palette });
        await page.keyboard.press("Control+K");
        await palette.getByRole("combobox").fill("редактор");
        await palette
          .getByRole("option", { name: ide.label, exact: true })
          .click();
        const lotos = palette
          .getByRole("group", { name: ide.where, exact: true })
          .getByRole("option")
          .filter({ hasText: project });
        await expect(lotos).not.toHaveAttribute("aria-disabled", "true");
        await lotos.click();
        await expect(palette).toBeHidden();
        await expect(page).toHaveURL(/[?&]project=demo-lotos(?:&|$)/);
        const dialog = page.getByRole("dialog", { name: ide.choose });
        await expect(dialog).toBeVisible();
        await dialog.getByRole("combobox", { name: ide.editor }).click();
        await dialog
          .getByRole("option", { name: "Visual Studio Code" })
          .click();
        await dialog.getByRole("button", { name: ide.label }).click();
        await expect
          .poll(() =>
            page.evaluate(() =>
              window.adePaletteEditor.opened.map((each) => each.id),
            ),
          )
          .toEqual(["code"]);
      });
    });
}

/** Marks the tab bar's scroller, the document on a phone, for `layout`. */
async function markScroller(page: Page) {
  await page.evaluate(() => {
    const bar = document.querySelector(".project-page > .project-tabs-frame");
    if (!bar) throw new Error("No project tab bar");
    let scroller = bar.parentElement;
    while (
      scroller &&
      !(
        ["auto", "scroll"].includes(getComputedStyle(scroller).overflowY) &&
        scroller.scrollHeight > scroller.clientHeight
      )
    )
      scroller = scroller.parentElement;
    const area = scroller ?? document.scrollingElement;
    if (!area) throw new Error("No scroller");
    area.setAttribute("data-scroll-probe", "");
  });
}

/** Where the marked scroller stands and where the tab bar is drawn. */
function layout(page: Page) {
  return page.evaluate(() => {
    const area = document.querySelector("[data-scroll-probe]");
    const bar = document
      .querySelector(".project-page > .project-tabs-frame")
      ?.getBoundingClientRect();
    return {
      scroll: area?.scrollTop,
      page: window.scrollY,
      bar: bar && {
        x: bar.x,
        y: bar.y,
        width: bar.width,
        height: bar.height,
      },
    };
  });
}

/** Layout of `url` opened directly by address under the same scroll position. */
async function layoutAtAddress(
  page: Page,
  url: string,
  expected: Awaited<ReturnType<typeof layout>>,
) {
  await page.goto(url);
  await expect(
    page.locator(".project-page .project-panel:not([hidden])"),
  ).toBeVisible();
  await page.addStyleTag({
    content: `
      .project-panel { padding-block: 150vh 300vh; }
      * { overflow-anchor: none; }
    `,
  });
  await markScroller(page);
  await page.evaluate(
    ({ scroll, pageY }) => {
      const area = document.querySelector("[data-scroll-probe]");
      if (area && typeof scroll === "number") area.scrollTop = scroll;
      window.scrollTo(0, pageY);
    },
    { scroll: expected.scroll, pageY: expected.page },
  );
  await frames(page);
  return layout(page);
}

/** Ten frames: any focus the palette queued has landed by then. */
function frames(page: Page) {
  return page.evaluate(
    () =>
      new Promise<void>((done) => {
        let left = 10;
        const next = () => (--left > 0 ? requestAnimationFrame(next) : done());
        requestAnimationFrame(next);
      }),
  );
}

/** A plain shell of the project that has ended. */
const endedShell = (project: Common_Project, at: string): Common_Terminal => ({
  id: "01a254bc-f780-7002-8001-b22000000101",
  project_id: project.id,
  worktree_id: null,
  cwd: project.path,
  shell: { program: "/bin/bash", args: [] },
  title: "bash",
  title_user: null,
  title_program: null,
  size: { cols: 80, rows: 24 },
  state: "exited",
  generation: 1,
  process: null,
  exit: {
    status: { kind: "unix_code", code: 0 },
    reason: "exited",
    forced: false,
    at,
  },
  survivors: "none",
  output_epoch: "01a254bc-f780-7000-8000-b22000000000",
  seq_head: 0,
  attached: 0,
  position: 0,
  created_at: at,
});

// Review B30, ADE-307: in a narrow window scrolled below the project's tabs,
// a launch from the palette on the tab on screen leaves the page where it is.
for (const width of [390, 800]) {
  test.describe(`a launch from the palette at ${width}px (review B30)`, () => {
    test.use({ locale: "ru-RU", viewport: { width, height: 700 } });

    test("keeps the scroll and the tab bar where they were", async ({
      page,
    }) => {
      const text = words.ru;
      const at = "2026-12-18T02:00:00.000Z";
      const reverie = runProject(
        "01a254bc-f780-7001-8001-b22000000001",
        "reverie",
        "Reverie",
        at,
      );
      await addCoreBridge(page, runBridge, {
        locale: "ru",
        at,
        projects: [reverie],
        bindings: {},
      });
      await page.goto(`/?project=${reverie.id}&tab=terminals`);
      await expect(page.locator(".project-terminals")).toBeVisible();
      // Room below the tabs whatever the tab holds, and no scroll anchoring
      // by the browser: what moves is what the app scrolls.
      await page.addStyleTag({
        content: `
          .project-terminals { padding-block-end: 300vh; }
          * { overflow-anchor: none; }
        `,
      });
      await markScroller(page);
      // The tab bar goes out of view above.
      const hidden = await page.evaluate(() => {
        const area = document.querySelector("[data-scroll-probe]");
        const bar = document.querySelector(
          ".project-page > .project-tabs-frame",
        );
        if (!area || !bar) throw new Error("No scroller or tab bar");
        const top =
          area === document.scrollingElement
            ? 0
            : area.getBoundingClientRect().top;
        area.scrollTop += bar.getBoundingClientRect().bottom - top + 120;
        return bar.getBoundingClientRect().bottom <= top;
      });
      expect(hidden).toBe(true);
      const before = await layout(page);
      expect(before.scroll).toBeGreaterThan(0);

      // The owner taps the sticky bar's button where it is drawn. A locator's
      // click would first scroll it out of the phone's scroll padding.
      const opener = await page
        .getByRole("button", { name: text.palette })
        .boundingBox();
      if (!opener) throw new Error("No palette button on screen");
      await page.mouse.click(
        opener.x + opener.width / 2,
        opener.y + opener.height / 2,
      );
      const palette = page.getByRole("dialog", { name: text.palette });
      await palette.getByRole("combobox").fill("Claude");
      const launch = palette.getByRole("option", {
        name: "Запустить Claude",
        exact: true,
      });
      await expect(launch).not.toHaveAttribute("aria-disabled", "true");
      // The tap and the palette left the page where it was.
      expect(await layout(page)).toEqual(before);
      await launch.click();
      await expect(palette).toBeHidden();
      await expect
        .poll(() => page.evaluate(() => window.adePaletteRun.creates.length))
        .toBe(1);
      await frames(page);
      expect(await layout(page)).toEqual(before);
    });
  });
}

/** Ids of the projects of the run fixture. */
const fixture = {
  reverie: "01a254bc-f780-7001-8001-b22000000001",
  atlas: "01a254bc-f780-7001-8001-b22000000002",
};

/** A shell `terminal.create` opens in the run fixture. */
const openedShell = (project: Common_Project, at: string): Common_Terminal => ({
  ...endedShell(project, at),
  id: "01a254bc-f780-7002-8001-b22000000102",
  state: "running",
  exit: null,
});

const reviewerRole = "01a254bc-f780-7003-8001-b22000000201";
const reviewerTerminal = "01a254bc-f780-7002-8001-b22000000201";

/**
 * Reverie's agents in the run fixture: «Лид», who never started, and
 * «Ревьюер», whose tab has ended.
 */
function reverieRoles(project: Common_Project, at: string) {
  const agentRole = (
    id: string,
    key: string,
    title: string,
    terminalId: string | null,
  ): Common_AdapterRole => ({
    id,
    project_id: project.id,
    key,
    title,
    client: "claude_code",
    model: "claude-opus-5-5",
    effort: "high",
    worktree_id: null,
    terminal_id: terminalId,
    session: null,
    history: [],
    state: terminalId ? "ended" : "never_started",
    created_at: at,
    updated_at: at,
    removed_at: null,
  });
  const agent = controlTerminals[0]?.agent;
  if (!agent) throw new Error("The control fixture has no agent's tab");
  const tab: Common_Terminal = {
    ...endedShell(project, at),
    id: reviewerTerminal,
    shell: { program: "/usr/bin/claude", args: [] },
    title: "Ревьюер",
    title_user: "Ревьюер",
    agent: { ...agent, role_id: reviewerRole, state: "ended" },
  };
  return {
    roles: [
      agentRole("01a254bc-f780-7003-8001-b22000000202", "lead", "Лид", null),
      agentRole(reviewerRole, "review", "Ревьюер", reviewerTerminal),
    ],
    tab,
  };
}

type Layout = Awaited<ReturnType<typeof layout>>;

/** One palette action that takes the owner to another tab or project. */
type Arrival = {
  name: string;
  /** The demo has no core: what the palette finds is what «Недавние» keeps. */
  core: "run" | "control" | "demo";
  kept?: readonly unknown[];
  /** The project and the tab the owner starts on. */
  project: string;
  tab: string;
  /** Run fixture: Reverie's command was never confirmed. */
  firstUse?: boolean;
  /** Run fixture: Reverie's agents, and how the core meets their starts. */
  agents?: "hold" | "refuse";
  /** Run fixture: the core offers the owner's pages (review B45). */
  ownerPages?: boolean;
  /**
   * What comes first: another project left scrolled, whose layout is the
   * one to keep, or a start still waiting.
   */
  before?: (page: Page, palette: Locator) => Promise<Layout | void>;
  choose: (palette: Locator, page: Page) => Promise<void>;
  /** What the core does once the palette has closed, and what it got. */
  after?: (page: Page) => Promise<void>;
  /** A fresh press after the destination's focus and layout checks. */
  afterLanding?: (page: Page) => Promise<void>;
  to: { project: string; tab: string };
  /** The control that ends with the focus. */
  focus?: string;
  /**
   * Ordinary navigation: the app's own focus, outside the tab's panel when
   * `focus` says so, as without the palette.
   */
  ordinary?: boolean;
  /**
   * The owner moved the page in `choose` (a click): the layout and the
   * focus to keep are those after it.
   */
  keepAfterChoose?: boolean;
  /**
   * The core refuses the press of this control: the page moves for the
   * refusal, no further than it takes to show it (ADE-515).
   */
  refused?: string;
};

/**
 * How far above the screen's edge a refusal in a role's row ends: the page
 * brings the box around it into view, which has 8px under the refusal
 * (team.css) and keeps 12px clear of the edge (core.css, `.press-answer`).
 */
const clearOfEdge = 8 + 12;

/**
 * The refusal under `pressed` and `pressed` itself are whole on the screen,
 * and since `stood` the page moved by no more than the refusal missed there.
 */
async function movedForRefusal(page: Page, pressed: Locator, stood: Layout) {
  const refusal = page
    .locator(".roster-item", { has: pressed })
    .getByRole("alert");
  await expect(refusal).toBeInViewport({ ratio: 1 });
  await expect(pressed).toBeInViewport({ ratio: 1 });
  await frames(page);
  const now = await layout(page);
  const shift = (now.scroll ?? 0) - (stood.scroll ?? 0);
  const past = await refusal.evaluate((element) => {
    const area = document.querySelector("[data-scroll-probe]");
    if (!area) throw new Error("No scroller");
    const edge =
      area === document.scrollingElement
        ? innerHeight
        : area.getBoundingClientRect().top + area.clientTop + area.clientHeight;
    return element.getBoundingClientRect().bottom - edge;
  });
  // How far past the edge the refusal would end, had the page not moved. A
  // page scrolls by whole pixels.
  const missing = past + shift;
  expect(shift).toBeLessThanOrEqual(Math.max(0, missing + clearOfEdge + 1));
  // The tab bar went along, and nothing else moved.
  expect(now).toEqual({
    scroll: now.scroll,
    page: stood.page && stood.page + shift,
    bar: stood.bar && { ...stood.bar, y: stood.bar.y - shift },
  });
}

/** Chooses the row named `name`, the one about `about` when given. */
async function pick(palette: Locator, name: string, about?: string) {
  const all = palette.getByRole("option", { name, exact: true });
  const row = about ? all.filter({ hasText: about }).first() : all;
  await expect(row).not.toHaveAttribute("aria-disabled", "true");
  await row.click();
}

/** A command before its target: its step, then the target `about`. */
async function step(
  palette: Locator,
  label: string,
  about: string,
  query = label,
) {
  await palette.getByRole("combobox").fill(query);
  await palette.getByRole("option", { name: label, exact: true }).click();
  await pick(palette, label, about);
}

/** Samples the RU 390 model step without adding calls between its actions. */
function recordModelStep(page: Page) {
  return page.evaluateHandle(() => {
    const paletteSelector = "dialog.command-palette";
    const optionSelector = '[role="option"]';
    const listSelector = '[role="listbox"]';
    const label = "Сменить модель…";
    const watched = document.querySelector<HTMLDialogElement>(paletteSelector);
    if (!watched) throw new Error("Palette recorder could not find the dialog");

    const eventTypes = [
      "pointerdown",
      "pointerup",
      "pointercancel",
      "mousedown",
      "mouseup",
      "click",
    ] as const;
    const listeners = new AbortController();
    const identityLimit = 256;
    const identities = new WeakMap<Event | Node, number>();
    let nextIdentity = 0;
    let identityOverflow = false;
    const identify = (object: Event | Node) => {
      const known = identities.get(object);
      if (known !== undefined) return known;
      if (nextIdentity === identityLimit) {
        identityOverflow = true;
        return null;
      }
      identities.set(object, ++nextIdentity);
      return nextIdentity;
    };
    const node = (element: Node | null) =>
      element && { id: identify(element), connected: element.isConnected };

    type Entry = { order: number; at: number; type: string };
    type History = { dropped: number; entries: Entry[] };
    const histories = new Map<string, History>();
    let order = 0;
    let samplingErrors = 0;
    const append = <T extends object>(type: string, limit: number, data: T) => {
      let history = histories.get(type);
      if (!history) {
        history = { dropped: 0, entries: [] };
        histories.set(type, history);
      }
      if (history.entries.length === limit) {
        history.entries.shift();
        history.dropped++;
      }
      history.entries.push({
        ...data,
        order: ++order,
        at: performance.now(),
        type,
      });
    };
    const observeSafely = (observe: () => void) => {
      try {
        observe();
      } catch {
        samplingErrors++;
      }
    };
    const foundNote = (list: Element) => {
      const note = list.querySelector(
        '[data-group="found"] [data-kind="note"]',
      );
      if (!note) return "no-note";
      switch (note.querySelector(".palette-reason")?.textContent) {
        case "adehq не ответил на поиск. Попробуйте ещё раз.":
          return "failed";
        case "Нет связи с adehq.":
          return "offline";
        case "Эта версия adehq на компьютере не ищет задачи и почту.":
          return "unsupported";
      }
      return note.getAttribute("aria-label") ===
        "Поиск идёт по последним 5\u00a0000 задачам и сообщениям"
        ? "limited"
        : "unknown-note";
    };

    let previousState: string | undefined;
    let dialogChanged = false;
    const sample = (
      source: "initial" | "input" | "mutation" | "event" | "final",
    ) => {
      const dialog = watched.isConnected
        ? watched
        : document.querySelector<HTMLDialogElement>(paletteSelector);
      dialogChanged ||= dialog !== watched;
      const list = dialog?.querySelector(listSelector) ?? null;
      const field =
        dialog?.querySelector<HTMLInputElement>('[role="combobox"]');
      const options = list?.querySelectorAll(
        `${optionSelector}[aria-label="${label}"]`,
      );
      let command: Element | null = null;
      let target: Element | null = null;
      for (const option of options ?? []) {
        if (option.matches('[data-kind="step"]')) command ??= option;
        if (
          option.matches('[data-kind="action"]') &&
          option.querySelector(".palette-chip")?.textContent ===
            "Разработчик 2 · Платёжный шлюз"
        )
          target ??= option;
      }
      const state = {
        dialog: node(dialog),
        list: node(list),
        open: dialog?.open ?? null,
        step: dialog ? dialog.querySelector(".palette-crumbs") !== null : null,
        query: !field
          ? null
          : field.value === ""
            ? "empty"
            : field.value === label
              ? "command"
              : "other",
        command: node(command),
        target: node(target),
        found: list ? foundNote(list) : null,
      };
      const serialized = JSON.stringify(state);
      if (source === "final" || serialized !== previousState) {
        append("state", 32, { source, ...state });
        previousState = serialized;
      }
    };

    const observer = new MutationObserver(() =>
      observeSafely(() => sample("mutation")),
    );
    const stop = () => {
      observer.disconnect();
      listeners.abort();
    };
    try {
      observer.observe(watched, {
        subtree: true,
        childList: true,
        characterData: true,
        attributes: true,
        attributeFilter: ["open", "data-kind", "data-group", "aria-label"],
      });
      if (watched.parentNode)
        observer.observe(watched.parentNode, { childList: true });
      document.addEventListener(
        "input",
        (event) => {
          if (event.target instanceof Node && watched.contains(event.target))
            observeSafely(() => sample("input"));
        },
        { capture: true, passive: true, signal: listeners.signal },
      );
      for (const type of eventTypes) {
        for (const phase of ["capture", "bubble"] as const) {
          document.addEventListener(
            type,
            (event) => {
              if (!event.isTrusted) return;
              observeSafely(() => {
                const path = event.composedPath();
                const match = (selector: string) =>
                  path.find(
                    (item): item is Element =>
                      item instanceof Element && item.matches(selector),
                  ) ?? null;
                const dialog = match(paletteSelector);
                append(`${type}:${phase}`, 8, {
                  event: identify(event),
                  trusted: true,
                  x: event.clientX,
                  y: event.clientY,
                  hit: node(event.target instanceof Node ? event.target : null),
                  option: node(dialog && match(optionSelector)),
                  list: node(dialog && match(listSelector)),
                  dialog: node(dialog),
                });
                sample("event");
              });
            },
            {
              capture: phase === "capture",
              passive: true,
              signal: listeners.signal,
            },
          );
        }
      }
      observeSafely(() => sample("initial"));
    } catch (error) {
      stop();
      throw error;
    }

    return (collect: boolean) => {
      stop();
      if (!collect) return null;
      observeSafely(() => sample("final"));
      return {
        entries: [...histories.values()]
          .flatMap(({ entries }) => entries)
          .sort((a, b) => a.order - b.order),
        counts: Object.fromEntries(
          [
            ...eventTypes.flatMap((type) => [
              `${type}:capture`,
              `${type}:bubble`,
            ]),
            "state",
          ].map((type) => {
            const history = histories.get(type);
            return [
              type,
              {
                retained: history?.entries.length ?? 0,
                dropped: history?.dropped ?? 0,
              },
            ];
          }),
        ),
        samplingErrors,
        identityOverflow,
        dialogChanged,
      };
    };
  });
}

/** The run fixture's record of `key`, once it has `count` items. */
async function reached(
  page: Page,
  key: "starts" | "creates" | "respawns" | "closes" | "agents",
  count = 1,
) {
  await expect
    .poll(() => page.evaluate((name) => window.adePaletteRun[name], key))
    .toHaveLength(count);
}

/** The run fixture's held start succeeds now. */
const answerStart = (page: Page) =>
  page.evaluate(() => window.adePaletteRun.answerStart());

/** Frames enough for a held request to outlast the move's own frames. */
function manyFrames(page: Page, count: number) {
  return page.evaluate(
    (left) =>
      new Promise<void>((done) => {
        const next = () => (--left > 0 ? requestAnimationFrame(next) : done());
        requestAnimationFrame(next);
      }),
    count,
  );
}

/**
 * Puts the first control of the tab on screen in the middle of its
 * scroller, the tab bar above out of view, and the focus on it.
 */
async function placeOrigin(page: Page) {
  const placed = await page.evaluate(() => {
    const area = document.querySelector("[data-scroll-probe]");
    const bar = document.querySelector(".project-page > .project-tabs-frame");
    const panel = [...document.querySelectorAll(".project-page")]
      .find((each) => each.getClientRects().length > 0)
      ?.querySelector(".project-panel:not([hidden])");
    const control = [
      ...(panel?.querySelectorAll<HTMLElement>(
        "a[href], button:not([disabled]), input:not([disabled]), select:not([disabled])",
      ) ?? []),
    ].find((each) => each.getClientRects().length > 0);
    if (!area || !bar || !control) throw new Error("Nothing to place");
    const whole = area === document.scrollingElement;
    const top = whole ? 0 : area.getBoundingClientRect().top;
    const height = whole ? innerHeight : area.clientHeight;
    area.scrollTop += control.getBoundingClientRect().top - (top + height / 2);
    control.focus({ preventScroll: true });
    const box = control.getBoundingClientRect();
    return {
      barHidden: bar.getBoundingClientRect().bottom <= top,
      controlShown: box.top >= top && box.bottom <= top + height,
      focused: document.activeElement === control,
    };
  });
  expect(placed).toEqual({
    barHidden: true,
    controlShown: true,
    focused: true,
  });
}

/**
 * The focus is inside the panel of the tab on screen, on something it can
 * use, and on `selector` when given; with `anywhere`, only on `selector`.
 */
function landed(page: Page, selector: string | null, anywhere = false) {
  return page.evaluate(
    ([wanted, outside]) => {
      const active = document.activeElement;
      if (!(active instanceof HTMLElement)) return false;
      if (outside) return wanted !== null && active.matches(wanted);
      const panel = [...document.querySelectorAll(".project-page")]
        .find((each) => each.getClientRects().length > 0)
        ?.querySelector(".project-panel:not([hidden])");
      if (!panel?.contains(active)) return false;
      if (active.matches(':disabled, [aria-disabled="true"]')) return false;
      return wanted === null || active.matches(wanted);
    },
    [selector, anywhere] as const,
  );
}

/** Atlas left scrolled on «Обзор», then Reverie open: Atlas's layout. */
async function atlasLeftScrolled(page: Page, palette: Locator) {
  const area = page.locator("[data-scroll-probe]");
  await area.evaluate((element) => {
    element.scrollTop = Math.round(innerHeight * 1.2);
  });
  const kept = await layout(page);
  expect(kept.scroll).toBeGreaterThan(0);
  await page.keyboard.press("Control+K");
  await palette.getByRole("combobox").fill("Reverie");
  await pick(palette, "Reverie");
  await expect(page).toHaveURL(
    new RegExp(`[?&]project=${fixture.reverie}(?:&|$)`),
  );
  await frames(page);
  return kept;
}

/** The project's tab named `name` in the bar above its panels. */
const projectTab = (page: Page, name: string) =>
  page
    .locator(".project-page > .project-tabs-frame")
    .getByRole("tab", { name, exact: true });

/** The section of «Агенты» named `name`, among its links. */
const ownerSection = (page: Page, name: string) =>
  page
    .locator(".project-page .owner-pages-nav")
    .getByRole("link", { name, exact: true });

/** «Ревьюер»'s tab among Reverie's terminals. */
const reviewerTab = (page: Page) =>
  page.locator(
    `.project-terminals [role="tab"][data-terminal="${reviewerTerminal}"]`,
  );

/** Reverie's «Запустить: Dev server», its start held by the core. */
async function heldRun(palette: Locator, page: Page) {
  await palette.getByRole("combobox").fill("Dev server");
  await pick(palette, "Запустить: Dev server");
  await expect(palette).toBeHidden();
  await reached(page, "starts");
}

const terminalArrivals: Arrival[] = [
  {
    name: "«Запустить Claude» (review B30)",
    core: "run",
    project: fixture.reverie,
    tab: "overview",
    choose: async (palette) => {
      await palette.getByRole("combobox").fill("Claude");
      await pick(palette, "Запустить Claude");
    },
    after: (page) => reached(page, "creates"),
    to: { project: fixture.reverie, tab: "terminals" },
  },
  {
    name: "«Запустить снова» (review B31)",
    core: "run",
    project: fixture.reverie,
    tab: "overview",
    choose: async (palette) => {
      await palette.getByRole("combobox").fill("Запустить снова");
      await pick(palette, "Запустить снова");
    },
    after: (page) => reached(page, "respawns"),
    to: { project: fixture.reverie, tab: "terminals" },
  },
  {
    // The core opens the shell, which then takes the keyboard (review B40).
    name: "«Новый терминал»",
    core: "run",
    project: fixture.reverie,
    tab: "overview",
    choose: async (palette) => {
      await palette.getByRole("combobox").fill("Новый терминал");
      await pick(palette, "Новый терминал");
    },
    after: (page) => reached(page, "creates"),
    to: { project: fixture.reverie, tab: "terminals" },
    focus: ".xterm-helper-textarea",
  },
  {
    name: "«Закрыть терминал» (review B40)",
    core: "run",
    project: fixture.reverie,
    tab: "overview",
    // The project's terminals are its rows; no step lists them.
    choose: async (palette) => {
      await palette.getByRole("combobox").fill("Закрыть терминал");
      await pick(palette, "Закрыть терминал", "bash");
    },
    after: (page) => reached(page, "closes"),
    to: { project: fixture.reverie, tab: "terminals" },
    focus: ".project-terminals > h4",
  },
  {
    // The core's reply comes after the palette has closed and opens the
    // run's terminal.
    name: "«Запустить: Dev server» (review B33)",
    core: "run",
    project: fixture.reverie,
    tab: "overview",
    choose: heldRun,
    after: answerStart,
    to: { project: fixture.reverie, tab: "terminals" },
  },
  {
    // The first use asks first; the owner reads it for a while, and the
    // core's reply comes long after the move's own frames (review B37).
    name: "a first «Запустить: Dev server» confirmed late (review B37)",
    core: "run",
    project: fixture.reverie,
    tab: "overview",
    firstUse: true,
    choose: async (palette, page) => {
      await palette.getByRole("combobox").fill("Dev server");
      await pick(palette, "Запустить: Dev server");
      const ask = page.getByRole("dialog", {
        name: "Запустить «Dev server»?",
      });
      await expect(ask).toBeVisible();
      await expect
        .poll(() =>
          ask.evaluate((dialog) => dialog.contains(document.activeElement)),
        )
        .toBe(true);
      await manyFrames(page, 90);
      await ask.getByRole("button", { name: "Запустить", exact: true }).click();
      await expect(ask).toBeHidden();
    },
    after: async (page) => {
      await reached(page, "starts");
      await manyFrames(page, 60);
      await expect(page).not.toHaveURL(/[?&]tab=/);
      await answerStart(page);
    },
    to: { project: fixture.reverie, tab: "terminals" },
  },
  {
    // A newer palette action came first: the held start's reply opens
    // nothing (review B38).
    name: "«Код» while a «Запустить» waits for the core (review B38)",
    core: "run",
    project: fixture.reverie,
    tab: "overview",
    choose: async (palette, page) => {
      await heldRun(palette, page);
      await page.keyboard.press("Control+K");
      await palette.getByRole("combobox").fill("Код");
      await pick(palette, "Код");
    },
    after: async (page) => {
      await expect(page).toHaveURL(/[?&]tab=code(?:&|$)/);
      await answerStart(page);
      await manyFrames(page, 10);
    },
    to: { project: fixture.reverie, tab: "code" },
  },
  {
    // The owner's own click on a tab came first: the held start's reply
    // opens nothing and moves neither the page nor the focus (review B38).
    name: "a tab clicked while a «Запустить» waits for the core (review B38)",
    core: "run",
    project: fixture.reverie,
    tab: "overview",
    choose: async (palette, page) => {
      await heldRun(palette, page);
      await projectTab(page, "Код").click();
      await expect(page).toHaveURL(/[?&]tab=code(?:&|$)/);
      // The app's own frames for the click come first.
      await frames(page);
    },
    keepAfterChoose: true,
    after: async (page) => {
      await answerStart(page);
      await manyFrames(page, 10);
    },
    to: { project: fixture.reverie, tab: "code" },
  },
  {
    // The owner went to «Код» and came back: the move stays theirs, and
    // the held start's reply opens nothing (review B42).
    name: "«Код» and back while a «Запустить» waits for the core (review B42)",
    core: "run",
    project: fixture.reverie,
    tab: "overview",
    choose: async (palette, page) => {
      await heldRun(palette, page);
      await projectTab(page, "Код").click();
      await expect(page).toHaveURL(/[?&]tab=code(?:&|$)/);
      await frames(page);
      await projectTab(page, "Обзор").click();
      await expect(page).not.toHaveURL(/[?&]tab=/);
      await frames(page);
    },
    keepAfterChoose: true,
    after: async (page) => {
      await answerStart(page);
      await manyFrames(page, 10);
    },
    to: { project: fixture.reverie, tab: "overview" },
  },
  {
    // The owner chose another terminal: the held start's reply leaves it
    // chosen (review B42).
    name: "another terminal chosen while a «Запустить» waits for the core (review B42)",
    core: "run",
    project: fixture.reverie,
    tab: "terminals",
    agents: "hold",
    choose: async (palette, page) => {
      await heldRun(palette, page);
      const chosen = reviewerTab(page);
      await chosen.click();
      await expect(chosen).toHaveAttribute("aria-selected", "true");
      await frames(page);
    },
    keepAfterChoose: true,
    after: async (page) => {
      await answerStart(page);
      await manyFrames(page, 10);
      await expect(reviewerTab(page)).toHaveAttribute("aria-selected", "true");
    },
    to: { project: fixture.reverie, tab: "terminals" },
  },
  {
    name: "«Убрать проект из списка…»",
    core: "run",
    project: fixture.reverie,
    tab: "overview",
    choose: async (palette) => {
      await palette.getByRole("combobox").fill("Убрать проект");
      await pick(palette, "Убрать проект из списка…");
    },
    to: { project: fixture.reverie, tab: "settings" },
    focus: '[data-action="project.remove"]',
  },
  {
    // A project's own setting (review B40).
    name: "«Показывать деплой на обзоре»",
    core: "run",
    project: fixture.reverie,
    tab: "overview",
    choose: async (palette) => {
      await palette.getByRole("combobox").fill("Показывать деплой");
      await pick(palette, "Показывать деплой на обзоре");
    },
    to: { project: fixture.reverie, tab: "settings" },
    focus: 'input[role="switch"]',
  },
  {
    name: "«Код»",
    core: "run",
    project: fixture.reverie,
    tab: "overview",
    choose: async (palette) => {
      await palette.getByRole("combobox").fill("Код");
      await pick(palette, "Код");
    },
    to: { project: fixture.reverie, tab: "code" },
  },
  {
    // «Агенты» on «Статус»: the palette's «Агенты» opens «Роли» as the tab
    // bar's button does, and the focus goes from the section links above
    // into «Роли» (review B45).
    name: "«Агенты» from a section of «Агенты» (review B45)",
    core: "run",
    project: fixture.reverie,
    tab: "agents",
    agents: "hold",
    ownerPages: true,
    before: async (page) => {
      await ownerSection(page, "Статус").click();
      await expect(page).toHaveURL(/[?&]team=status(?:&|$)/);
      await expect(page.locator(".owner-pages-roster")).toBeHidden();
    },
    choose: async (palette) => {
      await palette.getByRole("combobox").fill("Агенты");
      const row = palette
        .locator('[data-group="commands"]')
        .getByRole("option", { name: "Агенты", exact: true });
      await expect(row).not.toHaveAttribute("aria-disabled", "true");
      await row.click();
    },
    after: async (page) => {
      await expect(page).not.toHaveURL(/[?&]team=/);
      await expect(ownerSection(page, "Роли")).toHaveAttribute(
        "aria-current",
        "page",
      );
    },
    to: { project: fixture.reverie, tab: "agents" },
    focus: ".owner-pages-roster *",
  },
  {
    // Atlas was left scrolled on «Обзор»: it opens where it was.
    name: "another project's «Код» (review B35)",
    core: "run",
    project: fixture.atlas,
    tab: "overview",
    before: atlasLeftScrolled,
    choose: async (palette) => {
      await palette.getByRole("combobox").fill("Atlas");
      await expect(
        palette.getByRole("option", { name: "Atlas", exact: true }),
      ).toHaveAttribute("aria-selected", "true");
      await palette.getByRole("combobox").press("ArrowRight");
      await expect(palette.locator(".palette-crumb")).toHaveText("Atlas ›");
      await palette.getByRole("combobox").fill("Код");
      await pick(palette, "Код");
    },
    to: { project: fixture.atlas, tab: "code" },
  },
  {
    // A plain opening is ordinary navigation: the project as it was left,
    // its title with the focus (review B40).
    name: "another project opened as it was left (ordinary)",
    core: "run",
    project: fixture.atlas,
    tab: "overview",
    before: atlasLeftScrolled,
    choose: async (palette) => {
      await palette.getByRole("combobox").fill("Atlas");
      await pick(palette, "Atlas");
    },
    to: { project: fixture.atlas, tab: "overview" },
    focus: "#project-title",
    ordinary: true,
  },
];

const roleArrivals: Arrival[] = [
  {
    name: "a team agent's «Открыть терминал агента» (review B32)",
    core: "control",
    project: teamId,
    tab: "overview",
    choose: (palette) =>
      step(palette, "Открыть терминал агента", "Разработчик 2"),
    to: { project: teamId, tab: "terminals" },
    focus: ".role-view-terminal textarea",
  },
  {
    // The agent's header is on «Обзор» and opens «Терминалы» in turn.
    name: "a single agent's «Открыть терминал агента» (review B32)",
    core: "control",
    project: singleId,
    tab: "settings",
    choose: (palette) => step(palette, "Открыть терминал агента", "Сайт"),
    to: { project: singleId, tab: "terminals" },
    focus: ".role-view-terminal textarea",
  },
  {
    // This core reads no dialogue, so the tab's own heading takes it.
    name: "«Открыть диалог» (review B40)",
    core: "control",
    project: teamId,
    tab: "overview",
    choose: (palette) => step(palette, "Открыть диалог", "Разработчик 2"),
    to: { project: teamId, tab: "terminals" },
  },
  {
    name: "«Изменить права роли», a form of the agent's header (review B32)",
    core: "control",
    project: teamId,
    tab: "overview",
    choose: (palette) => step(palette, "Права в adehq", "Разработчик 2"),
    to: { project: teamId, tab: "terminals" },
    focus: "input:checked",
  },
  {
    name: "«Сменить модель…» (review B40)",
    core: "control",
    project: teamId,
    tab: "overview",
    choose: (palette) => step(palette, "Сменить модель…", "Разработчик 2"),
    to: { project: teamId, tab: "terminals" },
    focus: '.handover-model :is(button, [role="combobox"], select, input)',
  },
  {
    name: "the replacement found by «сменить аккаунт» (review B40)",
    core: "control",
    project: teamId,
    tab: "overview",
    choose: (palette) =>
      step(palette, accountStepLabel, "Разработчик 2", accountQuery),
    to: { project: teamId, tab: "terminals" },
    focus: '[role="combobox"], select',
  },
  {
    name: "the replacement found by «заменить агента» (review B40)",
    core: "control",
    project: teamId,
    tab: "overview",
    choose: (palette) =>
      step(palette, accountStepLabel, "Разработчик 2", "заменить агента"),
    to: { project: teamId, tab: "terminals" },
    focus: '[role="combobox"], select',
  },
  {
    // The single agent may change it; its header is on «Обзор».
    name: "«Память после длинного разговора» (review B40)",
    core: "control",
    project: singleId,
    tab: "settings",
    choose: (palette) =>
      step(palette, "Память после длинного разговора", "Сайт"),
    to: { project: singleId, tab: "overview" },
    focus: 'input[type="checkbox"]',
  },
  {
    name: "«Восстановление» (review B40)",
    core: "control",
    project: teamId,
    tab: "overview",
    choose: (palette) => step(palette, "Восстановление", "Разработчик 2"),
    to: { project: teamId, tab: "terminals" },
    focus: '[role="switch"]',
  },
  {
    name: "«Удалить роль…» (review B40)",
    core: "control",
    project: teamId,
    tab: "overview",
    choose: (palette) => step(palette, "Удалить роль…", "Разработчик 2"),
    to: { project: teamId, tab: "terminals" },
    focus: ".role-tab-remove button",
  },
  {
    // A working agent's stop asks first; the question takes the focus.
    name: "«Остановить агента» on a working agent (review B40)",
    core: "control",
    project: teamId,
    tab: "overview",
    choose: (palette) => step(palette, "Остановить агента", "Разработчик 2"),
    to: { project: teamId, tab: "terminals" },
    focus: ".core-confirm button.danger",
  },
  {
    // The core refuses the start: no agent's row comes, and the refusal
    // stands under the waiting role's «Запустить» (ADE-515).
    name: "a refused «Запустить агента» (review B34)",
    core: "run",
    project: fixture.reverie,
    tab: "overview",
    agents: "refuse",
    choose: (palette) => step(palette, "Запустить агента", "Лид"),
    after: (page) => reached(page, "agents"),
    to: { project: fixture.reverie, tab: "agents" },
    focus: "[data-view-title]",
    refused: "Запустить «Лид»",
  },
  {
    name: "a «Запустить агента» still waiting for the core (review B34)",
    core: "run",
    project: fixture.reverie,
    tab: "overview",
    agents: "hold",
    choose: (palette) => step(palette, "Запустить агента", "Лид"),
    after: (page) => reached(page, "agents"),
    to: { project: fixture.reverie, tab: "agents" },
  },
  {
    // A start waits, so the role's row offers its «Запустить» disabled.
    name: "an agent whose row is disabled (review B34)",
    core: "run",
    project: fixture.reverie,
    tab: "overview",
    agents: "hold",
    before: async (page, palette) => {
      await page.keyboard.press("Control+K");
      await step(palette, "Запустить агента", "Лид");
      await expect(page).toHaveURL(/[?&]tab=agents(?:&|$)/);
      await reached(page, "agents");
      await projectTab(page, "Обзор").click();
      await expect(page).not.toHaveURL(/[?&]tab=/);
    },
    choose: async (palette) => {
      await palette.getByRole("combobox").fill("Лид");
      await pick(palette, "Лид");
    },
    to: { project: fixture.reverie, tab: "agents" },
  },
  {
    // An agent whose tab has ended starts again in it (review B40).
    name: "«Запустить агента» on an agent that has stopped (review B40)",
    core: "run",
    project: fixture.reverie,
    tab: "overview",
    agents: "hold",
    choose: (palette) => step(palette, "Запустить агента", "Ревьюер"),
    after: async (page) => {
      const card = page.locator(".project-terminals .stopped-role");
      const start = card.getByRole("button", {
        name: "Перезапустить с новой сессией",
        exact: true,
      });
      await expect(start).toBeFocused();
      await expect(
        card.getByText("Аккаунт может быть платным.", { exact: true }),
      ).toBeVisible();
      expect(
        await page.evaluate(() => window.adePaletteRun.agents),
      ).toHaveLength(0);
    },
    afterLanding: async (page) => {
      await page.keyboard.press("Enter");
      await reached(page, "agents");
      expect(
        await page.evaluate(() => window.adePaletteRun.agents[0]?.op),
      ).toBe("agent.relaunch");
    },
    to: { project: fixture.reverie, tab: "terminals" },
  },
];

const granit = "demo-granit";

/** A message outside a task that «Недавние» keeps, from `roleId`. */
const keptMail = (projectId: string, roleId: string | null) => ({
  id: "mail.open",
  target: {
    kind: "mail",
    projectId,
    mailId: "01a254bc-f780-7006-8001-b22000000301",
  },
  at: Date.parse("2026-12-18T02:00:00.000Z"),
  item: {
    kind: "mail",
    projectId,
    id: "01a254bc-f780-7006-8001-b22000000301",
    title: "Стенд обновлён",
    detail: "Лид",
    state: "note",
    taskId: null,
    taskKey: null,
    roleId,
  },
});

/** The kept message's own view, then its way on named `button`. */
async function followMail(palette: Locator, page: Page, button: string) {
  await palette.getByRole("combobox").fill("Стенд обновлён");
  await pick(palette, "Стенд обновлён");
  const view = page.locator("dialog.found-mail");
  await expect(view).toBeVisible();
  await view.getByRole("button", { name: button, exact: true }).click();
  await expect(view).toBeHidden();
}

for (const locale of ["ru", "en"] as const)
  for (const width of [390, 1200])
    test(`@webkit memory search and role settings at ${width}px in ${locale}`, async ({
      page,
    }, info) => {
      const russian = locale === "ru";
      const name = russian
        ? "Память после длинного разговора"
        : "Memory after a long conversation";
      await page.setViewportSize({ width, height: width === 390 ? 844 : 900 });
      await page.addInitScript((language) => {
        localStorage.setItem("ade.ui.language.v1", language);
      }, locale);
      await addControlCore(page, {
        available: true,
        approvals: [],
        sessions: [],
        consents: [],
      });
      await page.goto(`/?project=${singleId}&tab=settings`);
      const palette = page.getByRole("dialog", { name: words[locale].palette });
      await page.keyboard.press("Control+K");
      await palette
        .getByRole("combobox")
        .fill(russian ? "пересказ" : "summary");
      const result = palette.getByRole("option", { name, exact: true });
      await expect(result).toBeVisible();
      await page.evaluate(() => document.fonts.ready);
      await shot(page, {
        path: info.outputPath(`ade-1058-search-${locale}-${width}.png`),
        animations: "disabled",
      });
      await result.click();
      await pick(palette, name, "Сайт");

      const form = page.getByRole("form", { name, exact: true });
      await expect(form).toBeVisible();
      await expect(
        form.getByText(
          russian
            ? "Когда разговор с агентом становится слишком длинным, программа сжимает его в краткий пересказ, и часть договорённостей может потеряться. Если память включена, после пересказа adehq передаёт Claude Code выдержки из выбранных файлов, чтобы агент вспомнил правила и то, на чём остановился."
            : "When a conversation gets too long, the program shortens it to a summary, and some of what was agreed can be lost. If memory is on, adehq gives Claude Code excerpts from the selected files after the summary to help the agent remember the rules and where it left off.",
          { exact: true },
        ),
      ).toBeVisible();
      await form
        .getByRole("checkbox", {
          name: russian
            ? "Возвращать файлы после пересказа"
            : "Bring files back after a summary",
        })
        .check();
      await expect(
        form.getByRole("textbox", {
          name: russian
            ? "Где остановился: текущие дела"
            : "Where the agent left off: current work",
        }),
      ).toHaveAccessibleDescription(
        russian
          ? "Файл, куда агент записывает, что сделано и что дальше"
          : "The file where the agent records what it has done and what to do next",
      );
      await expect(
        form.getByRole("textbox", {
          name: russian ? "Ваши замечания" : "Your feedback",
        }),
      ).toHaveAccessibleDescription(
        russian
          ? "Файл, куда агент записывает ошибки, на которые вы указали, чтобы их не повторять"
          : "The file where the agent records mistakes you pointed out so it can avoid repeating them",
      );
      await shot(page, {
        path: info.outputPath(`ade-1058-role-${locale}-${width}.png`),
        animations: "disabled",
      });
    });

const taskArrivals: Arrival[] = [
  {
    name: "a found task (review B36)",
    core: "demo",
    project: granit,
    tab: "overview",
    kept: [
      {
        id: "task.open",
        target: { kind: "task", projectId: granit, taskId: "F-92" },
        at: Date.parse("2026-12-18T02:00:00.000Z"),
        item: {
          kind: "task",
          projectId: granit,
          id: "F-92",
          title: "Пагинация курсором в /v2/orders",
          detail: "F-92",
          state: "open",
          taskId: null,
          taskKey: "F-92",
          roleId: null,
        },
      },
    ],
    choose: async (palette) => {
      await palette.getByRole("combobox").fill("Пагинация курсором");
      await pick(palette, "Пагинация курсором в /v2/orders");
    },
    to: { project: granit, tab: "tasks" },
    focus: "[data-view-title]",
  },
  {
    // The message opens in its task's thread.
    name: "a found message in its task's thread (review B36)",
    core: "demo",
    project: granit,
    tab: "overview",
    kept: [
      {
        id: "mail.open",
        target: { kind: "mail", projectId: granit, mailId: "granit-m3" },
        at: Date.parse("2026-12-18T02:00:00.000Z"),
        item: {
          kind: "mail",
          projectId: granit,
          id: "granit-m3",
          title: "Пустой список значит «любой адрес»",
          detail: null,
          state: "note",
          taskId: null,
          taskKey: "F-91",
          roleId: null,
        },
      },
    ],
    choose: async (palette) => {
      await palette.getByRole("combobox").fill("Пустой список");
      await pick(palette, "Пустой список значит «любой адрес»");
    },
    to: { project: granit, tab: "tasks" },
    focus: '[data-message="granit-m3"]',
  },
  {
    // A message outside a task shows on its own; its agent's row on
    // «Агенты» takes the focus (review B40).
    name: "«Открыть агента» from a found message outside a task (review B40)",
    core: "run",
    project: fixture.reverie,
    tab: "overview",
    agents: "hold",
    kept: [keptMail(fixture.reverie, "01a254bc-f780-7003-8001-b22000000202")],
    choose: (palette, page) => followMail(palette, page, "Открыть агента"),
    to: { project: fixture.reverie, tab: "agents" },
    focus: '[data-role-key="lead"] .agent-row-actions button',
  },
  {
    // Its project opens as it was left, as a plain opening does (review
    // B40).
    name: "«Открыть проект» from a found message outside a task (ordinary)",
    core: "run",
    project: fixture.atlas,
    tab: "overview",
    kept: [keptMail(fixture.atlas, null)],
    before: atlasLeftScrolled,
    choose: (palette, page) => followMail(palette, page, "Открыть проект"),
    to: { project: fixture.atlas, tab: "overview" },
    focus: "#project-title",
    ordinary: true,
  },
];

// Reviews B30 to B40, ADE-281: every palette action that takes the owner to
// another tab or to another project's tab, each chosen from a control in the
// middle of a tab scrolled below its tab bar. The focus ends inside the
// destination panel, on the action's own control when it has one, and
// nothing scrolls: the page and the tab bar stay where they were, or, in
// another project, where that project was left. A request the action
// started keeps this however long its reply takes, and a reply that comes
// after the owner moved on opens nothing. Only a refusal moves the page, as
// far as it takes to show it. Ordinary navigation keeps the app's own focus.
for (const width of [390, 800]) {
  test.describe(`a palette action that opens another tab at ${width}px (reviews B30 to B40)`, () => {
    test.use({ locale: "ru-RU", viewport: { width, height: 700 } });

    for (const row of [...terminalArrivals, ...roleArrivals, ...taskArrivals])
      test(row.name, async ({ page }, info) => {
        const at = "2026-12-18T02:00:00.000Z";
        // What «Недавние» keeps: found tasks and messages.
        if (row.kept)
          await page.addInitScript(
            (kept) =>
              localStorage.setItem(
                "ade.ui.palette.recent.v1",
                JSON.stringify(kept),
              ),
            row.kept,
          );
        if (row.core === "run") {
          const reverie = runProject(fixture.reverie, "reverie", "Reverie", at);
          const atlas = runProject(fixture.atlas, "atlas", "Atlas", at);
          const team = row.agents ? reverieRoles(reverie, at) : undefined;
          await addCoreBridge(page, runBridge, {
            locale: "ru",
            at,
            projects: [reverie, atlas],
            bindings: {
              [reverie.id]: runBinding(
                reverie,
                "Dev server",
                at,
                row.firstUse !== true,
              ),
            },
            terminals: [endedShell(reverie, at), ...(team ? [team.tab] : [])],
            holdStarts: true,
            created: openedShell(reverie, at),
            ...(team ? { roles: team.roles, agentStarts: row.agents } : {}),
            ...(row.ownerPages ? { ownerPages: true } : {}),
          });
        } else if (row.core === "control") {
          await addControlCore(page, {
            available: true,
            approvals: [],
            sessions: [],
            consents: [],
          });
        }
        await page.goto(
          `/?project=${row.project}${row.tab === "overview" ? "" : `&tab=${row.tab}`}`,
        );
        const shown = page.locator(
          ".project-page .project-panel:not([hidden])",
        );
        await expect(shown).toBeVisible();
        // Room above and below every tab's content, and no scroll anchoring
        // by the browser: what moves is what the app scrolls.
        await page.addStyleTag({
          content: `
            .project-panel { padding-block: 150vh 300vh; }
            * { overflow-anchor: none; }
          `,
        });
        await markScroller(page);
        const palette = page.getByRole("dialog", { name: words.ru.palette });
        const kept = (await row.before?.(page, palette)) ?? undefined;
        await placeOrigin(page);
        const before = await layout(page);
        expect(before.scroll).toBeGreaterThan(0);

        const observeModelStep =
          width === 390 && row.name === "«Сменить модель…» (review B40)";
        const recorder = observeModelStep
          ? await recordModelStep(page).catch(() => null)
          : null;
        let failed = false;
        try {
          await page.keyboard.press("Control+K");
          await expect(palette.getByRole("combobox")).toBeFocused();
          await row.choose(palette, page);
          await expect(palette).toBeHidden();
          const moved = row.keepAfterChoose ? await layout(page) : undefined;
          // Where the browser left the focus after the owner's own click.
          if (row.keepAfterChoose)
            await page.evaluate(() =>
              (document.activeElement ?? document.body).setAttribute(
                "data-focus-kept",
                "",
              ),
            );
          await row.after?.(page);
          await expect(page).toHaveURL(
            new RegExp(`[?&]project=${row.to.project}(?:&|$)`),
          );
          if (row.to.tab === "overview")
            await expect(page).not.toHaveURL(/[?&]tab=/);
          else
            await expect(page).toHaveURL(
              new RegExp(`[?&]tab=${row.to.tab}(?:&|$)`),
            );
          if (row.keepAfterChoose) {
            await frames(page);
            expect(await layout(page)).toEqual(moved);
            expect(
              await page.evaluate(() =>
                (document.activeElement ?? document.body).hasAttribute(
                  "data-focus-kept",
                ),
              ),
            ).toBe(true);
            return;
          }
          const focus = row.focus ?? null;
          const anywhere = row.ordinary === true;
          await expect.poll(() => landed(page, focus, anywhere)).toBe(true);
          await frames(page);
          if (row.refused)
            await movedForRefusal(
              page,
              page.getByRole("button", { name: row.refused, exact: true }),
              kept ?? before,
            );
          else if (
            width === 390 &&
            (row.tab === "terminals") !== (row.to.tab === "terminals")
          ) {
            const originLayout = kept ?? before;
            const actual = await layout(page);
            expect(actual.scroll).toEqual(originLayout.scroll);
            expect(actual.page).toEqual(originLayout.page);
            expect(actual.bar).toMatchObject({
              x: originLayout.bar?.x,
              width: originLayout.bar?.width,
              height: originLayout.bar?.height,
            });
            expect(await landed(page, focus, anywhere)).toBe(true);
            await row.afterLanding?.(page);
            const expected = await layoutAtAddress(
              page,
              page.url(),
              originLayout,
            );
            expect(actual).toEqual(expected);
            return;
          } else expect(await layout(page)).toEqual(kept ?? before);
          expect(await landed(page, focus, anywhere)).toBe(true);
          await row.afterLanding?.(page);
        } catch (error) {
          failed = true;
          throw error;
        } finally {
          if (observeModelStep) {
            // A closed page, expired test or failed artifact write must preserve
            // the exercise's original result.
            const evidence = await recorder
              ?.evaluate((stop, collect) => stop(collect), failed)
              .catch(() => null);
            await recorder?.dispose().catch(() => {});
            if (failed) {
              try {
                await writeFile(
                  info.outputPath("ade-397-model-step.json"),
                  JSON.stringify(
                    {
                      evidence: evidence ?? null,
                      unavailable: evidence ? null : recorder ? "read" : "arm",
                    },
                    null,
                    2,
                  ),
                );
              } catch {
                // Diagnostic only.
              }
            }
          }
        }
      });
  });
}

const raceAt = "2026-12-18T02:00:00.000Z";
const raceProject = runProject(fixture.reverie, "reverie", "Reverie", raceAt);
const raceShell = endedShell(raceProject, raceAt);
const runTerminal = {
  ...openedShell(raceProject, raceAt),
  title: "Dev server",
  state: "exited" as const,
  exit: raceShell.exit,
};
const raceBinding = runBinding(raceProject, "Dev server", raceAt, true);
const raceBridge = {
  locale: "ru" as const,
  at: raceAt,
  projects: [raceProject],
  bindings: {
    [raceProject.id]: raceBinding,
  },
  terminals: [raceShell],
  holdStarts: true,
  runTerminal,
};
const racePalette = (page: Page) =>
  page.getByRole("dialog", { name: words.ru.palette });

test("a palette sandbox action returns to its button at 390px (review B1)", async ({
  page,
}) => {
  await page.setViewportSize({ width: 390, height: 700 });
  await addCoreBridge(page, runBridge, { ...raceBridge, sandbox: true });
  await ready(page);
  const sandbox = page.locator('[data-action="project.sandbox"]');
  await expect(sandbox).toBeVisible();
  await page.locator(`.rail [data-project-id="${raceProject.id}"]`).click();
  await expect(page).toHaveURL(
    new RegExp(`[?&]project=${raceProject.id}(?:&|$)`),
  );
  await expect(sandbox).toBeHidden();

  await page.keyboard.press("Control+K");
  const palette = racePalette(page);
  await palette.getByRole("combobox").fill("Создать песочницу");
  await pick(palette, "Создать песочницу");
  await expect(palette).toBeHidden();
  await expect(page).not.toHaveURL(/[?&]project=/);
  await expect(sandbox).toBeFocused();
  await frames(page);
  await expect(sandbox).toBeFocused();
});

test("wizard to an explicit tab keeps the Projects rail scrolled (B39)", async ({
  page,
}, info) => {
  await page.setViewportSize({ width: 1440, height: 700 });
  await ready(page, "/?new=name");
  await expect(page.locator("#wizard-title")).toBeVisible();
  const scrollRoom = await page.addStyleTag({
    content: ".rail { padding-block-end: 150vh; overflow-anchor: none; }",
  });
  const rail = page.locator(".rail");
  const before = await rail.evaluate((element) => {
    element.scrollTop = element.scrollHeight;
    return element.scrollTop;
  });
  expect(before).toBeGreaterThan(0);

  await page.keyboard.press("Control+K");
  const palette = racePalette(page);
  const field = palette.getByRole("combobox");
  await field.fill("лот");
  await expect(
    palette.getByRole("option", { name: project, exact: true }),
  ).toHaveAttribute("aria-selected", "true");
  await field.press("ArrowRight");
  await expect(palette.locator(".palette-crumb")).toHaveText(`${project} ›`);
  await field.fill("Код");
  await pick(palette, "Код");
  await expect(page.locator("#wizard-title")).toBeHidden();
  await expect(page).toHaveURL(/[?&]tab=code(?:&|$)/);
  await expect.poll(() => landed(page, null, false)).toBe(true);
  await frames(page);
  expect(await rail.evaluate((element) => element.scrollTop)).toBe(before);
  await scrollRoom.evaluate((style) => {
    style.parentNode?.removeChild(style);
  });
  for (const width of [1440, 1200, 1024]) {
    await page.setViewportSize({ width, height: 700 });
    await expectWindow(page, width);
    await shot(page, { path: info.outputPath(`wizard-to-code-${width}.png`) });
  }
});

// ADE-479: search over a section's list is one step of the history.
for (const width of [390, 1440])
  for (const tab of [null, "Код"])
    test(`one Back returns from ${tab ? "a project's tab" : "a project"} found by search to the list, ${String(width)}`, async ({
      page,
    }) => {
      await page.setViewportSize({ width, height: 700 });
      await ready(page, "/?section=agents");
      await expect(page.locator(".global-roster a.agent-row")).not.toHaveCount(
        0,
      );
      await expect(page.locator(".global-roster-reading")).toHaveCount(0);
      const room = ".global-roster { padding-block-end: 150vh; }";
      await page.addStyleTag({ content: room });
      const scrolled = () =>
        page.evaluate(() =>
          Math.max(
            document.getElementById("main")?.scrollTop ?? 0,
            document.scrollingElement?.scrollTop ?? 0,
          ),
        );
      await page.locator("#main").evaluate((main) => {
        const own = getComputedStyle(main).overflowY === "auto";
        (own ? main : document.scrollingElement!).scrollTop = 240;
      });
      const top = await scrolled();
      expect(top).toBe(240);
      const from = page.url();
      const length = await page.evaluate(() => history.length);

      await page.keyboard.press("Control+K");
      const palette = racePalette(page);
      const field = palette.getByRole("combobox");
      await field.fill("лот");
      const found = palette
        .getByRole("group", { name: words.ru.projects, exact: true })
        .getByRole("option", { name: project });
      await expect(found).toHaveAttribute("aria-selected", "true");
      if (tab) {
        await field.press("ArrowRight");
        await expect(palette.locator(".palette-crumb")).toHaveText(
          `${project} ›`,
        );
        await field.fill(tab);
        await pick(palette, tab);
      } else await field.press("Enter");
      await expect(page).toHaveURL(/[?&]project=demo-lotos(?:&|$)/);
      await expect(page).not.toHaveURL(/[?&]section=/);
      if (tab) await expect(page).toHaveURL(/[?&]tab=code(?:&|$)/);
      await expect(page.locator(".project-page")).toBeVisible();
      expect(await page.evaluate(() => history.length)).toBe(length + 1);
      const opened = page.url();

      await page.goBack();
      await expect(page.locator(".global-roster")).toBeVisible();
      expect(page.url()).toBe(from);
      await expect.poll(scrolled).toBe(top);
      await page.goForward();
      await expect(page.locator(".project-page")).toBeVisible();
      expect(page.url()).toBe(opened);
      expect(await page.evaluate(() => history.length)).toBe(length + 1);
    });

test("Back and Forward cancel the navigation of a held Run reply (B38)", async ({
  page,
}) => {
  await addCoreBridge(page, runBridge, raceBridge);
  await ready(page);
  await page
    .locator(".rail .project-item")
    .filter({ hasText: "Reverie" })
    .click();
  const here = new RegExp(`[?&]project=${raceProject.id}(?:&|$)`);
  await expect(page).toHaveURL(here);
  await page.keyboard.press("Control+K");
  await heldRun(racePalette(page), page);

  await page.goBack();
  await expect(page).not.toHaveURL(here);
  await page.goForward();
  await expect(page).toHaveURL(here);
  await expect(projectTab(page, "Обзор")).toHaveAttribute(
    "aria-selected",
    "true",
  );
  await answerStart(page);
  await frames(page);
  await expect(projectTab(page, "Обзор")).toHaveAttribute(
    "aria-selected",
    "true",
  );
});

for (const activate of ["click", "Home"] as const) {
  test(`${activate} on the selected terminal lets the held Run reply open its tab (B43)`, async ({
    page,
  }) => {
    await addCoreBridge(page, runBridge, raceBridge);
    await ready(page, `/?project=${raceProject.id}&tab=terminals`);
    const current = page.locator(
      `.project-terminals [role="tab"][data-terminal="${raceShell.id}"]`,
    );
    await expect(current).toHaveAttribute("aria-selected", "true");
    await page.keyboard.press("Control+K");
    await heldRun(racePalette(page), page);

    if (activate === "click") await current.click();
    else await current.press("Home");
    await expect(current).toHaveAttribute("aria-selected", "true");
    await answerStart(page);
    await expect(
      page.locator(
        `.project-terminals [role="tab"][data-terminal="${runTerminal.id}"]`,
      ),
    ).toHaveAttribute("aria-selected", "true");
  });
}

test("refusal from an Agents sub-tab leaves focus on the Roles heading (B46)", async ({
  page,
}, info) => {
  await page.setViewportSize({ width: 390, height: 700 });
  const team = reverieRoles(raceProject, raceAt);
  await addCoreBridge(page, runBridge, {
    ...raceBridge,
    roles: team.roles,
    terminals: [...raceBridge.terminals, team.tab],
    agentStarts: "no_account",
    ownerPages: true,
  });
  await ready(page, `/?project=${raceProject.id}&tab=agents&team=status`);
  // The fixture has no project.ci reply, so Status offers its Retry control.
  const source = page.locator(
    '[role="tabpanel"][id$="-panel-agents"] .owner-pages [role="alert"] button',
  );
  await expect(source).toBeVisible();
  await source.focus();
  await page.keyboard.press("Control+K");
  await step(racePalette(page), "Запустить агента", "Лид");
  await reached(page, "agents");
  await expect(page).not.toHaveURL(/[?&]team=/);
  await expect(page.locator(".owner-pages-roster [role=alert]")).toBeVisible();
  await expect(
    page.locator(".owner-pages-roster .team-section-head [data-view-title]"),
  ).toBeFocused();
  await shot(page, { path: info.outputPath("refused-role-390.png") });
});

for (const interrupted of [false, true]) {
  test(
    interrupted
      ? "palette Start from Overview drops the pending press when the person presses a key"
      : "palette Start from Overview waits for the shown account and starts once",
    async ({ page }) => {
      const role = {
        ...controlRoles.find(({ id }) => id === leadRole)!,
        model: "claude-opus-5-5",
      };
      const account = {
        ...accounts.find(({ id }) => id === mainAccount)!,
        overage: "none" as const,
      };
      await page.setViewportSize({ width: 1024, height: 700 });
      await page.addInitScript(() =>
        localStorage.setItem("ade.ui.language.v1", "ru"),
      );
      await addLateAnswers(page, "account.plan.preview");
      await addControlCore(page, {
        available: true,
        approvals: [],
        sessions: [],
        consents: [],
        accounts: [account],
        roles: [role],
        terminals: [],
        launches: ["no_account"],
        planPreviews: {
          [role.id]: {
            outcome: null,
            active: null,
            next: {
              account_id: account.id,
              client: role.client,
              model: role.model,
              transition: "start",
            },
            reason: null,
            retry_at: null,
            limits: [],
            auto_move: false,
            skipped: [],
          },
        },
      });
      await ready(page, `/?project=${teamId}`);
      await expect(projectTab(page, "Обзор")).toHaveAttribute(
        "aria-selected",
        "true",
      );

      await page.keyboard.press("Control+K");
      const palette = racePalette(page);
      await step(palette, ru.actions.labels.roleStart, role.title);
      await expect(palette).toBeHidden();
      const row = page.locator(
        `.agent-row-waiting[data-role-key="${role.key}"]`,
      );
      const start = row.getByRole("button", {
        name: ru.team.roster.live.start(role.title),
        exact: true,
      });
      await expect(start).toBeVisible();
      await expect(start).toHaveAttribute("aria-busy", "true");
      await answerIsLate(page);
      const starts = async () =>
        (await controlRequests(page)).filter(({ op }) => op === "agent.start");
      expect(await starts()).toEqual([]);

      if (interrupted) {
        await frames(page);
        expect
          .soft(
            await start.evaluate(
              (element) => element === document.activeElement,
            ),
            "the pending palette press has not fallen back to focusing the row",
          )
          .toBe(false);
        await page.keyboard.press("Shift");
      }

      await releaseAnswers(page);
      await expect(row).toContainText(
        ru.core.launchAccount.newByPlan(account.label),
      );
      if (interrupted) {
        await expect(start).toBeEnabled();
        await frames(page);
        expect(await starts()).toEqual([]);
      } else {
        await expect.poll(starts).toMatchObject([
          {
            op: "agent.start",
            args: { role: { key: role.key }, expect_account_id: account.id },
          },
        ]);
        await frames(page);
        expect(await starts()).toHaveLength(1);
      }
    },
  );
}

for (const heldPreview of [false, true]) {
  test(
    heldPreview
      ? "palette Start from Overview accepts an Enter tap after a delayed account name"
      : "palette Start from Overview accepts an Enter tap with a fast account answer",
    async ({ page }) => {
      const role = {
        ...controlRoles.find(({ id }) => id === leadRole)!,
        model: "claude-opus-5-5",
      };
      const account = {
        ...accounts.find(({ id }) => id === mainAccount)!,
        overage: "none" as const,
      };
      await page.clock.install();
      await page.setViewportSize({ width: 1024, height: 700 });
      await page.addInitScript(() =>
        localStorage.setItem("ade.ui.language.v1", "ru"),
      );
      if (heldPreview) await addLateAnswers(page, "account.plan.preview");
      await addControlCore(page, {
        available: true,
        approvals: [],
        sessions: [],
        consents: [],
        accounts: [account],
        roles: [role],
        terminals: [],
        launches: ["no_account"],
        planPreviews: {
          [role.id]: {
            outcome: null,
            active: null,
            next: {
              account_id: account.id,
              client: role.client,
              model: role.model,
              transition: "start",
            },
            reason: null,
            retry_at: null,
            limits: [],
            auto_move: false,
            skipped: [],
          },
        },
      });
      await ready(page, `/?project=${teamId}`);
      await expect(projectTab(page, "Обзор")).toHaveAttribute(
        "aria-selected",
        "true",
      );

      await page.keyboard.press("Control+K");
      const palette = racePalette(page);
      const search = palette.getByRole("combobox");
      const label = ru.actions.labels.roleStart;
      const choices = palette.getByRole("option", { name: label, exact: true });
      await search.fill(label);
      await choices.click();
      await search.fill(role.title);
      await expect(choices.filter({ hasText: role.title })).toHaveAttribute(
        "aria-selected",
        "true",
      );

      const starts = async () =>
        (await controlRequests(page)).filter(({ op }) => op === "agent.start");
      const row = page.locator(
        `.agent-row-waiting[data-role-key="${role.key}"]`,
      );
      const start = row.getByRole("button", {
        name: ru.team.roster.live.start(role.title),
        exact: true,
      });
      expect(await starts()).toEqual([]);
      await page.clock.pauseAt(await page.evaluate(() => Date.now() + 1_000));
      await page.keyboard.down("Enter");
      await page.clock.runFor(64);
      await expect(palette).toBeHidden();
      await expect(start).toBeVisible();
      if (heldPreview) {
        await answerIsLate(page);
        await expect(start).toHaveAttribute("aria-busy", "true");
        await page.clock.runFor(64);
        await releaseAnswers(page);
      }
      await expect(row).toContainText(
        ru.core.launchAccount.newByPlan(account.label),
      );
      await page.clock.runFor(128);
      if (heldPreview) expect(await starts()).toEqual([]);
      await page.keyboard.up("Enter");
      await page.clock.runFor(64);

      await expect.poll(starts).toMatchObject([
        {
          op: "agent.start",
          args: { role: { key: role.key }, expect_account_id: account.id },
        },
      ]);
      await page.clock.runFor(64);
      expect(await starts()).toHaveLength(1);
    },
  );
}

test("a repeat of held palette Enter preserves the waiting Start button's focus", async ({
  page,
}) => {
  const role = {
    ...controlRoles.find(({ id }) => id === leadRole)!,
    model: "claude-opus-5-5",
  };
  const account = {
    ...accounts.find(({ id }) => id === mainAccount)!,
    overage: "none" as const,
  };
  await page.clock.install();
  await page.setViewportSize({ width: 1024, height: 700 });
  await page.addInitScript(() =>
    localStorage.setItem("ade.ui.language.v1", "ru"),
  );
  await addLateAnswers(page, "account.plan.preview");
  await addControlCore(page, {
    available: true,
    approvals: [],
    sessions: [],
    consents: [],
    accounts: [account],
    roles: [role],
    terminals: [],
    launches: ["no_account"],
    planPreviews: {
      [role.id]: {
        outcome: null,
        active: null,
        next: {
          account_id: account.id,
          client: role.client,
          model: role.model,
          transition: "start",
        },
        reason: null,
        retry_at: null,
        limits: [],
        auto_move: false,
        skipped: [],
      },
    },
  });
  await ready(page, `/?project=${teamId}`);
  await expect(projectTab(page, "Обзор")).toHaveAttribute(
    "aria-selected",
    "true",
  );
  await page.keyboard.press("Control+K");
  const palette = racePalette(page);
  const search = palette.getByRole("combobox");
  const label = ru.actions.labels.roleStart;
  const choices = palette.getByRole("option", { name: label, exact: true });
  await search.fill(label);
  await choices.click();
  await search.fill(role.title);
  await expect(choices.filter({ hasText: role.title })).toHaveAttribute(
    "aria-selected",
    "true",
  );

  const starts = async () =>
    (await controlRequests(page)).filter(({ op }) => op === "agent.start");
  const row = page.locator(`.agent-row-waiting[data-role-key="${role.key}"]`);
  const start = row.getByRole("button", {
    name: ru.team.roster.live.start(role.title),
    exact: true,
  });
  await page.clock.pauseAt(await page.evaluate(() => Date.now() + 1_000));
  await page.keyboard.down("Enter");
  await page.clock.runFor(64);
  await expect(palette).toBeHidden();
  await expect(start).toBeVisible();
  await answerIsLate(page);
  await expect(start).toHaveAttribute("aria-busy", "true");
  await page.clock.runFor(64);
  await releaseAnswers(page);
  await expect(row).toContainText(
    ru.core.launchAccount.newByPlan(account.label),
  );
  await expect(start).toBeEnabled();
  await page.clock.runFor(16);
  expect(await starts()).toEqual([]);

  const timing = await start.evaluateHandle((button) => {
    const state = {
      frame: 0,
      firstRepeatPrevented: false,
      keydowns: [] as { frame: number; repeat: boolean; focus: boolean }[],
    };
    const count = () => {
      state.frame++;
      if (state.frame < 3) requestAnimationFrame(count);
    };
    requestAnimationFrame(count);
    window.addEventListener(
      "keydown",
      (event) => {
        if (event.key !== "Enter") return;
        if (state.keydowns.length === 0)
          state.firstRepeatPrevented = event.defaultPrevented;
        state.keydowns.push({
          frame: state.frame,
          repeat: event.repeat,
          focus: document.activeElement === button,
        });
      },
      true,
    );
    return state;
  });
  // The first repeat makes this a hold. The next frame opens the row and
  // schedules the focus. Run the first of its two frames before repeating again.
  await page.keyboard.down("Enter");
  expect(
    await timing.evaluate(({ firstRepeatPrevented }) => firstRepeatPrevented),
  ).toBe(true);
  await page.clock.runFor(16);
  expect(await timing.evaluate(({ frame }) => frame)).toBe(1);
  await page.clock.runFor(16);
  await expect(start).toBeVisible();
  await page.keyboard.down("Enter");
  expect(await timing.evaluate(({ keydowns }) => keydowns)).toEqual([
    { frame: 0, repeat: true, focus: false },
    { frame: 2, repeat: true, focus: false },
  ]);
  await page.clock.runFor(16);
  expect(await timing.evaluate(({ frame }) => frame)).toBe(3);
  expect(await starts()).toEqual([]);
  await expect(start).toBeFocused();
  await timing.dispose();

  await page.keyboard.up("Enter");
  expect(await starts()).toEqual([]);
  await page.keyboard.press("Enter");
  await expect.poll(starts).toMatchObject([
    {
      op: "agent.start",
      args: { role: { key: role.key }, expect_account_id: account.id },
    },
  ]);
  await page.clock.runFor(64);
  expect(await starts()).toHaveLength(1);
});

const threadTaskId = "01a254bc-f780-7004-8001-b22000000001";
const threadAssignmentId = "01a254bc-f780-7006-8001-b22000000001";
const threadHolder = { kind: "cli", session: "thread-worker" } as const;
const threadTask: Common_TaskDetail = {
  id: threadTaskId,
  project_id: raceProject.id,
  key: "REV-1",
  title: "Проверить новый экран",
  kind: "implementation",
  state: "open",
  step: "worker",
  status: "working",
  holder: {
    holder: threadHolder,
    purpose: "work",
    assignment_id: threadAssignmentId,
  },
  parent_id: null,
  worktree_id: null,
  branch: null,
  head: null,
  report_id: null,
  stacked_on: null,
  review: null,
  ci: "none",
  outcome: null,
  created_at: raceAt,
  updated_at: raceAt,
  body: "Сверить результат с макетом.",
  words: [],
  max_review_rounds: 2,
  created_by: { kind: "owner" },
  assignments: [
    {
      id: threadAssignmentId,
      task_id: threadTaskId,
      parent_id: null,
      holder: threadHolder,
      purpose: "work",
      attempt: 1,
      by: { kind: "owner" },
      note: null,
      subject: null,
      continues: null,
      same_maker_id: null,
      state: "open",
      end: null,
      worker_ended: null,
      generations: [],
      started_at: raceAt,
    },
  ],
  reviews: [],
  verifications: [],
  findings: [],
  same_maker: [],
  checks: [],
  merge: null,
  close: null,
  earlier_closes: [],
};
const threadMessage: Common_TaskMail = {
  id: "01a254bc-f780-7005-8001-b22000000001",
  project_id: raceProject.id,
  task_id: threadTask.id,
  origin: { installation_id: "01a254bc-f780-7000-8000-b22000000000" },
  from: threadHolder,
  to: { kind: "owner" },
  kind: "note",
  notice: null,
  text: "Сообщение из поиска",
  reply_to: null,
  sent_at: raceAt,
  delivery: {
    state: "delivered",
    reach: "owner",
    deliveries: 1,
    delivered_at: raceAt,
    acked_at: null,
    nudge: null,
    failed: null,
  },
};
const threadHit: Search_hit = {
  kind: "mail",
  project_id: raceProject.id,
  id: threadMessage.id,
  title: threadMessage.text,
  detail: null,
  state: "note",
  task_id: threadTask.id,
  task_key: threadTask.key,
  role_id: null,
  matched: "body",
  at: raceAt,
};

for (const scenario of ["refusal", "expiry", "focus moved"] as const) {
  test(`a found message leaves focus and scroll alone after ${scenario} (B41)`, async ({
    page,
  }) => {
    if (scenario === "expiry") await page.clock.install();
    await addCoreBridge(page, runBridge, {
      ...raceBridge,
      thread: { task: threadTask, message: threadMessage, hit: threadHit },
    });
    await ready(page, `/?project=${raceProject.id}`);
    await page.addStyleTag({
      content: `
        .task-detail { min-block-size: 300vh; }
        .task-messages { margin-block-start: 150vh; }
        * { overflow-anchor: none; }
      `,
    });
    await page.keyboard.press("Control+K");
    const palette = racePalette(page);
    await palette.getByRole("combobox").fill(threadMessage.text);
    await pick(palette, threadMessage.text);
    const title = page.locator(".task-detail [data-view-title]");
    await expect(title).toBeFocused();
    await expect
      .poll(() => page.evaluate(() => window.adePaletteRun.threadReads))
      .toBe(1);
    await markScroller(page);
    const back = page.locator(".task-detail .team-back");
    if (scenario === "focus moved") {
      await page.keyboard.press("Shift+Tab");
      await expect(back).toBeFocused();
    }
    const focused = scenario === "focus moved" ? back : title;
    const before = await layout(page);
    if (scenario === "refusal") {
      await page.evaluate(() => window.adePaletteRun.answerThread(true));
      // The Messages part mounts once the task detail read finishes.
      await expect(page.locator(".task-detail .task-messages")).toBeVisible();
      await expect(focused).toBeFocused();
      // A later mail event refreshes the thread after the failed read.
      await page.evaluate(() => window.adePaletteRun.updateThread());
    } else {
      if (scenario === "expiry") await page.clock.fastForward(16_000);
      await page.evaluate(() => window.adePaletteRun.answerThread());
    }
    await expect(
      page.locator(`[data-message="${threadMessage.id}"]`),
    ).toBeVisible();
    await frames(page);
    await expect(focused).toBeFocused();
    expect(await layout(page)).toEqual(before);
  });
}

test("phone revocation disconnects the waiting arrival observer in the same document (B44)", async ({
  page,
}) => {
  // The browser suite serves the desktop bundle. Build the real phone entry
  // here so the test exercises its disposer with a fake transport.
  const { build } = await import("vite");
  const result = await build({
    configFile: fileURLToPath(new URL("../vite.config.ts", import.meta.url)),
    mode: "phone-app",
    logLevel: "silent",
    build: { write: false },
  });
  for (const bundle of Array.isArray(result) ? result : [result]) {
    if (!("output" in bundle)) throw new Error("No phone bundle");
    for (const asset of bundle.output) {
      const body = asset.type === "chunk" ? asset.code : asset.source;
      await page.route(`**/palette-phone-assets/${asset.fileName}`, (route) =>
        route.fulfill({
          contentType: asset.fileName.endsWith(".css")
            ? "text/css"
            : "text/javascript",
          body: typeof body === "string" ? body : Buffer.from(body),
        }),
      );
    }
  }
  await page.route("**/ade_phone.js", (route) =>
    route.fulfill({
      contentType: "text/javascript",
      body: `
        export default async function init() {}
        export const PhoneEndpoint = {
          bind: async () => ({
            connect: async () => window.adePaletteRun.phoneStream(),
            close() {},
          }),
        };
      `,
    }),
  );
  await page.route(/\/palette-phone(?:\?|$)/, (route) =>
    route.fulfill({
      contentType: "text/html",
      body: '<!doctype html><meta name="viewport" content="width=device-width,initial-scale=1"><link rel="stylesheet" href="/palette-phone-assets/app.css"><div id="app"></div>',
    }),
  );
  await addCoreBridge(page, runBridge, { ...raceBridge, phone: true });
  await page.addInitScript(() => {
    const NativeObserver = window.MutationObserver;
    const watching = new Set<MutationObserver>();
    const size = () =>
      document.documentElement.setAttribute(
        "data-arrival-watches",
        String(watching.size),
      );
    window.MutationObserver = class extends NativeObserver {
      override observe(target: Node, options?: MutationObserverInit) {
        super.observe(target, options);
        if (
          target === document.body &&
          options?.attributeFilter?.includes("hidden")
        ) {
          watching.add(this);
          size();
        }
      }
      override disconnect() {
        super.disconnect();
        if (watching.delete(this)) size();
      }
    };
  });
  await page.setViewportSize({ width: 390, height: 700 });
  await page.goto(`/palette-phone?project=${raceProject.id}`);
  await page.evaluate(async (buildId) => {
    const entry = "/palette-phone-assets/app.js";
    const { mountPhoneApp } = (await import(
      entry
    )) as typeof import("../src/phone/app");
    type Session = Parameters<typeof mountPhoneApp>[1];
    const root = document.getElementById("app");
    if (!root) throw new Error("Missing phone root");
    const app = mountPhoneApp(root, {
      carrier: { close() {} } as Session["carrier"],
      welcome: { core: { build: buildId } } as Session["welcome"],
      core: { endpoint: "fixture", relay: "fixture" },
      key: new Uint8Array(32),
      revoked() {
        app.dispose();
        root.setAttribute("data-phone-revoked", "");
      },
    });
  }, FIXTURE_BUILD);
  await expect(page.locator("#project-title")).toHaveText("Reverie");
  // Keep the requested destination off screen until the core revokes.
  await page.addStyleTag({
    content: ".project-panel-code { display: none !important; }",
  });
  await page.getByRole("button", { name: words.ru.palette }).click();
  const palette = racePalette(page);
  await palette.getByRole("combobox").fill("Код");
  await pick(palette, "Код");
  await expect(page).toHaveURL(/[?&]tab=code(?:&|$)/);
  const documentRoot = page.locator("html");
  await expect(documentRoot).toHaveAttribute("data-arrival-watches", "1");
  await page.evaluate(() => window.adePaletteRun.revoke());
  await expect(page.locator("[data-phone-revoked]")).toBeAttached();
  await expect(page.locator(".project-page")).toHaveCount(0);
  expect(await documentRoot.getAttribute("data-arrival-watches")).toBe("0");
});

const placementSearch = {
  ru: {
    model: "Сменить модель…",
    reason: "adehq не ответил на поиск. Попробуйте ещё раз.",
  },
  en: {
    model: "Change model…",
    reason: "adehq did not answer the search. Try again.",
  },
};
const accountStepLabel = "Заменить агента, модель или аккаунт…";
const accountQuery = "Сменить аккаунт…";
const modelRoleChip = "Разработчик 2 · Платёжный шлюз";

function placementOption(palette: Locator, kind: string, name: string) {
  return palette
    .getByRole("option", { name, exact: true })
    .and(palette.locator(`[data-kind="${kind}"]`));
}

function searchRefusal(palette: Locator) {
  return palette.locator('[data-group="found"] [data-kind="note"]');
}

async function expectSearchRefusal(note: Locator, reason: string) {
  await expect(note).toBeVisible();
  await expect(note).toHaveAttribute("aria-disabled", "true");
  await expect(note.locator(".palette-reason")).toHaveText(reason);
}

// Tests arm this recorder on the actual model button, whose identity survives
// a reply and whose removal must be observable when the query changes.
function recordPlacementPress(model: Locator) {
  return model.evaluateHandle((original, accountLabel) => {
    const sheet = original.closest("dialog");
    if (!sheet) throw new Error("Missing palette");
    const selectors = {
      option: '[role="option"]',
      note: '[data-group="found"] [data-kind="note"]',
    };
    const ids = new WeakMap<Element | Event, number>();
    let nextId = 0;
    const id = (object: Element | Event) => {
      const known = ids.get(object);
      if (known !== undefined) return known;
      ids.set(object, ++nextId);
      return nextId;
    };
    const option = (element: Element | null) =>
      element && {
        id: id(element),
        label: element.getAttribute("aria-label"),
        kind: element.getAttribute("data-kind"),
        enabled: !element.matches(':disabled, [aria-disabled="true"]'),
        connected: element.isConnected,
      };
    const field = sheet.querySelector<HTMLInputElement>('[role="combobox"]');
    const state = () => ({
      search: sheet.open && !sheet.querySelector(".palette-crumb"),
      query: field?.value,
      refused: sheet.querySelector(selectors.note) !== null,
    });
    let leftSearch = false;
    let clearedRefusalAt: number | null = null;
    const observer = new MutationObserver(() => {
      const current = state();
      leftSearch ||= !current.search;
      if (current.query === accountLabel && !current.refused)
        clearedRefusalAt ??= performance.now();
    });
    observer.observe(sheet, {
      childList: true,
      subtree: true,
      attributes: true,
      attributeFilter: ["open"],
    });
    const events: {
      type: string;
      phase: "capture" | "bubble";
      id: number;
      at: number;
      point: { x: number; y: number };
      trusted: boolean;
      mouse: boolean;
      button: number;
      hit: number | null;
      option: ReturnType<typeof option>;
      state: ReturnType<typeof state>;
    }[] = [];
    const listeners = new AbortController();
    let overflow = false;
    for (const type of [
      "pointerdown",
      "mousedown",
      "pointerup",
      "mouseup",
      "pointercancel",
      "click",
    ] as const) {
      for (const phase of ["capture", "bubble"] as const) {
        document.addEventListener(
          type,
          (event) => {
            if (events.length >= 16) {
              overflow = true;
              return;
            }
            const hit = event.target instanceof Element ? event.target : null;
            events.push({
              type,
              phase,
              id: id(event),
              at: performance.now(),
              point: { x: event.clientX, y: event.clientY },
              trusted: event.isTrusted,
              mouse: !("pointerType" in event) || event.pointerType === "mouse",
              button: event.button,
              hit: hit && id(hit),
              option: option(hit?.closest(selectors.option) ?? null),
              state: state(),
            });
          },
          {
            capture: phase === "capture",
            passive: true,
            signal: listeners.signal,
          },
        );
      }
    }
    const box = (element: Element) => {
      const { x, y, width, height } = element.getBoundingClientRect();
      return { x, y, width, height };
    };
    const sample = (point?: { x: number; y: number }) => {
      const rect = box(original);
      const { x, y, width, height } = rect;
      const at = point ?? {
        x: Math.floor(x + width / 2),
        y: Math.floor(y + height / 2),
      };
      const hit = document.elementFromPoint(at.x, at.y);
      return {
        at: performance.now(),
        point: at,
        geometry: {
          sheet: box(sheet),
          original: option(original),
          rect: original.isConnected ? rect : null,
          hit: hit && id(hit),
          option: option(hit?.closest(selectors.option) ?? null),
          state: state(),
        },
      };
    };
    return {
      sample,
      async settled() {
        await Promise.all(
          sheet
            .getAnimations()
            .filter(
              (animation) =>
                animation instanceof CSSAnimation &&
                ["palette-up", "palette-in"].includes(
                  animation.animationName,
                ) &&
                Number.isFinite(animation.effect?.getComputedTiming().endTime),
            )
            .map((animation) => animation.finished),
        );
        const next = () =>
          new Promise<ReturnType<typeof sample>>((resolve) =>
            requestAnimationFrame(() => resolve(sample())),
          );
        const first = await next();
        return [first, await next()] as const;
      },
      read(stop: boolean) {
        if (stop) {
          observer.disconnect();
          listeners.abort();
        }
        return { events, overflow, leftSearch, clearedRefusalAt };
      },
    };
  }, accountQuery);
}

function capturedPress<T extends { type: string; phase: string; id: number }>(
  events: readonly T[],
) {
  const capture = events.filter(({ phase }) => phase === "capture");
  expect(new Set(capture.map(({ id }) => id)).size).toBe(capture.length);
  expect(events.map(({ type, phase, id }) => ({ type, phase, id }))).toEqual(
    capture.flatMap(({ type, id }) => [
      { type, id, phase: "capture" },
      { type, id, phase: "bubble" },
    ]),
  );
  expect(capture.map(({ type }) => type)).not.toContain("pointercancel");
  return capture;
}

test.describe("narrow B40 palette placement (ADE-399)", () => {
  test.use({ locale: "ru-RU", viewport: { width: 390, height: 700 } });

  for (const scenario of [
    "reply first",
    "press first",
    "changed target",
  ] as const) {
    test(scenario, async ({ page }, info) => {
      const { model, reason } = placementSearch.ru;
      const palette = racePalette(page);
      const field = palette.getByRole("combobox");
      const modelStep = placementOption(palette, "step", model);
      const accountStep = placementOption(palette, "step", accountStepLabel);
      const note = searchRefusal(palette);
      const changed = scenario === "changed target";
      const pressFirst = scenario === "press first";
      const snapshots: unknown[] = [];
      let stage = "origin";
      let recorder:
        Awaited<ReturnType<typeof recordPlacementPress>> | undefined;
      let mouseHeld = false;
      let failure: { error: unknown } | undefined;
      let addressOracle:
        | {
            actual: Awaited<ReturnType<typeof layout>>;
            before: Awaited<ReturnType<typeof layout>>;
            destination: string;
          }
        | undefined;

      try {
        await addControlCore(page, {
          available: true,
          approvals: [],
          sessions: [],
          consents: [],
          paletteSearchTexts: [model, accountQuery],
        });
        await page.goto(`/?project=${teamId}`);
        const origin = page.url();
        await expect(
          page.locator(".project-page .project-panel:not([hidden])"),
        ).toBeVisible();
        await page.addStyleTag({
          content: `
            .project-panel { padding-block: 150vh 300vh; }
            * { overflow-anchor: none; }
          `,
        });
        await markScroller(page);
        await placeOrigin(page);
        const before = await layout(page);
        expect(before.scroll).toBeGreaterThan(0);

        stage = "hold first search";
        await page.keyboard.press("Control+K");
        await expect(field).toBeFocused();
        expect(await page.evaluate(() => "__ADE_DESKTOP__" in window)).toBe(
          false,
        );
        await expect(palette).not.toHaveAttribute("data-phone", "");
        await field.fill(model);
        await expect(modelStep).toBeVisible();
        await expect(modelStep).toBeEnabled();
        await expect
          .poll(async () => (await controlPaletteSearch(page)).held)
          .toBe(true);
        const pending = await controlPaletteSearch(page);
        expect(pending.entries).toEqual([
          expect.objectContaining({ phase: "request", query: "first" }),
        ]);
        const first = pending.entries[0]!;
        await expect(note).toHaveCount(0);
        const releaseFirst = async () => {
          expect((await controlPaletteSearch(page, true)).released).toBe(true);
          await expectSearchRefusal(note, reason);
        };
        if (!pressFirst) await releaseFirst();

        stage = "settle and press";
        const press = await recordPlacementPress(modelStep);
        recorder = press;
        const [frame, start] = await press.evaluate((probe) => probe.settled());
        snapshots.push({ stage: "settled frames", frame, start });
        expect(start.geometry).toEqual(frame.geometry);
        const { point, geometry: initial } = start;
        expect(initial.original).toMatchObject({
          label: model,
          kind: "step",
          enabled: true,
          connected: true,
        });
        expect(initial.option).toEqual(initial.original);
        expect(initial.hit).not.toBeNull();
        expect(initial.state).toEqual({
          query: model,
          search: true,
          refused: !pressFirst,
        });
        await page.mouse.move(point.x, point.y);
        const beforeDown = await press.evaluate(
          (probe, point) => probe.sample(point),
          point,
        );
        snapshots.push({ stage: "before down", ...beforeDown });
        expect(beforeDown.geometry).toEqual(initial);
        const hitAt = ({ hit, option, state }: typeof initial) => ({
          point,
          hit,
          option,
          state,
          button: 0,
          trusted: true,
          mouse: true,
        });
        mouseHeld = true;
        await page.mouse.down();
        const held = await press.evaluate((probe) => probe.read(false));
        expect(held.overflow).toBe(false);
        const downs = capturedPress(held.events);
        expect(downs.map(({ type }) => type)).toEqual([
          "pointerdown",
          "mousedown",
        ]);
        for (const event of held.events)
          expect(event).toMatchObject(hitAt(initial));
        const downAt = held.events.at(-1)!.at;

        stage = "resolve search and release";
        if (pressFirst) {
          expect(await controlPaletteSearch(page)).toEqual(pending);
          await releaseFirst();
        } else if (changed) {
          await field.fill(accountQuery);
          await expect(modelStep).toHaveCount(0);
          await expect(accountStep).toBeEnabled();
          await expect(
            placementOption(palette, "action", "Добавить аккаунт…"),
          ).toBeEnabled();
          await expectSearchRefusal(note, reason);
        }
        await manyFrames(page, 2);
        const release = await press.evaluate(
          (probe, point) => probe.sample(point),
          point,
        );
        snapshots.push({ stage: "before up", ...release });
        await page.mouse.up();
        mouseHeld = false;
        await manyFrames(page, 2);
        const trace = await press.evaluate((probe) => probe.read(true));
        expect(trace.overflow).toBe(false);
        const captures = capturedPress(trace.events);
        expect(captures.slice(0, 4).map(({ type }) => type)).toEqual([
          "pointerdown",
          "mousedown",
          "pointerup",
          "mouseup",
        ]);
        const afterDown = trace.events.slice(held.events.length);
        for (const event of afterDown.filter(
          ({ type }) => type === "pointerup" || type === "mouseup",
        )) {
          expect(event).toMatchObject(hitAt(release.geometry));
          expect(event.at).toBeGreaterThanOrEqual(release.at);
        }

        stage = "verify wire timing and release target";
        const search = await controlPaletteSearch(page);
        expect(search).toMatchObject({ dropped: 0, held: false });
        expect(search.entries).toHaveLength(changed ? 4 : 2);
        const [, reply, next, nextReply] = search.entries;
        expect(reply).toMatchObject({
          phase: "refusal",
          query: "first",
          id: first.id,
        });
        expect(reply!.at).toBeGreaterThanOrEqual(first.at);
        if (pressFirst) expect(reply!.at).toBeGreaterThanOrEqual(downAt);
        else expect(reply!.at).toBeLessThanOrEqual(start.at);
        expect(release.at).toBeGreaterThanOrEqual((nextReply ?? reply)!.at);
        expect(release.geometry.state).toEqual({
          search: true,
          query: changed ? accountQuery : model,
          refused: true,
        });
        expect(release.geometry.sheet).toEqual(initial.sheet);
        expect(release.geometry.hit).not.toBeNull();
        const clicks = captures.slice(4);
        for (const click of clicks) {
          expect(click).toMatchObject({
            type: "click",
            point,
            trusted: true,
            mouse: true,
            button: 0,
          });
          expect(click.at).toBeGreaterThanOrEqual(captures[3]!.at);
        }

        if (changed) {
          expect(next).toMatchObject({ phase: "request", query: "next" });
          expect(next!.id).not.toBe(first.id);
          expect(next!.at).toBeGreaterThanOrEqual(downAt);
          expect(nextReply).toMatchObject({
            phase: "refusal",
            query: "next",
            id: next!.id,
          });
          expect(nextReply!.at).toBeGreaterThanOrEqual(next!.at);
          expect(trace.clearedRefusalAt).toBeGreaterThanOrEqual(downAt);
          expect(trace.clearedRefusalAt).toBeLessThanOrEqual(next!.at);
          expect(release.geometry.original).toMatchObject({
            id: initial.original?.id,
            connected: false,
          });
          expect(release.geometry.option).toMatchObject({
            label: accountStepLabel,
            kind: "step",
            enabled: true,
            connected: true,
          });
          expect(release.geometry.option?.id).not.toBe(initial.original?.id);
          expect(clicks.length).toBeLessThanOrEqual(1);
          for (const click of clicks) expect(click.option).toBeNull();
          expect(trace.leftSearch).toBe(false);
          expect(trace.events.every(({ state }) => state.search)).toBe(true);
          await expect(field).toHaveValue(accountQuery);
          await expect(field).toBeFocused();
          await expect(palette).toBeVisible();
          await expect(page).toHaveURL(origin);
          await expect(
            page.locator(".handover-model, .handover-account"),
          ).toHaveCount(0);
          expect(await layout(page)).toEqual(before);
        } else {
          expect(release.geometry.rect).toEqual(initial.rect);
          expect(release.geometry.option).toEqual(initial.original);
          expect(clicks).toHaveLength(1);
          expect(clicks[0]).toMatchObject(hitAt(release.geometry));

          stage = "exact model role arrival";
          await expect(field).toHaveValue("");
          await expect(palette.locator(".palette-crumb")).toHaveText(
            `${model} ›`,
          );
          const role = placementOption(palette, "action", model).filter({
            has: page
              .locator(".palette-chip")
              .and(page.getByText(modelRoleChip, { exact: true })),
          });
          await expect(role).toHaveCount(1);
          await expect(role).toBeEnabled();
          await role.click();
          await expect(palette).toBeHidden();
          await expect(page).toHaveURL(
            new RegExp(`[?&]project=${teamId}(?:&|$)`),
          );
          await expect(page).toHaveURL(/[?&]tab=terminals(?:&|$)/);
          await expect(
            page.locator(`[role="tab"][data-terminal="${workerTerminal}"]`),
          ).toHaveAttribute("aria-selected", "true");
          const focus =
            '.handover-model :is(button, [role="combobox"], select, input)';
          await expect.poll(() => landed(page, focus)).toBe(true);
          await frames(page);
          const actual = await layout(page);
          expect(actual.scroll).toEqual(before.scroll);
          expect(actual.page).toEqual(before.page);
          expect(actual.bar).toMatchObject({
            x: before.bar?.x,
            width: before.bar?.width,
            height: before.bar?.height,
          });
          expect(await landed(page, focus)).toBe(true);
          addressOracle = { actual, before, destination: page.url() };
        }
        stage = "complete";
      } catch (error) {
        failure = { error };
      }

      try {
        if (mouseHeld) await page.mouse.up();
      } catch (error) {
        failure ??= { error };
      }
      const trace = await recorder
        ?.evaluate((probe) => probe.read(true))
        .catch(() => null);
      await recorder?.dispose().catch(() => {});
      const search = await controlPaletteSearch(page).catch(() => null);
      try {
        await writeFile(
          info.outputPath("ade-399-palette-press.json"),
          JSON.stringify(
            { scenario, stage, snapshots, trace, search },
            null,
            2,
          ),
        );
        if (!trace || !search)
          throw new Error("Missing palette press evidence");
      } catch (error) {
        failure ??= { error };
      }
      if (!failure && addressOracle) {
        const expected = await layoutAtAddress(
          page,
          addressOracle.destination,
          addressOracle.before,
        );
        expect(addressOracle.actual).toEqual(expected);
      }
      if (failure) throw failure.error;
    });
  }
});

for (const language of ["ru", "en"] as const) {
  for (const width of [390, 1024, 1200, 1440]) {
    test.describe(`palette search reply in ${language} at ${width}px (ADE-399)`, () => {
      const height = width === 390 ? 700 : 900;
      test.use({ locale: words[language].locale, viewport: { width, height } });

      test("before and after the refusal", async ({ page }, info) => {
        const { model, reason } = placementSearch[language];
        await addControlCore(page, {
          available: true,
          approvals: [],
          sessions: [],
          consents: [],
          paletteSearchTexts: [model],
        });
        await ready(page, `/?project=${teamId}`);
        await expectWindow(page, width);
        const palette = page.getByRole("dialog", {
          name: words[language].palette,
        });
        const field = palette.getByRole("combobox");
        const note = searchRefusal(palette);
        const step = placementOption(palette, "step", model);
        const capture = async (state: string) => {
          await noSideScroll(page, width);
          await wholeWords(page);
          await expectColumns(page);
          await shot(page, {
            path: info.outputPath(`ade-399-${language}-${width}-${state}.png`),
            animations: "disabled",
          });
        };

        await page.keyboard.press("Control+K");
        await expect(field).toBeFocused();
        await field.fill(model);
        await expect(step).toBeEnabled();
        await expect
          .poll(async () => (await controlPaletteSearch(page)).held)
          .toBe(true);
        await expect(note).toHaveCount(0);
        await page.evaluate(() => document.fonts.ready);
        await capture("before-refusal");
        const before = await palette.boundingBox();
        const stepBefore = await step.boundingBox();
        if (!before || !stepBefore)
          throw new Error("Missing palette placement");

        expect((await controlPaletteSearch(page, true)).released).toBe(true);
        await expectSearchRefusal(note, reason);
        await expect(field).toBeFocused();
        await capture("after-refusal");
        const after = await palette.boundingBox();
        if (!after) throw new Error("Missing palette after refusal");
        if (width === 390) {
          expect(after).toEqual(before);
          expect(after.y + after.height).toBe(height);
        } else {
          expect(after.y).toBe(before.y);
        }
        expect(await step.boundingBox()).toEqual(stepBefore);

        if (language === "ru" && width === 390) {
          await page.setViewportSize({ width, height: 360 });
          const list = palette.getByRole("listbox");
          await expect
            .poll(() =>
              palette.evaluate((sheet) => sheet.getBoundingClientRect().bottom),
            )
            .toBe(360);
          await expect(field).toBeInViewport();
          await expect
            .poll(() =>
              list.evaluate(
                (element) => element.scrollHeight > element.clientHeight,
              ),
            )
            .toBe(true);
          await page.keyboard.press("ArrowDown");
          await expect(note).toHaveAttribute("aria-selected", "true");
          await expect(note).toBeInViewport();
          expect(
            await list.evaluate((element) => element.scrollTop),
          ).toBeGreaterThan(0);
          await expect(field).toBeFocused();
          await capture("short-after-arrow");
        }
      });
    });
  }
}

/**
 * The rows the palette highlights over a mouse that lies still, and how many moves the engine made
 * up meanwhile. One more move from the same point comes last, for an engine that makes none.
 */
function rowsOverStillMouse(field: Locator, mouse: { x: number; y: number }) {
  return field.evaluate(async (input, { x, y }) => {
    const rows = new Set<string>();
    const sample = async (frames: number) => {
      for (let frame = 0; frame < frames; frame++) {
        await new Promise((done) => requestAnimationFrame(done));
        const row = input.getAttribute("aria-activedescendant") ?? "";
        rows.add(
          document.getElementById(row)?.getAttribute("aria-label") ?? "",
        );
      }
    };
    let moves = 0;
    const heard = () => moves++;
    window.addEventListener("pointermove", heard, true);
    await sample(40);
    window.removeEventListener("pointermove", heard, true);
    document.elementFromPoint(x, y)?.dispatchEvent(
      new PointerEvent("pointermove", {
        bubbles: true,
        clientX: x,
        clientY: y,
      }),
    );
    await sample(5);
    return { rows: [...rows], moves };
  }, mouse);
}

// ADE-592: WebKit repeats the last pointermove after a scroll, so the keys that scrolled the list
// lost their row to the one under a mouse nobody touched, and Enter ran another command.
test("the palette's keys keep their row over a mouse that lies still", async ({
  page,
  browserName,
}) => {
  await page.setViewportSize({ width: 1440, height: 480 });
  const text = words.ru;
  await ready(page);
  const palette = page.getByRole("dialog", { name: text.palette });
  const field = palette.getByRole("combobox");
  const options = palette.getByRole("option");
  /** A project's commands, by the keyboard alone. */
  const open = async () => {
    await page.keyboard.press("Control+K");
    await expect(field).toBeFocused();
    await page.keyboard.type("лот");
    await expect(
      palette.getByRole("option", { name: project }).first(),
    ).toHaveAttribute("aria-selected", "true");
    await page.keyboard.press("ArrowRight");
    await expect(palette.locator(".palette-crumb")).toHaveText(`${project} ›`);
  };
  await open();
  const names = await options.evaluateAll((rows) =>
    rows.map((row) => row.getAttribute("aria-label") ?? ""),
  );
  const target = names.indexOf(text.tasks);
  expect(target).toBeGreaterThanOrEqual(0);
  expect(
    await palette
      .locator(".command-palette-results")
      .evaluate((list) => list.scrollHeight - list.clientHeight),
  ).toBeGreaterThan(0);

  // A mouse that moves takes the row under it.
  const box = await options.nth(1).boundingBox();
  if (!box) throw new Error("The list is not drawn");
  const mouse = {
    x: Math.round(box.x + box.width / 3),
    y: Math.round(box.y + box.height / 2),
  };
  await page.mouse.move(mouse.x, mouse.y, { steps: 2 });
  await expect(options.nth(1)).toHaveAttribute("aria-selected", "true");
  await page.keyboard.press("Escape");
  await expect(palette).toBeHidden();

  await open();
  const opened = await rowsOverStillMouse(field, mouse);
  expect(opened.rows).toEqual([names[0]]);
  // Up from the first row goes to the last one, and the list scrolls with the keys.
  let moves = opened.moves;
  for (let at = names.length - 1; at >= target; at--) {
    await page.keyboard.press("ArrowUp");
    const seen = await rowsOverStillMouse(field, mouse);
    expect.soft(seen.rows).toEqual([names[at]]);
    moves += seen.moves;
  }
  if (browserName === "webkit") expect(moves).toBeGreaterThan(0);
  await page.keyboard.press("Enter");
  await expect(page).toHaveURL(/[?&]tab=tasks(?:&|$)/);
});
