// ADE-618: what the page tells the macOS menu bar: its words, in the window's
// language, and whether «New Terminal» can run. The browser here says it runs
// on a Mac, and the bridge notes what it is told; the menu itself is Tauri's
// part (app/src-tauri/src/app_menu.rs).
import { expect, test, type Page } from "@playwright/test";
import type { Common_Terminal } from "../src/ipc/wire.generated";
import {
  addControlCore,
  project,
  publishProject,
  teamProject,
  terminals,
} from "./support/control-core";

type Told = { newTerminal: string[]; ready: boolean[] };

test.use({ locale: "ru-RU", viewport: { width: 1024, height: 900 } });

async function onMac(page: Page) {
  await page.addInitScript(() => {
    Object.defineProperty(navigator, "platform", { get: () => "MacIntel" });
    Object.defineProperty(navigator, "userAgentData", {
      get: () => ({ platform: "macOS" }),
    });
  });
}

/** A window's page on demo data: a bridge with no core behind it. */
async function addWindow(page: Page) {
  await page.addInitScript(() => {
    Object.assign(window, {
      isTauri: true,
      __TAURI_INTERNALS__: {
        transformCallback: () => 1,
        unregisterCallback: () => undefined,
        invoke: async () => null,
      },
    });
  });
}

/** Notes what the page tells the menu, over the bridge the page has. */
async function noteMenu(page: Page) {
  await page.addInitScript(() => {
    const told: Told = { newTerminal: [], ready: [] };
    const bridge = (
      window as unknown as {
        __TAURI_INTERNALS__: {
          invoke(command: string, args: unknown): Promise<unknown>;
        };
      }
    ).__TAURI_INTERNALS__;
    const { invoke } = bridge;
    bridge.invoke = (command, args) => {
      if (command === "window_menu_words")
        told.newTerminal.push(
          (args as { words: { newTerminal: string } }).words.newTerminal,
        );
      if (command === "window_menu_new_terminal")
        told.ready.push((args as { ready: boolean }).ready);
      return invoke(command, args);
    };
    Object.assign(window, { adeMenuTold: told });
  });
}

const told = (page: Page) =>
  page.evaluate(() => Reflect.get(window, "adeMenuTold") as Told);
const canOpen = async (page: Page) => (await told(page)).ready.at(-1);

test(
  "the menu takes the language chosen in «Настройки» without a reload",
  { tag: "@nightly-webkit" },
  async ({ page }) => {
    await onMac(page);
    await addWindow(page);
    await noteMenu(page);
    await page.goto("/?data=demo&section=settings&settings=general");
    await expect(page.locator("[data-ui-ready]")).toBeVisible();
    await expect
      .poll(async () => (await told(page)).newTerminal)
      .toEqual(["Новый терминал"]);
    await page.getByRole("combobox", { name: "Язык" }).click();
    await page.getByRole("option", { name: "English" }).click();
    await expect(page.locator("html")).toHaveAttribute("lang", "en");
    await expect
      .poll(async () => (await told(page)).newTerminal)
      .toEqual(["Новый терминал", "New Terminal"]);
  },
);

test("«New Terminal» can run while ⌘T would open a terminal", async ({
  page,
}) => {
  await onMac(page);
  await addControlCore(page, {
    available: true,
    approvals: [],
    sessions: [],
    consents: [],
  });
  await noteMenu(page);
  await page.goto("/");
  await expect(page.locator("[data-ui-ready]")).toBeVisible();
  const project = page.locator(`[data-project-id="${teamProject.id}"]`);
  await expect(project).toBeVisible();
  expect(await canOpen(page)).toBe(false);

  await project.click();
  await expect(page.locator("#project-title")).toBeVisible();
  await expect.poll(() => canOpen(page)).toBe(true);

  // The palette lets ⌘T through; any other dialog keeps it.
  await page.keyboard.press("Meta+k");
  const palette = page.getByRole("dialog", { name: "Палитра команд" });
  await expect(palette).toBeVisible();
  expect(await canOpen(page)).toBe(true);
  await page.keyboard.press("Meta+k");
  await expect(palette).toBeHidden();
  await page.getByRole("button", { name: "Меню", exact: true }).click();
  await expect(page.locator(".drawer[open]")).toBeVisible();
  await expect.poll(() => canOpen(page)).toBe(false);
  await page.keyboard.press("Escape");
  await expect(page.locator(".drawer[open]")).toHaveCount(0);
  await expect.poll(() => canOpen(page)).toBe(true);

  // Another section shows no project.
  await page.keyboard.press("Meta+,");
  await expect(page.locator("#section-title")).toBeVisible();
  await expect.poll(() => canOpen(page)).toBe(false);
});

test(
  "a window without a menu bar tells it nothing",
  { tag: "@nightly-webkit" },
  async ({ page }) => {
    await addWindow(page);
    await noteMenu(page);
    await page.goto("/?data=demo&project=demo-lotos");
    await expect(page.locator("#project-title")).toBeVisible();
    expect(await told(page)).toEqual({ newTerminal: [], ready: [] });
  },
);

/** A project the core does not have yet when the window opens. */
const added = project(
  "01a254bc-f780-7001-8001-5eed00000638",
  "notes",
  "Заметки",
  "team",
);
const opened: Common_Terminal = {
  ...terminals[0]!,
  id: "01a254bc-f780-7002-8002-5eed00000638",
  project_id: added.id,
  cwd: added.path,
  shell: { program: "/bin/bash", args: [] },
  title: "bash",
  title_user: null,
  accounts: undefined,
  agent: undefined,
};

/**
 * The page's core opens a terminal when asked: the shared one refuses
 * `terminal.create`. The tab is published first, then the refusal becomes the
 * answer, as the core sends them.
 */
async function openTerminals(page: Page, terminal: Common_Terminal) {
  await page.addInitScript((terminal) => {
    type Frame = { t: string; id: number; op?: string; args?: unknown };
    const view = window as unknown as {
      __TAURI_INTERNALS__: {
        invoke(command: string, args: unknown): Promise<unknown>;
        transformCallback(callback: (event: unknown) => void): number;
      };
      ADE_CONTROL_TERMINAL(terminal: Common_Terminal): void;
    };
    const bridge = view.__TAURI_INTERNALS__;
    const { invoke, transformCallback } = bridge;
    const read = (bytes: Uint8Array) =>
      JSON.parse(new TextDecoder().decode(bytes.subarray(1))) as Frame;
    const asked: unknown[] = [];
    const waiting = new Set<number>();
    bridge.transformCallback = (callback) =>
      transformCallback((event) => {
        const { message } = event as { message?: unknown };
        if (!(message instanceof Uint8Array) || message[0] !== 0)
          return callback(event);
        const { t, id, ...frame } = read(message);
        if (t !== "res" || !waiting.delete(id)) return callback(event);
        const answer = new TextEncoder().encode(
          JSON.stringify({
            ...frame,
            t,
            id,
            ok: true,
            error: undefined,
            result: { terminal },
          }),
        );
        const bytes = new Uint8Array(answer.length + 1);
        bytes.set(answer, 1);
        callback({ ...(event as object), message: bytes });
      });
    bridge.invoke = (command, args) => {
      if (command === "core_send") {
        const { id, op, args: request } = read(args as Uint8Array);
        if (op === "terminal.create") {
          asked.push(request);
          waiting.add(id);
          view.ADE_CONTROL_TERMINAL(terminal);
        }
      }
      return invoke(command, args);
    };
    Object.assign(window, { adeTerminalsAsked: asked });
  }, terminal);
}

/** The app's own window: a browser tab keeps ⌘T and Ctrl+Shift+T for itself. */
async function inWindow(page: Page) {
  await page.addInitScript(() =>
    Reflect.set(window, "__ADE_DESKTOP__", { locale: "ru", ownFrame: false }),
  );
}

/** Adds the project in the open window and opens it; the palette stays shut. */
async function openAdded(page: Page) {
  await inWindow(page);
  await page.goto("/");
  await expect(page.locator("[data-ui-ready]")).toBeVisible();
  await expect(
    page.locator(`[data-project-id="${teamProject.id}"]`),
  ).toBeVisible();
  const row = page.locator(`[data-project-id="${added.id}"]`);
  await expect(row).toHaveCount(0);
  await publishProject(page, added);
  await row.click();
  await expect(page.locator("#project-title")).toHaveText(added.name);
}

/** One terminal opened, in the added project, and its tab is the chosen one. */
async function expectOpened(page: Page) {
  await expect(
    page.locator(
      `.project-terminals [role="tab"][data-terminal="${opened.id}"]`,
    ),
  ).toHaveAttribute("aria-selected", "true");
  expect(
    await page.evaluate(() => Reflect.get(window, "adeTerminalsAsked")),
  ).toEqual([{ cwd: { kind: "project", project_id: added.id } }]);
}

const emptyCore = {
  available: true,
  approvals: [],
  sessions: [],
  consents: [],
};

test("a project added while the window is open has «New Terminal» and ⌘T (ADE-638)", async ({
  page,
}) => {
  await onMac(page);
  await addControlCore(page, emptyCore);
  await noteMenu(page);
  await openTerminals(page, opened);
  await openAdded(page);
  await expect.poll(() => canOpen(page)).toBe(true);
  await page.keyboard.press("Meta+t");
  await expectOpened(page);
});

test("Ctrl+Shift+T opens a terminal in a project added while the window is open (ADE-638)", async ({
  page,
}) => {
  await addControlCore(page, emptyCore);
  await openTerminals(page, opened);
  await openAdded(page);
  await page.keyboard.press("Control+Shift+T");
  await expectOpened(page);
});
