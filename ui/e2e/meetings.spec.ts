import { expect, test } from "@playwright/test";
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
    await shot(page, {
      path: info.outputPath(`meetings-${width}.png`),
      animations: "disabled",
    });

    await panel.getByRole("button", { name: /Планирование недели/ }).click();
    await expect(transcript.getByText(/поддерживаемый файл WAV/)).toBeVisible();
  });
}
