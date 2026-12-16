import { expect, test } from "@playwright/test";
import { shot } from "./support/core-build";

for (const { width, height } of [
  { width: 390, height: 844 },
  { width: 1440, height: 900 },
]) {
  test(`the demo terminal preserves its screen across detach at ${width}px`, async ({
    page,
  }, info) => {
    const exceptions: string[] = [];
    page.on("pageerror", (error) => exceptions.push(error.message));
    await page.addInitScript(() => {
      window.ADE_RENDERER = "dom";
      const observer = new MutationObserver(() => {
        const status = document.querySelector(
          '.terminal-status[data-state="attaching"]',
        );
        if (!status) return;
        const toolbar = status.closest(".terminal-toolbar");
        const hint = document
          .querySelector(
            '.terminal-screen[data-attachment="attaching"] .terminal-empty',
          )
          ?.textContent?.trim();
        if (hint) document.documentElement.dataset.attachingHint = hint;
        if (toolbar?.querySelector("button"))
          document.documentElement.dataset.attachingWithButton = "true";
      });
      observer.observe(document, {
        childList: true,
        characterData: true,
        subtree: true,
        attributes: true,
        attributeFilter: ["data-state"],
      });
    });
    await page.setViewportSize({ width, height });
    // ADE-73: the demo terminal's link is in Настройки, «Для разработчика».
    await page.goto("./?section=settings&settings=developer");
    await page.getByRole("link", { name: "Демо-терминал" }).click();
    await expect(
      page.getByRole("heading", { name: "Демо-терминал" }),
    ).toBeVisible();

    const terminal = page.locator(".terminal-screen");
    const rows = terminal.locator(".xterm-rows");
    await expect(terminal).toHaveAttribute("data-attachment", "attached");
    await expect(terminal).toHaveAttribute("data-renderer", "dom");
    await expect(rows).toContainText("Терминал готов");
    await expect(page.locator("html")).toHaveAttribute(
      "data-attaching-hint",
      "Ждём подключения к терминалу.",
    );
    await expect(page.locator("html")).not.toHaveAttribute(
      "data-attaching-with-button",
      "true",
    );
    await expect(terminal.locator(".terminal-empty")).toHaveCount(0);
    await expect(rows).toContainText("ade ❯");
    await expect(terminal).not.toHaveAttribute("data-rows", "14");
    const before = await terminal.getAttribute("data-cols");
    await page.setViewportSize({ width: width === 390 ? 480 : 1050, height });
    await expect(terminal).not.toHaveAttribute("data-cols", before ?? "");
    await page.setViewportSize({ width, height });
    await expect(terminal).toHaveAttribute("data-cols", before ?? "");

    const input = terminal.getByRole("textbox", { name: "Ввод в терминал" });
    await input.focus();
    await page.keyboard.type("ping");
    await page.keyboard.press("Enter");
    await expect(rows).toContainText("Вы ввели: ping");
    await expect(page.getByText(/Ctrl\+Shift\+F6/)).toBeVisible();
    await page.keyboard.press("Control+Shift+F6");
    await expect(page.getByRole("button", { name: "Отключить" })).toBeFocused();

    const screen = await rows.textContent();
    await page.getByRole("button", { name: "Отключить" }).click();
    await expect(terminal).toHaveAttribute("data-attachment", "detached");
    await expect(rows).toHaveText(screen ?? "");
    await page.getByRole("button", { name: "Подключить" }).click();
    await expect(terminal).toHaveAttribute("data-attachment", "attached");
    await expect(rows).toHaveText(screen ?? "");
    expect(
      await page.evaluate(() => document.documentElement.scrollWidth),
    ).toBeLessThanOrEqual(width);

    await page.evaluate(async () => {
      await document.fonts.ready;
    });
    await shot(page, {
      path: info.outputPath(`${info.project.name}-terminal-${width}.png`),
      fullPage: true,
      animations: "disabled",
    });
    expect(exceptions).toEqual([]);
    if (width === 1440) {
      const renderer = await terminal.getAttribute("data-renderer");
      const webgl2 = await page.evaluate(() =>
        Boolean(document.createElement("canvas").getContext("webgl2")),
      );
      console.log(
        `${info.project.name} terminal renderer=${renderer}, WebGL2 context=${webgl2}`,
      );
    }
  });
}

test.describe("terminal input", () => {
  test.beforeEach(async ({ page }) => {
    await page.addInitScript(() => {
      window.ADE_RENDERER = "dom";
    });
    await page.goto("./?terminal=demo");
    await expect(page.locator(".terminal-screen")).toHaveAttribute(
      "data-attachment",
      "attached",
    );
  });

  test("Shift+Tab sends back-tab without leaving the terminal", async ({
    page,
  }) => {
    const input = page.getByRole("textbox", { name: "Ввод в терминал" });
    await input.focus();
    await page.keyboard.press("Shift+Tab");
    await expect(input).toBeFocused();
    await page.keyboard.press("Enter");
    // The demo shell displays the printable bytes of the back-tab sequence.
    await expect(page.locator(".xterm-rows")).toContainText("Вы ввели: [Z");
  });

  test("Ctrl+K opens the palette with terminal input focused", async ({
    page,
  }) => {
    const input = page.getByRole("textbox", { name: "Ввод в терминал" });
    await input.focus();
    await page.keyboard.press("Control+K");
    const palette = page.getByRole("dialog", { name: "Палитра команд" });
    await expect(palette.getByRole("combobox")).toBeFocused();
    await page.keyboard.press("Escape");
    await expect(palette).toBeHidden();
    await expect(input).toBeFocused();
  });

  test("terminal screen-reader mode is off by default and persists when enabled", async ({
    page,
  }) => {
    const tree = page.locator(".xterm-accessibility-tree");
    await expect(tree).toHaveCount(0);
    await page.goto("./?section=settings");
    const mode = page.getByRole("switch", {
      name: "Экранный диктор в терминале",
    });
    await expect(mode).not.toBeChecked();
    await mode.check();
    await page.reload();
    await expect(mode).toBeChecked();
    await page.goto("./?terminal=demo");
    await expect(tree).toHaveCount(1);
  });
});
