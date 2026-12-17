// ADE-274 (recovery.md, owner policy): the owner opens «Восстановление» from
// a role's menu, reads where its recovery stands, turns the switches on, picks
// who brings the role back and saves; the window sends one
// `role.recovery.set` with the revision it showed. Taking a role back from a
// launcher outside adehq waits for the owner's word that it is off and
// drained. Captured in Russian and English at the four widths, with nothing
// cut off or scrolled sideways.
import { expect, test, type Page } from "@playwright/test";
import { shot } from "./support/core-build";
import {
  addControlCore,
  ahead,
  ago,
  controlRequests,
  teamId,
  workerRole,
  workerTerminal,
} from "./support/control-core";

const labels = {
  ru: {
    locale: "ru-RU",
    more: "Ещё действия",
    menu: "Восстановление",
    form: "Восстановление без вас",
    waiting: "Ждёт сброса лимита",
    crash: "После сбоя",
    authority: "Кто возвращает роль",
    ade: "adehq",
    outside: "Запуск вне adehq",
    drained:
      "Запуск вне adehq и его перезапуск после сбоев выключены, уже начатые ими запуски закончились, и все запущенные ими процессы этой роли завершились",
    save: "Сохранить",
  },
  en: {
    locale: "en-US",
    more: "More actions",
    menu: "Recovery",
    form: "Unattended recovery",
    waiting: "Waiting for the limit to reset",
    crash: "After a crash",
    authority: "Who brings the role back",
    ade: "adehq",
    outside: "A launcher outside adehq",
    drained:
      "The outside launcher and its crash watch are off, the launches they had already started have finished, and every process they started for this role has exited",
    save: "Save",
  },
} as const;

async function noSideScroll(page: Page, width: number) {
  expect(
    await page.evaluate(() => document.documentElement.scrollWidth),
  ).toBeLessThanOrEqual(width);
}

for (const language of ["ru", "en"] as const) {
  const text = labels[language];
  for (const width of [390, 1024, 1200, 1440]) {
    test.describe(`${language} at ${width}px`, () => {
      test.use({
        locale: text.locale,
        viewport: { width, height: width === 390 ? 844 : 900 },
      });

      test("the owner turns on a role's recovery", async ({
        page,
        browserName,
      }, info) => {
        test.skip(browserName !== "chromium", "one browser draws the shots");
        await addControlCore(page, {
          available: true,
          approvals: [],
          sessions: [],
          consents: [],
          recovery: {
            [workerRole]: {
              on_reboot: true,
              on_reset: true,
              on_crash: false,
              pm_role_id: null,
              authority: "ade",
              revision: 1,
              duty_role_id: null,
              state: "waiting",
              cause: "reset",
              attempts: 0,
              waiting: "limit",
              next_check_at: ahead(90),
              deadline_at: ahead(60 * 24 * 7),
              last: {
                outcome: "recovered",
                cause: "reboot",
                reason: null,
                at: ago(600),
              },
            },
          },
        });
        await page.goto(
          `/?project=${teamId}&tab=terminals&terminal=${workerTerminal}`,
        );
        await expect(page.locator("html")).toHaveAttribute("lang", language);
        const header = page.locator(".project-terminals .role-tab-header");
        const more = header.getByRole("button", { name: text.more });
        const recovery = header.getByRole("button", { name: text.menu });
        await more.click();
        await expect(recovery).toBeVisible();
        const headerHeight = await header.evaluate(
          (element) => element.getBoundingClientRect().height,
        );
        await recovery.click();
        const dialog = header.getByRole("dialog", { name: text.form });
        const form = dialog.getByRole("form", { name: text.form });
        await expect(form).toBeVisible();
        expect(
          await header.evaluate(
            (element) => element.getBoundingClientRect().height,
          ),
        ).toBe(headerHeight);
        await expect(form.locator(".role-recovery-status")).toContainText(
          text.waiting,
        );
        const crash = form.getByRole("switch", { name: text.crash });
        await expect(crash).not.toBeChecked();
        await crash.click();
        await expect(crash).toBeChecked();
        await expect(
          form.getByRole("combobox", { name: text.authority }),
        ).toContainText(text.ade);

        await noSideScroll(page, width);
        // No line of the form is cut off or scrolls on its own.
        for (const element of await form.locator("p, label, h5").all())
          expect(
            await element.evaluate(
              (node) => node.scrollWidth <= node.clientWidth + 1,
            ),
          ).toBe(true);
        const rail = page.locator(".workspace > .sections");
        if (width >= 1200) await expect(rail).toBeVisible();
        await page.evaluate(() => document.fonts.ready);
        await form.scrollIntoViewIfNeeded();
        await shot(page, {
          path: info.outputPath(`ade-274-recovery-${language}-${width}.png`),
          animations: "disabled",
        });
        if (width < 1200) {
          await page.keyboard.press("Escape");
          await expect(dialog).toHaveCount(0);
          await expect(more).toBeFocused();
          await page.locator(".topbar-menu").click();
          await expect(page.locator("dialog.drawer[open]")).toBeVisible();
          await shot(page, {
            path: info.outputPath(
              `ade-274-recovery-${language}-${width}-rail.png`,
            ),
            animations: "disabled",
          });
          await page.keyboard.press("Escape");
          await expect(page.locator("dialog.drawer[open]")).toHaveCount(0);
          await more.click();
          await recovery.click();
          await expect(crash).not.toBeChecked();
          await crash.click();
        }

        await form.getByRole("button", { name: text.save }).click();
        await expect(dialog).toHaveCount(0);
        await expect(more).toBeFocused();
        const sent = (await controlRequests(page)).filter(
          ({ op }) => op === "role.recovery.set",
        );
        expect(sent).toEqual([
          {
            op: "role.recovery.set",
            args: {
              role_id: workerRole,
              on_reboot: true,
              on_reset: true,
              on_crash: true,
              authority: "ade",
              expect_revision: 1,
            },
          },
        ]);
      });

      test("the owner takes a role back from an outside launcher", async ({
        page,
        browserName,
      }, info) => {
        test.skip(browserName !== "chromium", "one browser draws the shots");
        await addControlCore(page, {
          available: true,
          approvals: [],
          sessions: [],
          consents: [],
          recovery: {
            [workerRole]: {
              on_reboot: true,
              on_reset: true,
              on_crash: false,
              pm_role_id: null,
              authority: "outside",
              revision: 1,
              duty_role_id: null,
              state: "idle",
              cause: null,
              attempts: 0,
              waiting: null,
              next_check_at: null,
              deadline_at: null,
              last: null,
            },
          },
        });
        await page.goto(
          `/?project=${teamId}&tab=terminals&terminal=${workerTerminal}`,
        );
        await expect(page.locator("html")).toHaveAttribute("lang", language);
        const header = page.locator(".project-terminals .role-tab-header");
        await header.getByRole("button", { name: text.more }).click();
        await header.getByRole("button", { name: text.menu }).click();
        const form = page.getByRole("form", { name: text.form });
        const authority = form.getByRole("combobox", { name: text.authority });
        await expect(authority).toContainText(text.outside);
        const drained = form.getByRole("switch", { name: text.drained });
        await expect(drained).toHaveCount(0);
        await authority.click();
        await page
          .getByRole("option", { name: new RegExp(`^${text.ade}`) })
          .click();
        // Save waits for the owner's word that the outside launcher is drained.
        const save = form.getByRole("button", { name: text.save });
        await expect(drained).not.toBeChecked();
        await expect(save).toBeDisabled();
        await drained.click();
        await expect(save).toBeEnabled();

        await noSideScroll(page, width);
        for (const element of await form.locator("p, label, h5").all())
          expect(
            await element.evaluate(
              (node) => node.scrollWidth <= node.clientWidth + 1,
            ),
          ).toBe(true);
        await page.evaluate(() => document.fonts.ready);
        await form.scrollIntoViewIfNeeded();
        await shot(page, {
          path: info.outputPath(
            `ade-274-recovery-takeback-${language}-${width}.png`,
          ),
          animations: "disabled",
        });

        await save.click();
        await expect(form).toHaveCount(0);
        const sent = (await controlRequests(page)).filter(
          ({ op }) => op === "role.recovery.set",
        );
        expect(sent).toEqual([
          {
            op: "role.recovery.set",
            args: {
              role_id: workerRole,
              on_reboot: true,
              on_reset: true,
              on_crash: false,
              authority: "ade",
              outside_drained: true,
              expect_revision: 1,
            },
          },
        ]);
      });
    });
  }
}
