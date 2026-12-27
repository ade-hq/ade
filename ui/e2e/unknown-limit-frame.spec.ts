import { expect, test } from "@playwright/test";
import { ru } from "../src/i18n/ru";
import {
  accounts,
  addControlCore,
  controlRequests,
  roles,
  terminals,
} from "./support/control-core";
import { shot } from "./support/core-build";

async function openQuestion(page: Parameters<typeof addControlCore>[0]) {
  const offeredName = "Рабочая подписка";
  const account = {
    ...accounts[0]!,
    label: offeredName,
    overage: "unknown",
  } as const;
  const tab = terminals[0]!;
  const offerId = "01a254bc-f780-7777-8000-5eed00000000";
  await page.addInitScript(() => {
    localStorage.setItem("ade.ui.language.v1", "ru");
  });
  await addControlCore(page, {
    available: true,
    approvals: [],
    sessions: [],
    consents: [],
    accounts: [account],
    roles: [roles[1]!],
    terminals: [
      {
        ...tab,
        state: "lost",
        title: "Worker",
        title_user: "Worker",
        agent: {
          ...tab.agent!,
          session: {
            ...tab.agent!.session,
            verification: "verified",
            resumable: true,
          },
        },
      },
    ],
    launches: ["started"],
    unknownLimit: {
      account: account.id,
      name: offeredName,
      offerId,
      mayChargeExtra: true,
    },
  });
  await page.goto("/?section=agents");
  await expect(page.locator("[data-ui-ready]")).toBeVisible();
  await page
    .locator(".global-roster-relaunch")
    .getByRole("button", { name: "Продолжить" })
    .click();
  const dialog = page.getByRole("dialog", {
    name: ru.core.launchAccount.fullLimit.unknown(offeredName),
  });
  await expect(dialog).toBeVisible();
  const requests = async () =>
    (await controlRequests(page)).filter(({ op }) => op === "agent.relaunch");
  await expect.poll(requests).toHaveLength(1);
  return dialog;
}

test(
  "captures the Russian unknown-limit question at 390 px",
  { tag: "@webkit" },
  async ({ page }) => {
    await page.setViewportSize({ width: 390, height: 844 });
    const dialog = await openQuestion(page);
    await expect(
      dialog.getByText(ru.core.launchAccount.overageStart),
    ).toBeVisible();
    await expect(
      dialog.getByRole("button", { name: "Отмена", exact: true }),
    ).toBeFocused();
    await shot(page, {
      path: "artifacts/ade-1033-unknown-limit-ru-390.png",
      animations: "disabled",
    });
  },
);
