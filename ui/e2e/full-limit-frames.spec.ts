import { expect, test } from "@playwright/test";
import { openFullLimit } from "./support/full-limit";
import { shot } from "./support/core-build";

test.use({ timezoneId: "Asia/Bangkok" });

for (const width of [390, 1200]) {
  const name = `${width}-ru-extra-charges-long-name`;
  test(`confirmation frame ${name}`, { tag: "@webkit" }, async ({ page }) => {
    await page.clock.setFixedTime(new Date("2026-12-27T01:00:00.000Z"));
    const { dialog, text, press } = await openFullLimit(
      page,
      width,
      "ru",
      true,
      {
        name: "Claude Code, разработка и проверка нового кабинета для команды поддержки",
        resetAt: "2026-12-31T01:00:00.000Z",
        formattedReset: "31 декабря, 08:00",
      },
    );
    await expect(dialog).toBeInViewport({ ratio: 1 });
    await shot(page, { path: `artifacts/ade-1000/${name}.png` });
    await dialog
      .getByRole("button", { name: text.resume, exact: true })
      .click();
    await expect(dialog).toHaveCount(0);
    await expect(press).toHaveCount(0);
    await shot(page, { path: `artifacts/ade-1000/${name}-resumed.png` });
  });
}
