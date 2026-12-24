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
) {
  const frame = { ownFrame, trafficLights };
  await page.addInitScript((frame) => {
    const themes: unknown[] = [];
    Object.assign(window, {
      adeFrameThemes: themes,
      __ADE_DESKTOP__: { locale: "ru", ...frame, colorScheme: null },
      __TAURI_INTERNALS__: {
        async invoke(command: string, args: Record<string, unknown>) {
          if (command === "window_theme") themes.push(args.choice);
          return command === "window_maximized" ? false : null;
        },
      },
    });
  }, frame);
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
