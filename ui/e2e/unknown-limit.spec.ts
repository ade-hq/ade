import { expect, test } from "@playwright/test";
import { en } from "../src/i18n/en";
import {
  accounts,
  addControlCore,
  controlRequests,
  roles,
  terminals,
} from "./support/control-core";

async function openQuestion(page: Parameters<typeof addControlCore>[0]) {
  const offeredName = "Work subscription";
  const account = {
    ...accounts[0]!,
    label: offeredName,
    overage: "unknown",
  } as const;
  const tab = terminals[0]!;
  const offerId = "01a254bc-f780-7777-8000-5eed00000000";
  await page.addInitScript(() => {
    localStorage.setItem("ade.ui.language.v1", "en");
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
    .getByRole("button", { name: "Resume" })
    .click();
  const dialog = page.getByRole("dialog", {
    name: "The limits of “Work subscription” are unknown.",
  });
  await expect(dialog).toBeVisible();
  const requests = async () =>
    (await controlRequests(page)).filter(({ op }) => op === "agent.relaunch");
  await expect.poll(requests).toHaveLength(1);
  return { dialog, requests, account, offerId };
}

test(
  "an unknown limit asks once about resuming and extra charges",
  { tag: "@webkit" },
  async ({ page }) => {
    const { dialog, requests, account, offerId } = await openQuestion(page);
    const cancel = dialog.getByRole("button", { name: "Cancel", exact: true });
    const resume = dialog.getByRole("button", { name: "Resume", exact: true });
    await expect(cancel).toBeFocused();
    await expect(
      dialog.getByText(en.core.launchAccount.overageStart, { exact: true }),
    ).toBeVisible();
    await expect(
      dialog.getByText("Resume anyway?", { exact: true }),
    ).toBeVisible();
    await resume.focus();
    const acceptedRepeat = await resume.evaluate((button) =>
      button.dispatchEvent(
        new KeyboardEvent("keydown", {
          key: "Enter",
          repeat: true,
          bubbles: true,
          cancelable: true,
        }),
      ),
    );
    expect(acceptedRepeat).toBe(false);
    expect(await requests()).toHaveLength(1);
    await resume.click();
    await expect.poll(requests).toHaveLength(2);
    expect((await requests())[1]?.args).toMatchObject({
      expect_account_id: account.id,
      confirm_unknown_limit: { offer_id: offerId, confirm_extra_charge: true },
    });
  },
);

test(
  "leaving an unknown-limit question sends no consent",
  { tag: "@webkit" },
  async ({ page }) => {
    await page.setViewportSize({ width: 390, height: 844 });
    const { dialog, requests } = await openQuestion(page);
    await page.evaluate(() => {
      const roster = location.href;
      history.replaceState(null, "", "/");
      history.pushState(null, "", roster);
    });
    await page.goBack();
    await expect(page).toHaveURL(new URL("/", page.url()).href);
    await expect(dialog).toHaveCount(0);
    expect(await requests()).toHaveLength(1);
  },
);
