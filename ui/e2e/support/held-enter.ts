import { expect, type Locator, type Page } from "@playwright/test";

export const heldEnterProof = {
  annotation: {
    type: "why-engines",
    description:
      "Both engines must suppress native activation when repeated Enter reaches the focused action.",
  },
};

export async function repeatEnterOn(page: Page, button: Locator) {
  await expect(button).toBeEnabled();
  await page.evaluate(() => {
    if (document.activeElement instanceof HTMLElement)
      document.activeElement.blur();
  });
  await page.keyboard.down("Enter");
  try {
    await button.focus();
    await page.keyboard.down("Enter");
  } finally {
    await page.keyboard.up("Enter");
  }
}
