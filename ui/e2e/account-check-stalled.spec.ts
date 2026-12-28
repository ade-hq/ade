import { expect, test } from "@playwright/test";
import {
  accounts,
  addControlCore,
  mainAccount,
  nightAccount,
  updateAccount,
} from "./support/control-core";

const copy = {
  ru: {
    region: "Аккаунты агентов",
    message:
      "Claude Code не завершает проверку аккаунта, поэтому вход и лимиты сейчас не видны. Поможет перезапуск adehq. Работающие агенты при этом остановятся.",
  },
  en: {
    region: "Agent accounts",
    message:
      "Claude Code is not finishing its check of this account, so its sign-in and limits cannot be shown now. Restarting adehq helps. Running agents will stop.",
  },
} as const;

for (const language of ["ru", "en"] as const) {
  test(`a stuck Claude check appears and clears in that account's settings (${language})`, async ({
    page,
  }) => {
    const affected = accounts.find(({ id }) => id === mainAccount)!;
    const other = accounts.find(({ id }) => id === nightAccount)!;
    await page.addInitScript(
      (locale) => localStorage.setItem("ade.ui.language.v1", locale),
      language,
    );
    await addControlCore(page, {
      available: true,
      approvals: [],
      sessions: [],
      consents: [],
      accounts: [affected, other],
    });
    await page.goto("/?section=settings&settings=accounts");
    const screen = page.getByRole("region", {
      name: copy[language].region,
      exact: true,
    });
    const affectedRow = screen.locator(`[data-account-id="${affected.id}"]`);
    const otherRow = screen.locator(`[data-account-id="${other.id}"]`);
    const affectedDetails = affectedRow.locator(".account-toggle");
    await affectedDetails.click();
    await otherRow.locator(".account-toggle").click();
    const warning = page.getByText(copy[language].message, { exact: true });
    await expect(warning).toHaveCount(0);

    const stalled = { ...affected, check_stalled: true };
    await updateAccount(page, stalled);
    await expect(
      affectedRow.getByText(copy[language].message, { exact: true }),
    ).toBeVisible();
    await expect(warning).toHaveCount(1);
    await expect(
      otherRow.getByText(copy[language].message, { exact: true }),
    ).toHaveCount(0);

    await updateAccount(page, affected);
    await expect(warning).toHaveCount(0);
    await expect(affectedDetails).toHaveAttribute("aria-expanded", "true");
  });
}
