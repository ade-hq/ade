
import { shot } from "./support/core-build";

for (const [width, height] of [[390, 844], [800, 600], [1200, 900]] as const) {
  test(`ADE-929 Russian frames at ${width}`, { tag: "@webkit" }, async ({ browser }, info) => {
    const context = await browser.newContext({ viewport: { width, height } });
    const opening = await context.newPage();
    const warned = await context.newPage();
    const frame = async (page: Page, state: string) => {
      await page.evaluate(() => document.fonts.ready.then(() => undefined));
      await expect(page.getByText("Не удалось подключить терминал.", { exact: true })).toHaveCount(0);
      await shot(page, {
        path: info.outputPath(`ade-929-ru-${width}-${state}.png`),
        animations: "disabled",
      });
    };
    try {
      await open(opening, teamTab, { ...unverified, reason: "no_source" });
      await expect(opening.locator(".role-tab-header").filter({ visible: true })).toBeVisible();
      await expect(opening.getByText(title, { exact: true })).toHaveCount(0);
      await frame(opening, "codex-first-turn");

      await open(warned, teamTab, unverified);
      const header = warned.locator(".role-tab-header").filter({ visible: true });
      await expect(header).toBeVisible();
      if (width === 800) await header.getByRole("button", { name: "Об агенте" }).click();
      const warning = header.locator(`.role-launch${notice}`);
      await expect(warning).toContainText(title);
      await expect(warning.getByRole("button", { name: openTab })).toHaveCount(0);
      await frame(warned, "no-report");

      const worker = roles.find((role) => role.id === workerRole)!;
      await publishRole(warned, {
        ...worker,
        control: {
          ...worker.control!,
          launch: {
            generation: unverified.generation,
            state: "brief_running",
            evidence: "usage",
            spawned_at: unverified.spawned_at,
            at: unverified.at,
          },
        },
      });
      await expect(warning).toHaveCount(0);
      await frame(warned, "confirmed");
    } finally {
      await context.close();
    }
  });
}
