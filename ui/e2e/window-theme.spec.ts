// ADE-608: where the system draws the window's frame, on Windows and macOS,
// the window hears the choice of «Тема», and its frame takes that theme. The
// page here is the window's own, with a bridge that notes what it is told; the
// frame itself is Tauri's part (app/src-tauri/src/window_frame.rs).
import { expect, test, type Page } from "@playwright/test";

/** Opens «Настройки» in a window whose frame the system or the page draws. */
async function openWindow(
  page: Page,
  ownFrame: boolean,
  trafficLights = false,
  fullScreen: boolean | null = null,
) {
  const said = { frame: { ownFrame, trafficLights }, fullScreen };
  await page.addInitScript(({ frame, fullScreen }) => {
    const themes: unknown[] = [];
    Object.assign(window, {
      adeFrameThemes: themes,
      __ADE_DESKTOP__: { locale: "ru", ...frame, colorScheme: null },
      __TAURI_INTERNALS__: {
        async invoke(command: string, args: Record<string, unknown>) {
          if (command === "window_theme") themes.push(args.choice);
          if (command === "window_full_screen") return fullScreen;
          return command === "window_maximized" ? false : null;
        },
      },
    });
  }, said);
  await page.goto("/?section=settings&settings=general");
  await expect(page.locator("[data-ui-ready]")).toBeVisible();
}

async function choose(page: Page, name: string) {
  await page.getByRole("combobox", { name: "Тема" }).click();
  await page.getByRole("option", { name }).click();
}

/** Every choice the window was told, in order. */
const frameThemes = (page: Page) =>
  page.evaluate(() => Reflect.get(window, "adeFrameThemes") as unknown[]);

test("the frame the system draws follows «Тема» and goes back to the system's", async ({
  page,
}) => {
  await openWindow(page, false);
  await expect.poll(() => frameThemes(page)).toEqual(["system"]);
  await choose(page, "Светлая");
  await expect.poll(() => frameThemes(page)).toEqual(["system", "light"]);
  await choose(page, "Как в системе");
  await expect
    .poll(() => frameThemes(page))
    .toEqual(["system", "light", "system"]);
});

test("the stored choice reaches the frame when the window opens", async ({
  page,
}) => {
  await page.addInitScript(() => {
    localStorage.setItem("ade.ui.theme.v1", "dark");
  });
  await openWindow(page, false);
  await expect.poll(() => frameThemes(page)).toEqual(["dark"]);
});

test("a window that draws its own frame is told no theme", async ({ page }) => {
  await openWindow(page, true);
  await choose(page, "Светлая");
  await expect(page.locator("html")).toHaveAttribute("data-theme", "light");
  expect(await frameThemes(page)).toEqual([]);
});

// ADE-199: on macOS the page's top bar is the header, but the system still
// draws the frame around it, with the traffic lights.
test("the frame around macOS's traffic lights follows «Тема»", async ({
  page,
}) => {
  await openWindow(page, true, true);
  await expect.poll(() => frameThemes(page)).toEqual(["system"]);
  await choose(page, "Светлая");
  await expect.poll(() => frameThemes(page)).toEqual(["system", "light"]);
});

// ADE-633: in full screen macOS takes the traffic lights off the page. The
// window says so when the page asks at its new size, and tells the page by
// itself when the way out begins, before the size changes.
test("in full screen the page keeps no room for macOS's traffic lights", async ({
  page,
}) => {
  await page.setViewportSize({ width: 900, height: 700 });
  await openWindow(page, true, true);
  await page.evaluate(() => {
    const tauri = Reflect.get(window, "__TAURI_INTERNALS__") as {
      invoke: (command: string, args: unknown) => Promise<unknown>;
    };
    const others = tauri.invoke;
    tauri.invoke = async (command, args) =>
      command === "window_full_screen"
        ? Reflect.get(window, "adeFullScreen") === true
        : others(command, args);
  });
  /** Where the product's name begins, and the side menu's first row. */
  const starts = async () => ({
    name: (await page.locator(".topbar .wordmark").boundingBox())?.x ?? 0,
    menu: await page
      .locator(".drawer-body")
      .evaluate((body) => getComputedStyle(body).paddingBlockStart),
  });
  const before = await starts();
  expect(before.menu).toBe("56px");

  const macosSays = (full: boolean) =>
    page.evaluate((full) => {
      Object.assign(window, { adeFullScreen: full });
      if (!full) dispatchEvent(new Event("ade-full-screen-ends"));
    }, full);
  await macosSays(true);
  await page.setViewportSize({ width: 1000, height: 700 });
  await expect.poll(starts).toEqual({ name: before.name - 70, menu: "12px" });
  await macosSays(false);
  expect(await starts()).toEqual(before);
  await page.setViewportSize({ width: 900, height: 700 });
  await expect.poll(starts).toEqual(before);
});

// A reload in full screen brings no new size, so the page asks as it starts.
test("a page loaded in full screen keeps no room for macOS's traffic lights", async ({
  page,
}) => {
  await page.setViewportSize({ width: 900, height: 700 });
  await openWindow(page, true, true, true);
  const nameStarts = async () =>
    (await page.locator(".topbar .wordmark").boundingBox())?.x ?? 0;
  const root = page.locator("html");
  await expect(root).not.toHaveAttribute("data-traffic-lights");
  const without = await nameStarts();
  await page.evaluate(() => dispatchEvent(new Event("ade-full-screen-ends")));
  await expect(root).toHaveAttribute("data-traffic-lights");
  expect(without).toBe((await nameStarts()) - 70);
});
