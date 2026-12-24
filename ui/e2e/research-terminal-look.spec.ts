// Probe, never to be merged: the pictures of ADE-463 for the PM.
import { readFileSync } from "node:fs";
import { expect, test, type Page, type TestInfo } from "@playwright/test";
import { renderSample } from "./research-terminal-render.sample";
import { shot } from "./support/core-build";

const NEW = true;

test.skip(({ browserName }) => browserName !== "chromium", "pictures");

async function terminal(
  page: Page,
  info: TestInfo,
  theme: "dark" | "light",
  name: string,
  before?: () => Promise<void>,
) {
  await page.setViewportSize({ width: 1440, height: 1100 });
  await page.addInitScript(
    ([transcript, chosen]) => {
      window.ADE_DEMO_TRANSCRIPT = transcript;
      localStorage.setItem("ade.ui.theme.v1", chosen);
    },
    [renderSample, theme] as const,
  );
  await page.goto("./?terminal=demo");
  const screen = page.locator(".terminal-screen");
  await expect(screen).toHaveAttribute("data-attachment", "attached");
  await expect(screen).toHaveAttribute("data-renderer", "webgl");
  await expect(screen.locator(".terminal-empty")).toHaveCount(0);
  await expect(screen).not.toHaveAttribute("data-cols", "32");
  await page.evaluate(() => document.fonts.ready);
  // The scrollbar goes half a second after the last line.
  await page.waitForTimeout(2000);
  await before?.();
  await shot(page, {
    path: info.outputPath(`${name}.png`),
    animations: "disabled",
  });
}

for (const theme of ["dark", "light"] as const)
  test(`the sample in ${theme}`, async ({ page }, info) => {
    await terminal(page, info, theme, `terminal-${theme}-1440`);
  });

if (NEW) {
  test("the sample in the medium weight", async ({ page }, info) => {
    const medium = readFileSync(
      new URL("./jetbrains-mono-medium.woff2", import.meta.url),
    );
    await page.route(/jetbrains-mono-regular[^/]*\.woff2/, (route) =>
      route.fulfill({ body: medium, contentType: "font/woff2" }),
    );
    await terminal(page, info, "dark", "weight-500-dark-1440");
  });

  test("the note of the size", async ({ page }, info) => {
    await terminal(page, info, "dark", "size-note-dark-1440", async () => {
      await page.getByRole("textbox", { name: "Ввод в терминал" }).focus();
      await page.keyboard.press("Control+Equal");
      await expect(page.locator(".terminal-size-note")).toBeVisible();
    });
  });

  for (const width of [390, 1440])
    test(`the settings at ${width}px`, async ({ page }, info) => {
      await page.setViewportSize({ width, height: 1000 });
      await page.goto("./?section=settings&settings=general");
      const row = page.locator(".terminal-font-setting");
      const list = row.getByRole("combobox");
      await expect(list).toBeVisible();
      await page.evaluate(() => document.fonts.ready);
      const save = (name: string) =>
        shot(page, {
          path: info.outputPath(`settings-${name}-${width}.png`),
          animations: "disabled",
        });
      await list.scrollIntoViewIfNeeded();
      await save("closed");
      await list.click();
      await save("list");
      await row.getByRole("option", { name: "Другой…" }).click();
      await row.getByRole("textbox").fill("Fira Kode");
      await row.getByRole("button", { name: "Применить" }).click();
      await expect(row.getByRole("alert")).not.toBeEmpty();
      await save("refused");
    });
}
