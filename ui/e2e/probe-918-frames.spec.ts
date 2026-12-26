// Probe only: the project mode and the three merge rules while the core saves them.
import { expect, test } from "@playwright/test";
import { shot } from "./support/core-build";
import { addControlCore, teamId } from "./support/control-core";
import { nothingWaits } from "./support/waiting-core";

for (const width of [390, 1440]) {
  for (const [name, section, label, choice] of [
    ["mode", ".control-project-mode", /./, /^Один агент/],
    [
      "review",
      ".merge-policy",
      "Кто проверяет",
      "Модель другого поставщика|Другая роль|Ревью не обязательно",
    ],
    ["rounds", ".merge-policy", "Кругов ревью", "круг"],
    [
      "checks",
      ".merge-policy",
      "Какие проверки нужны",
      "Только названные|Все проверки коммита|Не нужны",
    ],
  ] as const) {
    test(`frame of ${name} at ${String(width)}`, async ({ browser }, info) => {
      const context = await browser.newContext({
        locale: "ru-RU",
        viewport: { width, height: width === 390 ? 844 : 950 },
        baseURL: info.project.use.baseURL,
      });
      const page = await context.newPage();
      const { waiting, approvals } = nothingWaits();
      await addControlCore(page, {
        available: true,
        waiting,
        approvals,
        sessions: [],
        consents: [],
        branchPicker: {
          reading: {
            revision: 3,
            cut: false,
            branches: [
              {
                name: "main",
                remote: null,
                on_disk: true,
                gone: false,
                is_main: true,
                last_commit_at: 1,
              },
            ],
            remotes: [],
          },
          policy: {
            prefix: "TEAM",
            target: { branch: "main", remote: null },
            independence: "vendor",
            max_review_rounds: 2,
            handin: { pushed: false, ci: { mode: "none" } },
            ci: { mode: "none" },
            refuse_attribution: true,
            require_files_named: false,
          },
        },
      });
      await page.goto(`/?project=${teamId}&tab=settings`);
      const card = page.locator(section);
      const field = card.getByRole("combobox", { name: label }).first();
      await field.scrollIntoViewIfNeeded();
      const before = (await field.textContent()) ?? "";
      await field.click();
      const options = page.getByRole("option", { name: new RegExp(choice) });
      const other =
        (await options.count()) > 1
          ? options.filter({ hasNotText: before }).last()
          : options;
      const chosen = (await other.textContent()) ?? "";
      await other.click();
      const mark = page.getByRole("status").filter({ hasText: "Сохраняем…" });
      await expect(mark).toHaveCount(1);
      await expect(field).toBeDisabled();
      const [box, word, line, arrow] = await Promise.all(
        [
          field,
          field.locator(".dropdown-value"),
          mark,
          field.locator(".icon"),
        ].map((part) => part.boundingBox()),
      );
      const cut = await field
        .locator(".dropdown-value")
        .evaluate((element) => [element.scrollWidth, element.clientWidth]);
      console.log(
        `FRAME ${name} ${String(width)} before=${before} chosen=${chosen} shown=${(await field.textContent()) ?? ""}`,
      );
      console.log(
        `FRAME ${name} ${String(width)} ${JSON.stringify({ box, word, line, arrow, cut })}`,
      );
      await page.evaluate(() => document.fonts.ready);
      await shot(page, {
        path: info.outputPath(`ade-918-${name}-${String(width)}.png`),
        animations: "disabled",
      });
      expect(
        await page.evaluate(() => document.documentElement.scrollWidth),
      ).toBeLessThanOrEqual(width);
      expect(line!.x).toBeGreaterThanOrEqual(word!.x + word!.width);
      expect(line!.x + line!.width).toBeLessThanOrEqual(arrow!.x);
      expect(line!.y).toBeGreaterThan(box!.y);
      expect(line!.y + line!.height).toBeLessThan(box!.y + box!.height);
      await context.close();
    });
  }
}
