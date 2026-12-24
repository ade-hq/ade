// ADE-463: the font of terminals, chosen in the general settings of a device.
import { expect, test } from "@playwright/test";

test("a terminal font is taken only where it is seen and even", async ({
  page,
  browserName,
}) => {
  test.skip(browserName !== "chromium", "the check itself is in look.test.ts");
  await page.setViewportSize({ width: 1440, height: 1000 });
  await page.goto("./?section=settings&settings=general");
  const row = page.locator(".terminal-font-setting");
  const list = row.getByRole("combobox", { name: "Шрифт терминала" });
  await expect(list).toHaveText("JetBrains Mono (обычный)");

  // The fonts of the hosted browser image: Liberation, not Menlo.
  await list.click();
  const found = row.getByRole("option", { name: "Liberation Mono" });
  await expect(found.locator(".dropdown-option-label")).toHaveCSS(
    "font-family",
    '"Liberation Mono", monospace',
  );
  await expect(row.getByRole("option", { name: "Menlo" })).toHaveCount(0);

  await row.getByRole("option", { name: "Другой…" }).click();
  const field = row.getByRole("textbox", { name: "Шрифт терминала" });
  const apply = row.getByRole("button", { name: "Применить" });
  const saved = () =>
    page.evaluate(() => localStorage.getItem("ade.ui.terminal-font.v1"));
  await field.fill("No Such Mono");
  await apply.click();
  await expect(row.getByRole("alert")).toHaveText(
    "adehq не видит шрифт «No Such Mono» на этом устройстве. Проверьте название.",
  );
  await field.fill("Liberation Sans");
  await apply.click();
  await expect(row.getByRole("alert")).toHaveText(
    "У шрифта «Liberation Sans» буквы разной ширины, строки в терминале разъедутся. Выберите моноширинный.",
  );
  expect(await saved()).toBeNull();

  // A font the list does not have keeps the field that names it.
  await page.evaluate(async () => {
    const face = new FontFace("Unlisted Mono", 'local("Liberation Mono")');
    document.fonts.add(await face.load());
  });
  await field.fill("Unlisted Mono");
  await apply.click();
  await expect(row.getByRole("alert")).toHaveCount(0);
  await expect(field).toHaveValue("Unlisted Mono");
  await expect(list).toHaveText("Другой…");
  expect(await saved()).toBe("Unlisted Mono");

  // One the list has goes back to the list, as it looks after a reload.
  await field.fill("liberation mono");
  await apply.click();
  await expect(field).toHaveCount(0);
  await expect(list).toHaveText("Liberation Mono");
  await expect(list).toBeFocused();
  expect(await saved()).toBe("Liberation Mono");
  await page.reload();
  await expect(list).toHaveText("Liberation Mono");
});
