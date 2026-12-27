import { expect, test } from "@playwright/test";
import { openFullLimit } from "./support/full-limit";
import { shot } from "./support/core-build";

for (const width of [390, 1200]) {
  for (const language of ["ru", "en"] as const) {
    for (const paid of [false, true]) {
      const name = `${width}-${language}-${paid ? "extra-charges" : "plain"}`;
      test(
        `confirmation frame ${name}`,
        { tag: "@webkit" },
        async ({ page }) => {
          const { dialog, text, press } = await openFullLimit(
            page,
            width,
            language,
            paid,
          );
          await expect(dialog).toBeInViewport({ ratio: 1 });
          await shot(page, { path: `artifacts/ade-1000/${name}.png` });
          await dialog
            .getByRole("button", { name: text.resume, exact: true })
            .click();
          await expect(dialog).toHaveCount(0);
          await expect(press).toHaveCount(0);
          await shot(page, { path: `artifacts/ade-1000/${name}-resumed.png` });
        },
      );
    }
  }
}
