import { expect, test, type Locator, type Page } from "@playwright/test";
import { shot } from "./support/core-build";

async function openSection(page: Page, name: string) {
  await page.keyboard.press("Control+K");
  const commands = page.getByRole("combobox", { name: "Search commands" });
  await expect(commands).toBeFocused();
  await commands.fill(name);
  if (name === "Projects") await commands.press("ArrowDown");
  const results = page.getByRole("listbox", { name: "Command palette" });
  await expect(results.getByRole("option", { selected: true })).toHaveText(
    name,
  );
  await commands.press("Enter");
}

async function expectReadingFocus(heading: Locator) {
  await expect(heading).toBeFocused();
  await expect(
    heading,
    "a script-focused heading has no visible ring",
  ).toHaveCSS("outline-style", "none");
}

async function expectKeyboardRing(control: Locator) {
  await expect(control).toBeFocused();
  await expect(control).toHaveCSS("outline-style", "solid");
  await expect(control).toHaveCSS("outline-width", "2px");
}

for (const width of [390, 1440]) {
  test.describe(`Navigation focus at ${width}px`, () => {
    test.use({ locale: "en-US", viewport: { width, height: 900 } });

    test("each rail page keeps reading focus without drawing a ring", async ({
      page,
    }, info) => {
      await page.goto("/");
      await expect(page.locator("[data-ui-ready]")).toBeVisible();
      for (const name of [
        "Settings",
        "Agents",
        "Overview",
        "Limits",
        "Resources",
        "Local models",
        "Projects",
      ]) {
        await openSection(page, name);
        await expectReadingFocus(
          page.getByRole("heading", { level: 2, name, exact: true }),
        );
        if (name === "Settings") {
          await shot(page, { path: info.outputPath("settings-open.png") });
          await page.keyboard.press("Tab");
          // ADE-73: the settings sections come first, General at the top.
          await expectKeyboardRing(
            page
              .getByRole("navigation", { name: "Settings sections" })
              .getByRole("link", { name: /^General/ }),
          );
          await shot(page, { path: info.outputPath("settings-tab.png") });
        }
      }
    });

    test("project navigation preserves heading and tab focus behavior", async ({
      page,
    }, info) => {
      await page.goto("/?project=demo-lotos");
      const tabs = page.getByRole("tablist", { name: "Project tabs" });
      const overview = tabs.getByRole("tab", { name: "Overview", exact: true });
      const palette = page.getByRole("button", { name: "Command palette" });
      const launcherIcon = palette.locator("svg");
      await expect(launcherIcon).toBeVisible();
      const tasksIcon = tabs.getByRole("tab", { name: "Tasks" }).locator("svg");
      expect(await launcherIcon.innerHTML()).not.toBe(
        await tasksIcon.innerHTML(),
      );
      if (width === 1440) {
        await expect(page.getByRole("search").locator("kbd")).toHaveText(
          "Ctrl+K",
        );
        await expect(page.getByRole("search").locator("kbd")).toBeVisible();
      }
      await shot(page.locator(".topbar"), {
        path: info.outputPath("toolbar.png"),
      });

      for (const [name, link, firstControl] of [
        [
          "Tasks",
          "See all items waiting for you in Tasks",
          // The demo board is read-only, so its first control is the view selector.
          page.getByRole("button", { name: "Board", exact: true }),
        ],
        [
          "Agents",
          /^Team \d+$/,
          page.getByRole("button", { name: "Add role", exact: true }),
        ],
      ] as const) {
        await overview.press("Home");
        await page
          .getByRole("link", { name: link, exact: true })
          .press("Enter");
        const panel = page.getByRole("tabpanel", { name, exact: true });
        await expectReadingFocus(
          panel.getByRole("heading", { name, exact: true }),
        );
        await shot(page, {
          path: info.outputPath(`${name.toLowerCase()}-open.png`),
        });
        await page.keyboard.press("Tab");
        await expectKeyboardRing(firstControl);
        await shot(page, {
          path: info.outputPath(`${name.toLowerCase()}-tab.png`),
        });
      }

      await overview.press("Home");
      await expectKeyboardRing(overview);
      for (const name of [
        "Tasks",
        "Agents",
        "Code",
        "Worktree",
        "CI",
        "Settings",
      ]) {
        await page.keyboard.press("ArrowRight");
        const tab = tabs.getByRole("tab", {
          name,
          exact: true,
          selected: true,
        });
        await expectKeyboardRing(tab);
        await expect(
          page.getByRole("tabpanel", { name, exact: true }),
        ).toBeVisible();
      }
      await page.keyboard.press("ArrowRight");
      await expectKeyboardRing(overview);

      const inactive = tabs.getByRole("tab", {
        name: "Tasks",
        selected: false,
      });
      await expect(inactive).toHaveAttribute("tabindex", "-1");
      await inactive.focus();
      await expectKeyboardRing(inactive);

      await page.getByRole("button", { name: "Start", exact: true }).click();
      await expect(page.locator(".notice-region")).toHaveText(
        "Start is coming later.",
      );
      await shot(page, { path: info.outputPath("start-notice.png") });
    });
  });
}
