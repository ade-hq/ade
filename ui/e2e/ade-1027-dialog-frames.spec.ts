import { expect, test } from "@playwright/test";
import { en } from "../src/i18n/en";
import { ru } from "../src/i18n/ru";
import {
  accounts,
  addControlCore,
  updateAccount,
} from "./support/control-core";
import { shot } from "./support/core-build";
import {
  addLateAnswers,
  answerIsLate,
  answerWith,
  holdAnswers,
  releaseAnswers,
} from "./support/late-answer";

for (const [language, copy] of [
  ["ru", ru],
  ["en", en],
] as const) {
  test(`@chromium @nightly-webkit the extra charges dialog describes its three states in ${language}`, async ({
    page,
  }, info) => {
    await page.setViewportSize({ width: 390, height: 844 });
    await page.addInitScript(
      (lang) => localStorage.setItem("ade.ui.language.v1", lang),
      language,
    );
    const read = "account.read_limits";
    const name = language === "ru" ? "Рабочий аккаунт" : "Work account";
    const account = { ...accounts[0]!, label: name };
    await addLateAnswers(page, read);
    await addControlCore(page, {
      accounts: [account],
      available: true,
      approvals: [],
      sessions: [],
      consents: [],
    });
    await page.goto("/?section=settings&settings=accounts");
    await answerWith(page, read, { account_id: account.id, reading: null });

    const row = page.locator(`[data-account-id="${account.id}"]`);
    await row
      .getByRole("button", { name: copy.accounts.details(name), exact: true })
      .click();
    const open = row.getByRole("button", {
      name: copy.accounts.extraCharges.check,
      exact: true,
    });
    const dialog = page.getByRole("dialog", {
      name: copy.accounts.extraCharges.title,
    });
    const later = dialog.getByRole("button", {
      name: copy.accounts.extraCharges.later,
      exact: true,
    });
    await open.click();
    await answerIsLate(page);
    await expect(later).toBeFocused();
    await expect(dialog.getByRole("status")).toHaveText(
      language === "ru" ? "Проверяем доплату…" : "Checking extra charges…",
    );
    await shot(page, {
      path: info.outputPath(`dialog-${language}-390-checking.png`),
    });

    await releaseAnswers(page);
    const fallback =
      language === "ru"
        ? "Проверить не удалось, ответьте сами."
        : "It could not be checked, please answer yourself.";
    const positive =
      language === "ru"
        ? "Сам adehq сюда не перейдёт."
        : "adehq will not move here by itself.";
    await expect(
      dialog.getByText(copy.accounts.extraCharges.lead, { exact: true }),
    ).toBeVisible();
    expect(copy.accounts.extraCharges.lead.startsWith(fallback)).toBe(true);
    await expect(
      dialog.getByRole("radio", {
        name: copy.accounts.extraCharges.answers.possible,
        exact: true,
      }),
    ).toBeVisible();
    await shot(page, {
      path: info.outputPath(`dialog-${language}-390-manual.png`),
    });
    await page.keyboard.press("Escape");
    await expect(dialog).toHaveCount(0);
    await expect(row).toBeFocused();

    await holdAnswers(page, read);
    await open.click();
    await answerIsLate(page);
    const checkedAt = new Date().toISOString();
    await updateAccount(page, {
      ...account,
      overage: "possible",
      extra_charges: {
        source: "claude_usage",
        checked_at: checkedAt,
        last_known: {
          overage: "possible",
          source: "claude_usage",
          checked_at: checkedAt,
        },
      },
    });
    await releaseAnswers(page);
    const close = language === "ru" ? "Закрыть" : "Close";
    await expect(dialog.getByRole("button")).toHaveCount(1);
    await expect(
      dialog.getByRole("button", { name: close, exact: true }),
    ).toBeFocused();
    await expect(dialog.getByText(positive, { exact: false })).toBeVisible();
    await shot(page, {
      path: info.outputPath(`dialog-${language}-390-confirmed.png`),
    });
    await dialog.getByRole("button", { name: close, exact: true }).click();
    await expect(dialog).toHaveCount(0);
    await expect(row).toBeFocused();
  });
}
