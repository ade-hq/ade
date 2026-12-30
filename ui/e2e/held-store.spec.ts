// ADE-918 (core-ipc.md 2.9): another program holds the core's database while the person changes a
// switch. The core tries the press again. The switch shows the choice from the press on, greyed until
// it is saved, and goes back once, with the reason under it, after a final no. Nothing moves meanwhile.
import { expect, test } from "@playwright/test";
import { shot } from "./support/core-build";
import {
  addControlCore,
  releaseLanguage,
  roles,
  workerRole,
  teamId,
  workerTerminal,
} from "./support/control-core";

const text = {
  more: "Ещё действия",
  label: "Язык общения с вами",
  before: "Русский, как в интерфейсе",
  after: "Русский",
  saving: "Сохраняем…",
  busy: "База данных adehq сейчас занята. Ничего не изменилось. Нажмите ещё раз.",
} as const;

for (const [width, height] of [
  [390, 844],
  // The smallest window of the app.
  [800, 600],
  [1440, 950],
] as const) {
  test.describe(`a held database at ${String(width)}px`, () => {
    test.use({
      locale: "ru-RU",
      viewport: { width, height },
    });

    test(
      "a switch does not jump while its press is tried again",
      {
        tag: "@webkit",
        annotation: {
          type: "why-widths",
          description:
            "the refusal and the open field share one narrow column at 390 and a low window at 800",
        },
      },
      async ({ page }, info) => {
        await addControlCore(page, {
          available: true,
          approvals: [],
          sessions: [],
          consents: [],
          holdLanguage: true,
          roles: roles.map((role) =>
            role.id === workerRole
              ? { ...role, control: { ...role.control!, set: "pm" } }
              : role,
          ),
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
        const top = async () => (await field.boundingBox())!.y;
        const saving = field.getByRole("status");
        const press = async () => {
          await choice.click();
          await field
            .getByRole("option", { name: text.after, exact: true })
            .click();
          await expect(choice).toBeDisabled();
          await expect(choice).toHaveText(text.after);
        };

        await expect(choice).toHaveText(text.before);
        await frame("1-before");

        // A read goes ahead of the press and brings the value that is saved.
        await press();
        const before = await field.boundingBox();
        expect(await releaseLanguage(page, "read")).toBe(true);
        await expect(saving).toHaveText(text.saving);
        await expect(choice).toBeDisabled();
        await expect(choice).toHaveText(text.after);
        // The line for saving stands inside the field, on its middle line, between word and arrow.
        const [box, word, mark, arrow] = (await Promise.all(
          [
            choice,
            choice.locator(".dropdown-value"),
            saving,
            choice.locator(".icon"),
          ].map((part) => part.boundingBox()),
        )) as { x: number; y: number; width: number; height: number }[];
        expect(mark!.y).toBeGreaterThan(box!.y);
        expect(mark!.y + mark!.height).toBeLessThan(box!.y + box!.height);
        expect(
          Math.abs(mark!.y + mark!.height / 2 - box!.y - box!.height / 2),
        ).toBeLessThanOrEqual(1);
        expect(mark!.x).toBeGreaterThan(word!.x + word!.width);
        expect(mark!.x + mark!.width).toBeLessThan(arrow!.x);
        await frame("2-tried-again");
        expect(await field.boundingBox()).toEqual(before);

        expect(await releaseLanguage(page, "locked")).toBe(true);
        const reason = page.getByText(text.busy, { exact: true });
        await expect(reason).toBeInViewport({ ratio: 1 });
        // That does not see what lies over the words: the open panel covered them at 800x600.
        expect(
          await reason.evaluate((element) => {
            const words = document.createRange();
            words.selectNodeContents(element);
            const lines = [...words.getClientRects()];
            return [lines[0]!, lines.at(-1)!].map(
              ({ left, top, width, height }) =>
                document.elementFromPoint(
                  left + width / 2,
                  top + height / 2,
                ) === element,
            );
          }),
        ).toEqual([true, true]);
        // `reason` is one element, so the page does not say it a second time.
        await expect(
          header.getByRole("dialog").getByRole("alert"),
        ).toContainText(text.busy);
        await expect(page.getByRole("alert")).toHaveCount(1);
        await expect(saving).toHaveCount(0);
        await expect(choice).toBeEnabled();
        await expect(choice).toHaveText(text.before);
        await frame("3-final-no");
        expect(await shown()).toEqual([text.before, text.after, text.before]);
        expect(await top()).toBe(before!.y);

        await press();
        expect(await releaseLanguage(page, "read")).toBe(true);
        expect(await releaseLanguage(page)).toBe(true);
        await expect(choice).toHaveText(text.after);
        await expect(choice).toBeEnabled();
        await expect(page.getByRole("alert")).toHaveCount(0);
        await frame("4-saved");
        expect(await top()).toBe(before!.y);
        expect(await shown()).toEqual([
          text.before,
          text.after,
          text.before,
          text.after,
        ]);
      },
    );
  });
}
