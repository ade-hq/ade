import type { Locator } from "@playwright/test";

/** How far each button's words stand from its middle, in CSS pixels. */
export function offCentre(buttons: Locator): Promise<number[]> {
  return buttons.evaluateAll((elements) =>
    elements.map((element) => {
      const range = document.createRange();
      range.selectNodeContents(element);
      const words = range.getBoundingClientRect();
      const box = element.getBoundingClientRect();
      return Math.abs(words.left + words.right - box.left - box.right) / 2;
    }),
  );
}
