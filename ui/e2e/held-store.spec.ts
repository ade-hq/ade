// ADE-918 (core-ipc.md 2.9): another program holds the core's database while the person changes a
// switch. The core tries the press again, and the switch shows what is saved all the time: the old
// value until the core has saved the new one, and the old one still after a final no.
import { expect, test } from "@playwright/test";
import { shot } from "./support/core-build";
import {
  addControlCore,
  releaseLanguage,
  teamId,
  workerTerminal,
} from "./support/control-core";

const text = {
  more: "Ещё действия",
  label: "Язык ответов",
  before: "Как у агента",
  after: "Русский",
  busy: "База данных adehq сейчас занята. Ничего не изменилось. Нажмите ещё раз.",
} as const;

for (const width of [390, 1440]) {
  test.describe(`a held database at ${String(width)}px`, () => {
    test.use({
      locale: "ru-RU",
      viewport: { width, height: width === 390 ? 844 : 950 },
    });

    test(
      "a switch does not jump while its press is tried again",
      {
        tag: "@webkit",
        annotation: {
          type: "why-widths",
          description:
            "the refusal and the open field share one narrow column at 390",
        },
      },
      async ({ page }, info) => {
        await addControlCore(page, {
          available: true,
          approvals: [],
          sessions: [],
          consents: [],
          holdLanguage: true,
        });
        await page.goto(
          `/?project=${teamId}&tab=terminals&terminal=${workerTerminal}`,
        );
        const header = page.locator(".project-terminals .role-tab-header");
        await header
          .getByRole("button", { name: text.more, exact: true })
          .click();
        await header
          .getByRole("group", { name: text.more, exact: true })
          .getByRole("button", { name: text.label, exact: true })
          .click();
        const field = header.locator(".answer-language-field");
        const choice = field.getByRole("combobox");
        const frame = async (name: string) => {
          await page.evaluate(() => document.fonts.ready);
          expect(
            await page.evaluate(() => document.documentElement.scrollWidth),
          ).toBeLessThanOrEqual(width);
          await shot(page, {
            path: info.outputPath(`ade-918-${name}-${String(width)}.png`),
            animations: "disabled",
          });
        };
        // Everything that the switch shows from here on, each value once in a row.
        await choice.evaluate((element) => {
          const shown = [element.textContent];
          new MutationObserver(() => {
            const now = element.textContent;
            if (now !== shown.at(-1)) shown.push(now);
          }).observe(element, {
            childList: true,
            characterData: true,
            subtree: true,
          });
          Object.assign(window, { ADE_918_SHOWN: shown });
        });
        const shown = () =>
          page.evaluate(
            () =>
              (window as unknown as { ADE_918_SHOWN: string[] }).ADE_918_SHOWN,
          );
        const press = async () => {
          await choice.click();
          await field
            .getByRole("option", { name: text.after, exact: true })
            .click();
          await expect(choice).toBeDisabled();
        };

        await expect(choice).toHaveText(text.before);
        await frame("1-before");

        // A read goes ahead of the press and brings the value that is saved.
        await press();
        expect(await releaseLanguage(page, "read")).toBe(true);
        await expect(choice).toBeDisabled();
        await expect(choice).toHaveText(text.before);
        await frame("2-tried-again");

        expect(await releaseLanguage(page, "locked")).toBe(true);
        await expect(page.getByRole("alert")).toContainText(text.busy);
        await expect(choice).toBeEnabled();
        await expect(choice).toHaveText(text.before);
        await frame("3-final-no");
        expect(await shown()).toEqual([text.before]);

        await press();
        expect(await releaseLanguage(page, "read")).toBe(true);
        expect(await releaseLanguage(page)).toBe(true);
        await expect(choice).toHaveText(text.after);
        await expect(choice).toBeEnabled();
        await expect(page.getByRole("alert")).toHaveCount(0);
        await frame("4-saved");
        expect(await shown()).toEqual([text.before, text.after]);
      },
    );
  });
}
