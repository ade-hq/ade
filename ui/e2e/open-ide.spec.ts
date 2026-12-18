import { expect, test } from "@playwright/test";
import { shot } from "./support/core-build";

const editors = [
  { id: "code", label: "Visual Studio Code" },
  { id: "codium", label: "VSCodium" },
  { id: "zed", label: "Zed" },
  { id: "idea", label: "IntelliJ IDEA" },
  { id: "kate", label: "Kate" },
  { id: "system", label: "xdg-open" },
];

for (const locale of ["en-US", "ru-RU"]) {
  for (const viewport of [
    { width: 390, height: 844 },
    { width: 1024, height: 768 },
    { width: 1200, height: 800 },
    { width: 1440, height: 900 },
  ]) {
    test.describe(`Open in IDE at ${viewport.width}px in ${locale}`, () => {
      test.use({ viewport, locale });

      test("desktop header, Code and Editor setting", async ({
        page,
      }, info) => {
        await page.addInitScript(
          ({ locale, editors }) => {
            Object.assign(window, {
              isTauri: true,
              __ADE_DESKTOP__: {
                locale,
                ownFrame: true,
                editorSupported: true,
              },
              __TAURI_INTERNALS__: {
                async invoke(command: string) {
                  if (command === "editor_options") return editors;
                  if (command === "window_maximized") return false;
                  return null;
                },
              },
            });
          },
          { locale, editors },
        );
        const label = locale === "ru-RU" ? "Открыть в IDE" : "Open in IDE";
        const editor = locale === "ru-RU" ? "Редактор" : "Editor";
        await page.goto("/?data=demo&project=demo-lotos&tab=overview");
        const header = page.locator(".project-head-ide");
        await expect(header).toBeVisible();
        await expect(header).toHaveText(label);
        if (viewport.width >= 1024)
          await expect(page.locator("#projects")).toBeVisible();
        if (viewport.width >= 1200)
          await expect(page.locator(".workspace > .sections")).toBeVisible();
        await page.evaluate(async () => {
          await document.fonts.ready;
        });
        const tabs = page.locator(".project-tabs");
        if (viewport.width >= 1024) {
          const title = page.locator(".project-head-title");
          await expect
            .poll(
              async () => {
                const [heading, action, row] = await Promise.all([
                  title.boundingBox(),
                  header.boundingBox(),
                  tabs.boundingBox(),
                ]);
                if (!heading || !action || !row) return false;
                return (
                  Math.abs(
                    heading.y +
                      heading.height / 2 -
                      (action.y + action.height / 2),
                  ) <= 1 &&
                  action.x >= heading.x + heading.width - 1 &&
                  row.y >= action.y + action.height - 1
                );
              },
              {
                message:
                  "Open in IDE shares the project title row above the tabs",
              },
            )
            .toBe(true);
        }
        if (viewport.width >= 1200) {
          await expect
            .poll(() =>
              tabs.evaluate((row) => row.scrollWidth - row.clientWidth),
            )
            .toBeLessThanOrEqual(1);
          await expect(tabs.locator("[data-clipped]")).toHaveCount(0);
        }
        await shot(page, {
          path: info.outputPath(
            `ade-268-${locale}-${viewport.width}-header.png`,
          ),
          animations: "disabled",
        });

        await header.click();
        const dialog = page.getByRole("dialog");
        await expect(dialog).toBeVisible();
        await dialog.getByRole("combobox", { name: editor }).click();
        await dialog
          .getByRole("option", { name: "Visual Studio Code" })
          .click();
        await dialog.getByRole("button", { name: label }).click();
        await expect(dialog).toHaveCount(0);

        await tabs.getByRole("tab", { name: /^(Code|Код)$/ }).click();
        const code = page.getByRole("tabpanel", { name: /^(Code|Код)$/ });
        const target = locale === "ru-RU" ? "Папка проекта" : "Project folder";
        await expect(header).toHaveCount(0);
        await expect(
          code.getByRole("button", {
            name: `${label} · ${target}`,
            exact: true,
          }),
        ).toBeVisible();
        await expect(
          page.getByRole("button", { name: /^(Open in IDE|Открыть в IDE)/ }),
        ).toHaveCount(1);
        await shot(page, {
          path: info.outputPath(`ade-268-${locale}-${viewport.width}-code.png`),
          animations: "disabled",
        });

        await page.goto("/?data=demo&section=settings&settings=general");
        const field = page.getByRole("combobox", { name: editor });
        await expect(field).toContainText("Visual Studio Code");
        await field.click();
        await expect(page.getByRole("option", { name: "Zed" })).toBeVisible();
        await page.evaluate(async () => {
          await document.fonts.ready;
        });
        const popup = page.locator(".editor-setting .dropdown-popup");
        await expect
          .poll(
            async () => {
              const [trigger, list] = await Promise.all([
                field.boundingBox(),
                popup.boundingBox(),
              ]);
              if (!trigger || !list) return false;
              return (
                Math.abs(list.x - trigger.x) <= 1 &&
                Math.abs(list.x + list.width - (trigger.x + trigger.width)) <=
                  1 &&
                list.y >= trigger.y + trigger.height
              );
            },
            {
              message: "The editor list opens under and aligns with the field",
            },
          )
          .toBe(true);
        await shot(page, {
          path: info.outputPath(
            `ade-268-${locale}-${viewport.width}-editor.png`,
          ),
          animations: "disabled",
        });
      });
    });
  }
}

test("phone browser omits the editor setting and both launch buttons", async ({
  page,
}) => {
  await page.setViewportSize({ width: 390, height: 844 });
  await page.goto("/?project=demo-lotos&tab=code");
  await expect(
    page.getByRole("tabpanel", { name: /^(Code|Код)$/ }),
  ).toBeVisible();
  await expect(
    page.getByRole("button", {
      name: /^(Open in IDE|Открыть в IDE)/,
      includeHidden: true,
    }),
  ).toHaveCount(0);
  await page.goto("/?section=settings&settings=general");
  await expect(
    page.locator('.settings-section[data-settings="general"]'),
  ).toBeVisible();
  await expect(page.locator(".editor-setting")).toHaveCount(0);
});
