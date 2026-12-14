import { expect, test, type Page } from "@playwright/test";
import { shot } from "./support/core-build";

// ADE-201: the «stage» concept beside the current look. Each screen is taken
// twice on the demo data, as it is and with `?concept=stage`, at the phone
// width and at 1440, in Chromium. The PNGs (current-<screen>-<width>.png and
// concept-<screen>-<width>.png, and <variant>-limits-<width>.png for the
// limits card alone) go to the run's browser artifact. Only the
// flag may change the look: without it the document carries no concept and
// the default theme.

type Screen = {
  name: "projects" | "overview";
  path: string;
  ready: (page: Page) => Promise<void>;
};

const screens: readonly Screen[] = [
  {
    name: "projects",
    path: "/",
    ready: (page) =>
      expect(
        page.getByRole("heading", { level: 2, name: "Проекты", exact: true }),
      ).toBeVisible(),
  },
  {
    name: "overview",
    path: "/?project=demo-lotos",
    ready: (page) =>
      expect(
        page.getByRole("heading", { level: 3, name: "Ждёт вас" }),
      ).toBeVisible(),
  },
];

const variants = [
  { name: "current", flag: null, theme: "dark" },
  { name: "concept", flag: "stage", theme: "stage" },
] as const;

const sizes = [
  { width: 390, height: 844 },
  { width: 1440, height: 960 },
] as const;

function address(path: string, flag: string | null): string {
  if (!flag) return path;
  return `${path}${path.includes("?") ? "&" : "?"}concept=${flag}`;
}

for (const size of sizes) {
  const phone = size.width < 704;
  test.describe(`Concept «stage» at ${size.width}px`, () => {
    test.use({
      viewport: { width: size.width, height: size.height },
      isMobile: phone,
      hasTouch: phone,
    });

    for (const screen of screens)
      for (const variant of variants)
        test(`${variant.name} ${screen.name}`, async ({
          page,
          browserName,
        }, info) => {
          test.skip(browserName !== "chromium", "one browser draws the set");
          await page.goto(address(screen.path, variant.flag));
          await expect(page.locator("[data-ui-ready]")).toBeVisible();
          await screen.ready(page);
          await page.evaluate(async () => {
            await document.fonts.ready;
          });
          const root = page.locator("html");
          await expect(root).toHaveAttribute("data-theme", variant.theme);
          if (variant.flag)
            await expect(root).toHaveAttribute("data-concept", variant.flag);
          else await expect(root).not.toHaveAttribute("data-concept", /.*/);
          await shot(page, {
            path: info.outputPath(
              `${variant.name}-${screen.name}-${size.width}.png`,
            ),
            animations: "disabled",
            fullPage: phone,
          });
          // Round 2: the limits card on its own, for the before/after pair.
          if (screen.name === "overview")
            await shot(page.getByRole("region", { name: "Лимиты проекта" }), {
              path: info.outputPath(`${variant.name}-limits-${size.width}.png`),
              animations: "disabled",
            });
          const wide = await page.evaluate(
            () => document.documentElement.scrollWidth - window.innerWidth,
          );
          expect
            .soft(wide, "nothing wider than the window")
            .toBeLessThanOrEqual(0);
        });
  });
}
