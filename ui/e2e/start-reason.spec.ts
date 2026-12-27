// ADE-507: why there is no core stays on the screen while the next try runs,
// in words, with a line to copy; a start that hangs says so too.
import { expect, test, type Page, type TestInfo } from "@playwright/test";
import { fixtureWelcome } from "../src/ipc/fake/core";
import type { ClientFrame } from "../src/ipc/wire";
import type { Wire } from "../src/ipc/wire.generated";
import { teamProject } from "./support/control-core";
import { addCoreBridge, shot, type FixtureBuild } from "./support/core-build";

type Failure = { code: string; detail: string; cause: string };

declare global {
  interface Window {
    ADE_TEST_START: {
      /**
       * What the next tries meet: `hold` keeps one running, and `checked`
       * lets a browser's check of its device through and refuses the rest.
       */
      mode: "refuse" | "checked" | "hold" | "silent" | "ok";
      failure: Failure;
      /** Ends the held try with the mode set by then. */
      release(): void;
      /** Ends the open connection. */
      drop(): void;
      /** How many times the page asked for the core's status. */
      asked: number;
      /** What the page wrote into the desktop's log. */
      recorded: string[];
      /** The banner was on the screen at some moment. */
      sawFailed: boolean;
      copied: string[];
    };
  }
}

const noAnswer: Failure = {
  code: "core_unreachable",
  detail: "connect to the core did not finish within 10s",
  cause: "no_answer",
};
const exited: Failure = {
  code: "core_unreachable",
  detail: "Windows core: the detached core exited (101)",
  cause: "exited",
};

function fakeStart(
  options: FixtureBuild & {
    mode: Window["ADE_TEST_START"]["mode"];
    failure: Failure;
    lang: "en" | "ru";
    browser: boolean;
    /** The projects of every snapshot. */
    projects: (typeof teamProject)[];
    welcome: Wire["welcome"];
  },
) {
  const { welcome } = options;
  localStorage.setItem("ade.ui.language.v1", options.lang);
  let release = () => {};
  let drop = () => {};
  const test: Window["ADE_TEST_START"] = {
    mode: options.mode,
    failure: options.failure,
    release: () => release(),
    drop: () => drop(),
    asked: 0,
    recorded: [],
    sawFailed: false,
    copied: [],
  };
  window.ADE_TEST_START = test;
  new MutationObserver(() => {
    if (document.querySelector('[data-core="failed"]')) test.sawFailed = true;
  }).observe(document, { childList: true, subtree: true });

  const status = {
    core: { ...welcome.core, build: options.build, state: "ready" },
    store: {
      state: "ok",
      schema_version: 26,
      path: "/fixture/store.sqlite3",
      last_backup: null,
      last_backup_missing: false,
    },
    projects_root: "/fixture",
    git: { available: true, version: null },
    environment: { source: "inherited", warning: null },
    limits: welcome.limits,
  };

  function receive(payload: string, send: (frame: object) => void) {
    const frame = JSON.parse(payload) as ClientFrame;
    if (frame.t === "hello") {
      send({ ...welcome, core: status.core });
      return;
    }
    if (frame.t !== "req") return;
    if (frame.op === "core.status") test.asked += 1;
    if (test.mode === "silent") return;
    const response = { t: "res", id: frame.id, ev: 1 };
    if (frame.op === "core.status")
      send({ ...response, ok: true, result: status });
    else if (frame.op === "events.subscribe")
      send({
        ...response,
        ok: true,
        result: {
          sub: 1,
          cursor: { epoch: welcome.core.instance_id, ev: 1 },
          snapshot: {
            core: status,
            projects: options.projects,
            worktrees: [],
            terminals: [],
            operations: [],
          },
        },
      });
    else
      send({
        ...response,
        ok: false,
        error: {
          code: "permission_denied",
          message: "fixture",
          details: {},
          retryable: false,
          admitted: false,
        },
      });
  }

  if (options.browser) {
    localStorage.setItem("ade.lan.device.v1", "fixture-phone-grant");
    let sockets = 0;
    class FixtureSocket {
      static OPEN = 1;
      readyState = 0;
      protocol = "ade-core.1";
      onopen?: () => void;
      onmessage?: (message: { data: string }) => void;
      onclose?: (event: { code: number }) => void;

      constructor() {
        drop = () => this.close();
        sockets += 1;
        const refused =
          test.mode === "refuse" || (test.mode === "checked" && sockets > 1);
        queueMicrotask(() => {
          if (refused) this.close();
          else {
            this.readyState = FixtureSocket.OPEN;
            this.onopen?.();
          }
        });
      }

      send(payload: string) {
        receive(payload, (frame) =>
          this.onmessage?.({ data: JSON.stringify(frame) }),
        );
      }

      close() {
        this.readyState = 3;
        this.onclose?.({ code: 1006 });
      }
    }
    Object.assign(window, { WebSocket: FixtureSocket });
    return;
  }

  Object.defineProperty(navigator, "platform", { value: "Linux x86_64" });
  const callbacks = new Map<number, (message: unknown) => void>();
  let ids = 0;
  let channel: ((message: unknown) => void) | undefined;
  let index = 0;
  const send = (frame: object, type = 0) => {
    const payload = new TextEncoder().encode(JSON.stringify(frame));
    const message = new Uint8Array(payload.length + 1);
    message[0] = type;
    message.set(payload, 1);
    channel?.({ message, index: index++ });
  };
  Object.assign(window, {
    isTauri: true,
    __TAURI_INTERNALS__: {
      transformCallback(callback: (message: unknown) => void) {
        ids += 1;
        callbacks.set(ids, callback);
        return ids;
      },
      unregisterCallback(id: number) {
        callbacks.delete(id);
      },
      async invoke(command: string, args: unknown) {
        if (command === "desktop_build") return options.desktop;
        if (command === "daily_backup_status")
          return { status: "ready", choices: [] };
        if (command === "core_not_reached")
          test.recorded.push((args as { reason: string }).reason);
        if (command === "core_open") {
          if (test.mode === "hold")
            await new Promise<void>((resolve) => (release = resolve));
          if (test.mode === "refuse") return Promise.reject(test.failure);
          const { channel: opened } = args as { channel: { id: number } };
          channel = callbacks.get(opened.id);
          index = 0;
          drop = () => send({ reason: "core_stopped" }, 0xff);
          return { conn: 1 };
        }
        if (command === "core_send")
          receive(
            new TextDecoder().decode((args as Uint8Array).subarray(1)),
            send,
          );
        return null;
      },
    },
  });
}

async function open(
  page: Page,
  options: Partial<Omit<Parameters<typeof fakeStart>[0], keyof FixtureBuild>>,
) {
  if (options.browser)
    await page.route("**/*", async (route) => {
      if (route.request().resourceType() !== "document")
        return route.fallback();
      const response = await route.fetch();
      const body = (await response.text()).replace(
        "<head>",
        '<head><meta name="ade-core" content="lan">',
      );
      await route.fulfill({ response, body });
    });
  await addCoreBridge(page, fakeStart, {
    mode: "refuse",
    failure: noAnswer,
    lang: "en",
    browser: false,
    projects: [],
    welcome: fixtureWelcome,
    ...options,
  });
  await page.goto("/");
}

const banner = '[data-core="failed"]';

/** Ends the connection; every try after it fails until the mode changes. */
async function disconnect(page: Page) {
  await page.evaluate(() => {
    window.ADE_TEST_START.mode = "refuse";
    window.ADE_TEST_START.drop();
  });
  await expect(page.locator(banner)).toBeVisible();
}

/** One step, so no try of the page's own takes the button away before it. */
async function reconnect(page: Page) {
  await page.evaluate((selector) => {
    window.ADE_TEST_START.mode = "ok";
    document.querySelector<HTMLButtonElement>(`${selector} button`)?.click();
  }, banner);
  await expect(page.locator("[data-core]")).toHaveCount(0);
}

const words = {
  en: {
    noAnswer: "The adehq core is not answering.",
    exited: "The adehq core started and closed at once.",
    noConnection: "There is no connection to adehq on the computer.",
    connecting: "Connecting to the adehq core…",
    trying: "Trying again…",
    nextTry: "Next try in 10 sec.",
    retry: "Retry now",
    loading: "Loading projects…",
    noProjects: "No projects yet",
    check: "Check setup",
    skip: "Skip",
    add: "Add existing",
    cancel: "Cancel",
  },
  ru: {
    noAnswer: "Ядро adehq не отвечает.",
    exited: "Ядро adehq запустилось и сразу закрылось.",
    noConnection: "Нет связи с adehq на компьютере.",
    connecting: "Подключаемся к ядру adehq…",
    trying: "Пробуем ещё раз…",
    nextTry: "Следующая попытка через 10 с.",
    retry: "Повторить сейчас",
    loading: "Загружаем проекты…",
    noProjects: "Проектов пока нет",
    check: "Проверить",
    skip: "Пропустить",
    add: "Добавить существующий",
    cancel: "Отмена",
  },
} as const;

type Words = (typeof words)["en" | "ru"];

const setup = (page: Page) => page.locator(".setup-checks");
const addButton = (page: Page) => page.locator("[data-new-project]");

/** Before the first list nothing is said of projects, and nothing is offered. */
async function expectNeverRead(page: Page, text: Words) {
  await expect(page.locator(banner)).toBeVisible();
  await expect(page.getByText(text.loading, { exact: true })).toBeVisible();
  await expect(page.locator(".empty-list")).toHaveCount(0);
  await expect(setup(page)).toHaveCount(0);
  await expect(addButton(page)).toHaveCount(0);
}

/** A list read empty: what needs the core waits for it, the rest stands. */
async function expectReadEmpty(page: Page, text: Words, connected: boolean) {
  await expect(page.locator(".empty-list")).toContainText(text.noProjects);
  const check = setup(page).getByRole("button", {
    name: text.check,
    exact: true,
  });
  await expect(check).toBeEnabled({ enabled: connected });
  await expect(addButton(page)).toHaveText(text.add);
  await expect(addButton(page)).toBeEnabled({ enabled: connected });
  await expect(
    setup(page).getByRole("button", { name: text.skip, exact: true }),
  ).toBeEnabled();
}

/** The connection is back: the add form opens, and the checks run. */
async function expectUsable(page: Page, text: Words) {
  await expectReadEmpty(page, text, true);
  await addButton(page).click();
  const form = page.getByRole("dialog", { name: text.add });
  await expect(form).toBeVisible();
  await form.getByRole("button", { name: text.cancel, exact: true }).click();
  await expect(form).toBeHidden();
  await setup(page)
    .getByRole("button", { name: text.check, exact: true })
    .click();
  await expect(setup(page).locator(".setup-check-results")).toBeVisible();
}

async function expectSkips(page: Page, text: Words) {
  await setup(page)
    .getByRole("button", { name: text.skip, exact: true })
    .click();
  await expect(setup(page)).toHaveCount(0);
  await expect(page.locator(".empty-list")).toContainText(text.noProjects);
}

async function frame(
  page: Page,
  info: TestInfo,
  name: string,
  language: string,
  width: number,
) {
  await page.evaluate(() => document.fonts.ready);
  expect(
    await page.evaluate(() => document.documentElement.scrollWidth),
  ).toBeLessThanOrEqual(width);
  await shot(page, {
    path: info.outputPath(`ade-507-${name}-${language}-${String(width)}.png`),
    animations: "disabled",
  });
}

for (const language of ["ru", "en"] as const) {
  const text = words[language];
  for (const width of [390, 1024, 1200, 1440]) {
    test.describe(`no core, ${language} at ${String(width)}px`, () => {
      test.use({ viewport: { width, height: width === 390 ? 844 : 900 } });

      test("the reason stays while the next try runs", async ({
        page,
      }, info) => {
        await open(page, { lang: language });
        const failed = page.locator(banner);
        const retry = failed.getByRole("button", { name: text.retry });
        const line = failed.locator(".core-problem-try");
        await expect(failed).toContainText(text.noAnswer);
        // The pause grows to its longest, which leaves time for the frame.
        for (let tries = 0; tries < 5; tries += 1) await retry.click();
        await expect(line).toHaveText(text.nextTry);
        // The header's first row stays whole above the reason.
        const icons = await page.locator(".topbar-actions").boundingBox();
        const reasonBox = await failed.boundingBox();
        expect((icons?.y ?? 0) + (icons?.height ?? 0)).toBeLessThanOrEqual(
          reasonBox?.y ?? 0,
        );
        await frame(page, info, "reason", language, width);

        // The same element stays: nothing is read out or loses the focus.
        const reason = await failed.locator(".core-problem").elementHandle();
        await page.evaluate(() => (window.ADE_TEST_START.mode = "hold"));
        await retry.focus();
        await page.keyboard.press("Enter");
        await expect(line).toHaveText(text.trying);
        await expect(failed).toContainText(text.noAnswer);
        await expect(failed).toContainText(noAnswer.detail);
        await expect(page.getByText(text.connecting)).toHaveCount(0);
        await expect(retry).toBeFocused();
        expect(await reason?.evaluate((element) => element.isConnected)).toBe(
          true,
        );
        await frame(page, info, "trying", language, width);
      });

      test("a core that does not answer is named after 30 seconds", async ({
        page,
      }, info) => {
        await page.clock.install();
        await open(page, { lang: language, mode: "silent" });
        await expect(page.getByText(text.connecting)).toBeVisible();
        await expect(page.locator(banner)).toHaveCount(0);
        await expect
          .poll(() => page.evaluate(() => window.ADE_TEST_START.asked))
          .toBe(1);
        await page.clock.fastForward(31_000);
        await expect(page.locator(banner)).toContainText(text.noAnswer);
        await expect(page.locator(banner)).toContainText(
          "core.status timed out after 30 s",
        );
        await frame(page, info, "hangs", language, width);
      });
    });
  }

  test(`a browser is sent to the computer, ${language}`, async ({
    page,
  }, info) => {
    await page.setViewportSize({ width: 390, height: 844 });
    await open(page, { lang: language, mode: "ok", browser: true });
    await expect(page.locator("[data-ui-ready]")).toBeVisible();
    await expect(page.locator("[data-core]")).toHaveCount(0);
    await expectReadEmpty(page, text, true);
    await disconnect(page);
    const failed = page.locator(banner);
    await expect(failed).toContainText(text.noConnection);
    // The person has no core to start here, and has not heard of one.
    await expect(failed.locator(".core-problem")).not.toContainText(
      /\bcore\b|ядр/i,
    );
    // It read the list, and the list was empty: that stays true.
    await expectReadEmpty(page, text, false);
    await frame(page, info, "browser", language, 390);
    await reconnect(page);
    await expectUsable(page, text);
    await disconnect(page);
    await expectSkips(page, text);
  });

  test(`a browser that never read the list says nothing of projects, ${language}`, async ({
    page,
  }, info) => {
    await page.setViewportSize({ width: 390, height: 844 });
    await open(page, { lang: language, mode: "checked", browser: true });
    await expect(page.locator(banner)).toContainText(text.noConnection);
    await expectNeverRead(page, text);
    await frame(page, info, "browser-first", language, 390);
    await reconnect(page);
    await expectReadEmpty(page, text, true);
  });
}

test("a window that never read the list says nothing of projects, and one that read it empty keeps it", async ({
  page,
}) => {
  await open(page, {});
  await expectNeverRead(page, words.en);
  await reconnect(page);
  await expectReadEmpty(page, words.en, true);
  await disconnect(page);
  await expectReadEmpty(page, words.en, false);
  await reconnect(page);
  await expectUsable(page, words.en);
  await disconnect(page);
  await expectSkips(page, words.en);
});

for (const browser of [true, false])
  test(`a list read before stays without a connection, ${browser ? "browser" : "window"}`, async ({
    page,
  }) => {
    await open(page, { mode: "ok", browser, projects: [teamProject] });
    const project = page
      .locator("#projects")
      .getByRole("link", { name: teamProject.name });
    await expect(project).toBeVisible();
    await disconnect(page);
    await expect(project).toBeVisible();
    await expect(page.locator("[data-new-project]")).toBeVisible();
    await expect(page.locator(".empty-list")).toHaveCount(0);
    await reconnect(page);
    await expect(project).toBeVisible();
  });

test("a newer reason replaces the last one, and a core takes it away", async ({
  page,
}) => {
  await open(page, {});
  const failed = page.locator(banner);
  const retry = failed.getByRole("button", { name: words.en.retry });
  await expect(failed).toContainText(words.en.noAnswer);
  await page.evaluate(() => (window.ADE_TEST_START.mode = "hold"));
  await retry.click();
  await expect(failed).toContainText(words.en.trying);
  await page.evaluate((failure) => {
    window.ADE_TEST_START.failure = failure;
    window.ADE_TEST_START.mode = "refuse";
    window.ADE_TEST_START.release();
  }, exited);
  await expect(failed).toContainText(words.en.exited);
  await expect(failed).not.toContainText(words.en.noAnswer);
  expect(await page.evaluate(() => window.ADE_TEST_START.recorded)).toEqual([
    `no_answer: core_unreachable: ${noAnswer.detail}`,
    `exited: core_unreachable: ${exited.detail}`,
  ]);
  await page.evaluate(() => (window.ADE_TEST_START.mode = "ok"));
  await retry.click();
  await expect(page.locator("[data-core]")).toHaveCount(0);
});

test("a healthy start shows no reason at any moment", async ({ page }) => {
  await open(page, { mode: "hold" });
  await expect(page.getByText(words.en.connecting)).toBeVisible();
  await page.evaluate(() => {
    window.ADE_TEST_START.mode = "ok";
    window.ADE_TEST_START.release();
  });
  await expect(page.locator("[data-core]")).toHaveCount(0);
  expect(
    await page.evaluate(() => {
      const { sawFailed, recorded } = window.ADE_TEST_START;
      return { sawFailed, recorded };
    }),
  ).toEqual({ sawFailed: false, recorded: [] });
});

test("the technical line can be selected and copied", async ({ page }) => {
  await open(page, {});
  const line = page.locator(`${banner} .core-problem-detail`);
  const expected = `core_unreachable: ${noAnswer.detail}`;
  await expect(line).toHaveText(expected);
  await page.evaluate(() => {
    const { copied } = window.ADE_TEST_START;
    document.addEventListener("copy", () =>
      copied.push(String(document.getSelection()).trim()),
    );
    // A copy needs a person's own press: the third click is one.
    document.addEventListener("click", (event) => {
      if (event.detail === 3) document.execCommand("copy");
    });
  });
  await line.click({ clickCount: 3 });
  await expect
    .poll(() => page.evaluate(() => window.ADE_TEST_START.copied))
    .toEqual([expected]);
});

// ADE-1031: while the core is awaited, the window's own buttons or the traffic
// lights leave the search field too narrow for its words and the shortcut's
// hint at 800 px. The hint goes then, and the shortcut itself still works.
test(
  "beside the window's buttons the search keeps its words, and its shortcut without the hint",
  {
    tag: "@webkit",
    annotation: {
      type: "why-widths",
      description:
        "the hint goes by the field's width: gone at 800 and there at 1024, in both languages",
    },
  },
  async ({ browser, baseURL }) => {
    for (const lang of ["ru", "en"] as const)
      for (const trafficLights of [false, true]) {
        const which = `${lang}, traffic lights ${trafficLights}`;
        const page = await browser.newPage({
          baseURL,
          viewport: { width: 800, height: 600 },
        });
        await page.addInitScript(
          (frame) => Object.assign(window, { __ADE_DESKTOP__: frame }),
          { locale: lang, ownFrame: true, trafficLights },
        );
        await open(page, { lang, mode: "hold", failure: noAnswer });
        await expect(page.locator('[data-core="connecting"]')).toBeVisible();
        await page.evaluate(() => document.fonts.ready);
        const hint = page.locator(".topbar-kbd");
        const words = page.locator(".topbar-search-text");
        /** What is cut off the words, and what is free after them. */
        const room = () =>
          words.evaluate((words) => {
            const field = words.parentElement ?? words;
            const end =
              field.getBoundingClientRect().right -
              parseFloat(getComputedStyle(field).paddingInlineEnd);
            return {
              cut: words.scrollWidth - words.clientWidth,
              free: end - words.getBoundingClientRect().right,
            };
          });
        await expect(hint, which).toBeHidden();
        const narrow = await room();
        expect(narrow.cut, which).toBe(0);
        // Another font is a little wider.
        expect(narrow.free, which).toBeGreaterThanOrEqual(8);

        await page.keyboard.press("Control+K");
        const palette = page.locator("dialog[open]");
        await expect(palette, which).toBeVisible();
        await page.keyboard.press("Escape");
        await expect(palette, which).toBeHidden();

        await page.setViewportSize({ width: 1024, height: 600 });
        await expect(hint, which).toBeVisible();
        expect((await room()).cut, which).toBe(0);
        await page.close();
      }
  },
);

// Only on the probe branch: frames for the reading of the screen.
test(
  "frames of the search field",
  { tag: "@webkit" },
  async ({ browser, baseURL, browserName }) => {
    const frames = [
      ["own", { ownFrame: true, trafficLights: false }],
      ["lights", { ownFrame: true, trafficLights: true }],
      ["system", { ownFrame: false, trafficLights: false }],
    ] as const;
    for (const lang of ["ru", "en"] as const)
      for (const [name, frame] of frames)
        for (const width of [800, 1200]) {
          const page = await browser.newPage({
            baseURL,
            viewport: { width, height: 600 },
          });
          await page.addInitScript(
            (desktop) => Object.assign(window, { __ADE_DESKTOP__: desktop }),
            { locale: lang, ...frame },
          );
          await open(page, { lang, mode: "hold", failure: noAnswer });
          await expect(page.locator('[data-core="connecting"]')).toBeVisible();
          await page.evaluate(() => document.fonts.ready);
          await shot(page, {
            path: `frames/${browserName}-${name}-${lang}-${width}.png`,
          });
          await page.close();
        }
  },
);
