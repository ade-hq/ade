// ADE-274 (recovery.md, owner policy): the owner opens «Восстановление» from
// a role's menu, reads where its recovery stands, turns the switches on, picks
// who brings the role back and saves; the window sends one
// `role.recovery.set` with the revision it showed. Captured in Russian and
// English at the four widths, with nothing cut off or scrolled sideways.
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
        await more.click();
        await header.getByRole("button", { name: text.menu }).click();
        const form = page.getByRole("form", { name: text.form });
        await expect(form).toBeVisible();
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
        }

        await form.getByRole("button", { name: text.save }).click();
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
              on_crash: true,
              authority: "ade",
              expect_revision: 1,
            },
          },
        ]);
      });
    });
  }
}
