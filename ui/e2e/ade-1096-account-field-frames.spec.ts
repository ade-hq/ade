import { expect, test } from "@playwright/test";
import { ru } from "../src/i18n/ru";
import { accounts, addControlCore, teamId } from "./support/control-core";
import { addLateAnswers, answerWith } from "./support/late-answer";
import { shot } from "./support/core-build";

for (const width of [390, 1440]) {
  test(`ADE-1096 default account field at ${width}`, async ({ page }, info) => {
    const account = { ...accounts[0]!, overage: "none" as const };
    await page.setViewportSize({ width, height: width === 390 ? 844 : 1000 });
    await page.addInitScript(() =>
      localStorage.setItem("ade.ui.language.v1", "ru"),
    );
    await addLateAnswers(page);
    await addControlCore(page, {
      available: true,
      approvals: [],
      sessions: [],
      consents: [],
      accounts: [account],
      roles: [],
      terminals: [],
      planPreviews: {},
      launches: ["no_account"],
    });
    await page.goto(`/?project=${teamId}&tab=agents`);
    await answerWith(page, "account.resolve", {
      account,
      binding: {
        account_id: account.id,
        client: account.client,
        resolved_by: "client_default",
      },
    });
    await page
      .getByRole("button", { name: ru.team.roster.add, exact: true })
      .click();
    const form = page.getByRole("form", { name: ru.team.roleForm.title });
    await form
      .getByRole("textbox", { name: ru.team.roleForm.name, exact: true })
      .fill("Агент проекта");
    const choice = form.getByRole("combobox", {
      name: ru.terminal.single.account,
      exact: true,
    });
    await expect(choice).toHaveText(
      ru.terminal.single.launchOrderAccount(account.label),
    );
    await expect(form.locator('button[type="submit"]')).toBeEnabled();
    await choice.scrollIntoViewIfNeeded();
    await page.evaluate(() => document.fonts.ready.then(() => undefined));
    await shot(page, {
      path: info.outputPath(`role-default-account-ru-${width}.png`),
    });
  });
}
