import { expect, test } from "@playwright/test";
import { en } from "../src/i18n/en";
import { ru } from "../src/i18n/ru";
import { antigravityFrame } from "./support/ade-1023-frames";
import {
  accounts,
  addControlCore,
  eachReason,
  mainAccount,
} from "./support/control-core";

const subscription = accounts.find(({ id }) => id === mainAccount)!;
const account = {
  ...subscription,
  sign_in: { ...subscription.sign_in, method: null },
  label: "Antigravity Work",
  client: "antigravity" as const,
  overage: "none" as const,
  antigravity_google_cloud: true,
};
const launch = eachReason().overage_account;

for (const [language, catalog] of [
  ["ru", ru],
  ["en", en],
] as const) {
  test(
    "ADE-1023 approval card names Google Cloud " + language,
    async ({ page }) => {
      await page.setViewportSize({ width: 390, height: 844 });
      await page.addInitScript(
        (value) => localStorage.setItem("ade.ui.language.v1", value),
        language,
      );
      await addControlCore(page, {
        available: true,
        sessions: [],
        consents: [],
        accounts: [account],
        approvals: [
          {
            ...launch,
            reasons: ["payer_unknown"],
            subject: {
              role_key: "design",
              role_title: "Design",
              account_label: account.label,
              terms: {
                set: "worker",
                client: "antigravity",
                account_id: account.id,
                account_kind: "subscription",
                overage: "none",
                paid_elsewhere: {
                  kind: "way",
                  path: "~/.gemini/config/config.json",
                },
              },
            },
          },
        ],
      });
      await page.goto("/?section=overview");
      const card = page
        .locator(".waiting-page")
        .locator('[data-approval="' + launch.id + '"]');
      await card.locator(".approval-row").click();
      const warning = card.getByText(catalog.core.antigravityRoute.warning, {
        exact: true,
      });
      await expect(
        warning,
        "the approval explains the Google Cloud billing risk",
      ).toBeVisible();
      await antigravityFrame(page, warning, "approval-warning", language);
    },
  );
}
