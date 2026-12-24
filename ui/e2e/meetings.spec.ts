import { expect, type Locator, test } from "@playwright/test";
import { shot } from "./support/core-build";

for (const width of [390, 1024, 1200, 1440]) {
  test(`reads a speaker-labelled meeting at ${width}px`, async ({
    page,
  }, info) => {
    await page.setViewportSize({ width, height: width === 390 ? 844 : 900 });
    await page.goto("/");
    const projects = page.getByRole("list", { name: "Список проектов" });
    await projects.getByRole("link", { name: "Гранит", exact: true }).click();
    const tab = page.getByRole("tab", { name: "Встречи", exact: true });
    await tab.click();
    await expect(tab).toHaveAttribute("aria-selected", "true");
    if (width > 390) await expect(projects).toBeVisible();

    const panel = page.getByRole("tabpanel", { name: "Встречи", exact: true });
    const transcript = panel.getByRole("article");
    const deleteMenu = transcript.getByRole("button", {
      name: "Удалить",
      exact: true,
    });
    const choices = transcript.getByRole("group", {
      name: "Удалить",
      exact: true,
    });
    const deleteAudio = choices.getByRole("button", {
      name: "Запись",
      exact: true,
    });
    const deleteTranscript = choices.getByRole("button", {
      name: "Расшифровку",
      exact: true,
    });
    const remove = choices.getByRole("button", {
      name: "Встречу",
      exact: true,
    });
    await expect(
      panel.getByRole("button", { name: "Импортировать запись", exact: true }),
    ).toBeEnabled();
    await expect(
      transcript.getByText("14 дек., 10:00", { exact: true }),
    ).toBeVisible();
    await expect(
      transcript.getByText("2 участника, у каждого своя запись", {
        exact: true,
      }),
    ).toBeVisible();
    await expect(
      transcript.getByRole("heading", { name: "Расшифровка" }),
    ).toBeVisible();
    await expect(
      transcript.getByText("Руководитель проекта").first(),
    ).toBeVisible();
    await expect(transcript.getByText("00:00–00:04")).toBeVisible();
    await expect(panel.getByRole("alert")).toHaveCount(0);
    expect(
      await panel.evaluate((element) => element.scrollWidth),
    ).toBeLessThanOrEqual(
      await panel.evaluate((element) => element.clientWidth),
    );
    if (width >= 1200) {
      const list = await panel
        .getByRole("list", { name: "Записи встреч" })
        .boundingBox();
      const detail = await transcript.boundingBox();
      if (!list || !detail) throw new Error("Meeting list or detail is absent");
      expect(list.x + list.width).toBeLessThanOrEqual(detail.x);
      expect(list.y).toBe(detail.y);
    }
    await shot(page, {
      path: info.outputPath(`meetings-${width}.png`),
      animations: "disabled",
    });

    await deleteMenu.press("Enter");
    await expect(deleteMenu).toHaveAttribute("aria-expanded", "true");
    await expect(deleteAudio).toBeVisible();
    await expect(deleteTranscript).toBeVisible();
    await expect(remove).toBeVisible();
    if (width === 1200) {
      await shot(page, {
        path: info.outputPath("meetings-delete-menu-1200.png"),
        animations: "disabled",
      });
    }
    await page.keyboard.press("Tab");
    await expect(deleteAudio).toBeFocused();
    await page.keyboard.press("Escape");
    await expect(choices).toBeHidden();
    await expect(deleteMenu).toBeFocused();

    for (const [action, name] of [
      [deleteAudio, "Удалить запись"],
      [deleteTranscript, "Удалить расшифровку"],
    ] as const) {
      await deleteMenu.click();
      await action.click();
      const confirm = transcript.getByRole("group", { name, exact: true });
      await expect(
        confirm.getByRole("button", { name, exact: true }),
      ).toBeEnabled();
      await confirm
        .getByRole("button", { name: "Отмена", exact: true })
        .click();
      await expect(deleteMenu).toBeFocused();
      await deleteMenu.click();
      await expect(action).toBeVisible();
      await deleteMenu.click();
    }

    const actions = transcript.getByRole("button", {
      name: "Действия с фрагментом в 00:00",
    });
    await actions.click();
    await transcript
      .getByRole("button", { name: "Переименовать говорящего" })
      .click();
    const rename = page.getByRole("dialog", {
      name: "Переименовать говорящего",
    });
    await rename.getByRole("textbox", { name: "Имя говорящего" }).fill("Анна");
    await shot(page, {
      path: info.outputPath(`meetings-rename-${width}.png`),
      animations: "disabled",
    });
    await rename.getByRole("button", { name: "Сохранить" }).click();
    await expect(rename).toHaveCount(0);
    await expect(actions).toBeFocused();
    await expect(transcript.getByText("Анна", { exact: true })).toHaveCount(2);
    await expect(
      transcript.getByText("Разработчик", { exact: true }),
    ).toHaveCount(2);

    await actions.click();
    await transcript
      .getByRole("button", { name: "Изменить текст фрагмента" })
      .click();
    const edit = page.getByRole("dialog", { name: "Изменить текст фрагмента" });
    const edited = "Сборка готова. Проверяем версию для телефона.";
    await edit.getByRole("textbox", { name: "Текст фрагмента" }).fill(edited);
    await edit.getByRole("button", { name: "Сохранить" }).click();
    const original = transcript.getByRole("checkbox", {
      name: "Показать исходный текст",
    });
    const machine = transcript.getByText(
      "Десктопная сборка готова к проверке. Что осталось в версии для телефона?",
      { exact: true },
    );
    const corrected = transcript.getByText(edited, { exact: true });
    await expect(corrected).toBeVisible();
    await expect(machine).toHaveCount(0);
    await shot(page, {
      path: info.outputPath(`meetings-edited-${width}.png`),
      animations: "disabled",
    });
    await original.check();
    await expect(machine).toBeVisible();
    await expect(corrected).toHaveCount(0);
    await expect(transcript.getByText("Анна", { exact: true })).toHaveCount(2);
    await shot(page, {
      path: info.outputPath(`meetings-original-${width}.png`),
      animations: "disabled",
    });
    await original.uncheck();
    await expect(corrected).toBeVisible();

    await panel.getByRole("button", { name: /Планирование недели/ }).click();
    await expect(
      transcript.getByText(/WAV PCM 16 бит, моно или стерео, от 8 до 48 кГц/),
    ).toBeVisible();
    const retry = transcript.getByRole("button", {
      name: "Повторить",
      exact: true,
    });
    await expect(retry).toBeEnabled();
    await deleteMenu.click();
    await expect(remove).toBeEnabled();
    await deleteMenu.click();
    await shot(page, {
      path: info.outputPath(`meetings-failed-${width}.png`),
      animations: "disabled",
    });

    await retry.click();
    const dialog = page.getByRole("dialog", { name: "Импортировать запись" });
    await expect(
      dialog.getByRole("textbox", { name: "Название встречи" }),
    ).toHaveValue("Планирование недели");
    await dialog.getByRole("button", { name: "Отмена", exact: true }).click();

    for (const title of ["Планирование недели", "Готовность к выпуску"]) {
      await expect(
        transcript.getByRole("heading", { name: title, exact: true }),
      ).toBeVisible();
      await deleteMenu.click();
      await remove.click();
      await transcript
        .getByRole("group", { name: "Удалить встречу", exact: true })
        .getByRole("button", { name: "Удалить встречу", exact: true })
        .click();
    }
    await expect(
      panel.getByText("Записей пока нет.", { exact: true }),
    ).toBeVisible();
    await expect(
      panel.getByText(
        "Запись созвона: один файл или по файлу на участника. Расшифровка делается на этом компьютере.",
        { exact: true },
      ),
    ).toBeVisible();
    await expect(
      panel.getByRole("button", { name: "Импортировать запись", exact: true }),
    ).toHaveCount(1);
    await shot(page, {
      path: info.outputPath(`meetings-empty-${width}.png`),
      animations: "disabled",
    });
  });
}

for (const theme of ["light", "dark"] as const) {
  for (const width of [390, 1440]) {
    // ADE-608: a row is a card, so its frame is a card's quiet one.
    test(`the rows of the meetings list in ${theme} at ${width}px`, async ({
      page,
    }, info) => {
      await page.emulateMedia({ colorScheme: theme });
      await page.setViewportSize({ width, height: width === 390 ? 844 : 900 });
      await page.goto("/");
      await page
        .getByRole("list", { name: "Список проектов" })
        .getByRole("link", { name: "Гранит", exact: true })
        .click();
      await page.getByRole("tab", { name: "Встречи", exact: true }).click();
      await expect(page.locator("html")).toHaveAttribute("data-theme", theme);
      const list = page.getByRole("list", { name: "Записи встреч" });
      const row = list.locator('button[aria-pressed="false"]').first();
      await row.scrollIntoViewIfNeeded();
      await shot(page, {
        path: info.outputPath(`meetings-rows-ru-${width}-${theme}.png`),
        animations: "disabled",
      });

      /** A token's colour as the browser computes it in the list. */
      const token = (name: string) =>
        list.evaluate((element, name) => {
          const probe = document.createElement("li");
          probe.style.color = `var(${name})`;
          element.append(probe);
          const { color } = getComputedStyle(probe);
          probe.remove();
          return color;
        }, name);
      await expect(row).toHaveCSS(
        "border-top-color",
        await token("--glass-edge"),
      );
      const selected = list.locator('button[aria-pressed="true"]');
      await expect(selected).toHaveCSS(
        "border-top-color",
        await token("--accent"),
      );

      /** A row's ground once its fade has ended. */
      const ground = (button: Locator) =>
        button.evaluate(async (element) => {
          await Promise.all(
            element.getAnimations().map((animation) => animation.finished),
          );
          return getComputedStyle(element).backgroundColor;
        });
      // ADE-626: the pointer changes the ground of a row to select, and leaves
      // the selected row its own.
      const [other, own] = [await ground(row), await ground(selected)];
      await row.hover();
      await expect(
        list.locator('button[aria-pressed="false"]:hover'),
      ).toHaveCount(1);
      expect(await ground(row)).not.toBe(other);
      await selected.hover();
      await expect(
        list.locator('button[aria-pressed="true"]:hover'),
      ).toHaveCount(1);
      expect(await ground(selected)).toBe(own);
    });
  }
}

/** WCAG contrast of two colours, each as red, green and blue. */
function contrast(a: number[], b: number[]): number {
  const luminance = (colour: number[]) => {
    const [r = 0, g = 0, b = 0] = colour.map((channel) => {
      const value = channel / 255;
      return value <= 0.04045
        ? value / 12.92
        : ((value + 0.055) / 1.055) ** 2.4;
    });
    return 0.2126 * r + 0.7152 * g + 0.0722 * b;
  };
  const [dark = 0, light = 0] = [luminance(a), luminance(b)].sort(
    (one, other) => one - other,
  );
  return (light + 0.05) / (dark + 0.05);
}

/** Every opaque colour in a computed value: one, or a gradient's stops. */
const colours = (value: string) =>
  [...value.matchAll(/rgb\((\d+), (\d+), (\d+)\)/g)].map((found) =>
    found.slice(1).map(Number),
  );

// ADE-626: the glass of the pills beside it took the main button's gradient
// and left its white text on a pale ground.
test("the main button of the meetings keeps its ground and reads in light", async ({
  page,
}, info) => {
  await page.emulateMedia({ colorScheme: "light" });
  for (const width of [390, 1440]) {
    await page.setViewportSize({ width, height: width === 390 ? 844 : 900 });
    await page.goto("/");
    await page
      .getByRole("list", { name: "Список проектов" })
      .getByRole("link", { name: "Гранит", exact: true })
      .click();
    await page.getByRole("tab", { name: "Встречи", exact: true }).click();
    await expect(page.locator("html")).toHaveAttribute("data-theme", "light");
    const main = page.getByRole("button", {
      name: "Импортировать запись",
      exact: true,
    });
    await expect(main).toBeEnabled();
    const { gradient, text } = await main.evaluate((element) => {
      const probe = document.createElement("i");
      probe.style.background = "var(--accent-gradient)";
      element.append(probe);
      const gradient = getComputedStyle(probe).backgroundImage;
      probe.remove();
      return { gradient, text: getComputedStyle(element).color };
    });
    await expect(main).toHaveCSS("background-image", gradient);
    const [letters = []] = colours(text);
    const stops = colours(gradient);
    expect(stops.length).toBeGreaterThanOrEqual(2);
    for (const stop of stops)
      expect(contrast(letters, stop)).toBeGreaterThanOrEqual(4.5);

    // A meeting that failed has a main button of its own.
    await page.getByRole("button", { name: /Планирование недели/ }).click();
    const retry = page
      .getByRole("article")
      .getByRole("button", { name: "Повторить", exact: true });
    await expect(retry).toHaveCSS("background-image", gradient);
    await shot(page, {
      path: info.outputPath(`meetings-main-button-ru-${width}-light.png`),
      animations: "disabled",
    });

    await main.hover();
    await expect(main).toHaveCSS("background-image", gradient);
  }
});
