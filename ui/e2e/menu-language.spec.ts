// ADE-618: what the page tells the macOS menu bar: its words, in the window's
// language, and whether «New Terminal» can run. The browser here says it runs
// on a Mac, and the bridge notes what it is told; the menu itself is Tauri's
// part (app/src-tauri/src/app_menu.rs).
import { expect, test, type Page } from "@playwright/test";
import { addControlCore, teamProject } from "./support/control-core";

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

test("the menu takes the language chosen in «Настройки» without a reload", async ({
  page,
}) => {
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
});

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

test("a window without a menu bar tells it nothing", async ({ page }) => {
  await addWindow(page);
  await noteMenu(page);
  await page.goto("/?data=demo&project=demo-lotos");
  await expect(page.locator("#project-title")).toBeVisible();
  expect(await told(page)).toEqual({ newTerminal: [], ready: [] });
});
