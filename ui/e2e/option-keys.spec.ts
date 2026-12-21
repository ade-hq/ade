// Mac-2: the Option key in a terminal on a Mac (platform.md 8). The browser
// here says it runs on a Mac before the page loads, and the demo shell shows
// the printable bytes of what the terminal sent.
import { expect, test, type Page } from "@playwright/test";

const switchName = "Option как Meta в терминале";

async function onMac(page: Page) {
  await page.addInitScript(() => {
    window.ADE_RENDERER = "dom";
    Object.defineProperty(navigator, "platform", { get: () => "MacIntel" });
    Object.defineProperty(navigator, "userAgentData", {
      get: () => ({ platform: "macOS" }),
    });
  });
}

/** Presses a key in the demo shell and returns the line the shell then read. */
async function lineAfter(page: Page, key: string) {
  await page.goto("./?terminal=demo");
  await expect(page.locator(".terminal-screen")).toHaveAttribute(
    "data-attachment",
    "attached",
  );
  await page.getByRole("textbox", { name: "Ввод в терминал" }).focus();
  await page.keyboard.press(key);
  await page.keyboard.type("+end");
  await page.keyboard.press("Enter");
  const rows = page.locator(".xterm-rows");
  const answer = /Вы ввели:\s(.*?)\+end/;
  await expect(rows).toContainText(answer);
  return answer.exec((await rows.textContent()) ?? "")?.[1];
}

test("Option with an arrow moves by word on a Mac", async ({ page }) => {
  await onMac(page);
  expect(await lineAfter(page, "Alt+ArrowLeft")).toBe("b");
  expect(await lineAfter(page, "Alt+ArrowRight")).toBe("f");
});

test("Option as Meta is off by default and applies when enabled", async ({
  page,
}) => {
  await onMac(page);
  expect(await lineAfter(page, "Alt+d")).toBe("");
  await page.goto("./?section=settings");
  const option = page.getByRole("switch", { name: switchName });
  await expect(option).not.toBeChecked();
  await option.check();
  await page.reload();
  await expect(option).toBeChecked();
  expect(await lineAfter(page, "Alt+d")).toBe("d");
});

test("Option as Meta is offered on a Mac only", async ({ page }) => {
  await page.goto("./?section=settings");
  await expect(
    page.getByRole("switch", { name: "Экранный диктор в терминале" }),
  ).toBeVisible();
  await expect(page.getByRole("switch", { name: switchName })).toHaveCount(0);
});
