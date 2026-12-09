import { expect, test } from "@playwright/test";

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
    });
    await page.setViewportSize({ width, height });
    await page.goto("./");
    await page.getByRole("link", { name: "Демо-терминал" }).click();
    await expect(
      page.getByRole("heading", { name: "Демо-терминал" }),
    ).toBeVisible();

    const terminal = page.locator(".terminal-screen");
    const rows = terminal.locator(".xterm-rows");
    await expect(terminal).toHaveAttribute("data-attachment", "attached");
    await expect(terminal).toHaveAttribute("data-renderer", "dom");
    await expect(rows).toContainText("Терминал готов");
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
    await page.keyboard.press("Shift+Tab");
    await expect(input).not.toBeFocused();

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
    await page.screenshot({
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
