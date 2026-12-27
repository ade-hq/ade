import { expect, test, type Page } from "@playwright/test";
import { en } from "../src/i18n/en";
import { ru } from "../src/i18n/ru";
import type { Common_Terminal } from "../src/ipc/wire.generated";
import {
  accounts,
  addControlCore,
  controlRequests,
  roles,
  terminals,
} from "./support/control-core";

const catalog = { en, ru };
const readAt = "2026-12-27T07:00:00.000Z";
const resetsAt = "2026-12-27T13:00:00.000Z";

export async function openFullLimit(
  page: Page,
  width: number,
  language: keyof typeof catalog,
  mayPay: boolean,
) {
  const account = {
    ...accounts[0]!,
    overage: mayPay ? "possible" : "none",
  } as const;
  const tab = terminals[0]!;
  const title = language === "en" ? "Worker" : "Разработчик";
  const lost: Common_Terminal = {
    ...tab,
    state: "lost",
    title,
    title_user: title,
    restore_limit: { resets_at: mayPay ? null : resetsAt },
    agent: {
      ...tab.agent!,
      session: {
        ...tab.agent!.session,
        verification: "verified",
        resumable: true,
      },
    },
  };
  await page.setViewportSize({ width, height: width === 390 ? 844 : 800 });
  await page.addInitScript((language) => {
    localStorage.setItem("ade.ui.language.v1", language);
  }, language);
  await addControlCore(page, {
    available: true,
    approvals: [],
    sessions: [],
    consents: [],
    accounts: [account],
    roles: [{ ...roles[1]!, title }],
    terminals: [lost],
    launches: ["started"],
    fullLimit: { account: account.id, readAt, ...(mayPay ? {} : { resetsAt }) },
  });
  await page.goto("/?section=agents");
  await expect(page.locator("[data-ui-ready]")).toBeVisible();
  const words = catalog[language].core.launchAccount;
  const text = words.fullLimit;
  const press = page.locator(".global-roster-relaunch").getByRole("button", {
    name: text.resume,
    exact: true,
  });
  const dialog = page.getByRole("dialog", { name: text.full });
  const show = async () => {
    await press.click();
    await expect(dialog).toBeVisible();
    await expect(
      dialog.getByText(text.resumeQuestion, { exact: true }),
    ).toBeVisible();
    if (mayPay) {
      await expect(
        dialog.getByText(text.noReset, { exact: true }),
      ).toBeVisible();
      await expect(
        dialog.getByText(words.overageStart, { exact: true }),
      ).toBeVisible();
    } else {
      await expect(
        dialog.getByText(text.reset("").slice(0, -1).trim(), { exact: false }),
      ).toBeVisible();
      await expect(
        dialog.getByText(words.overageStart, { exact: true }),
      ).toHaveCount(0);
    }
    await expect(
      dialog.getByRole("button", { name: text.cancel }),
    ).toBeFocused();
  };
  await show();
  return {
    dialog,
    press,
    text,
    show,
    snapshot: { account: account.id, readAt },
  };
}

test(
  "a full account asks once about resuming and extra charges",
  { tag: "@webkit" },
  async ({ page }) => {
    const { dialog, press, text, show, snapshot } = await openFullLimit(
      page,
      390,
      "ru",
      true,
    );
    const relaunches = async () =>
      (await controlRequests(page)).filter(({ op }) => op === "agent.relaunch");

    await dialog.getByRole("button", { name: text.cancel }).click();
    await expect(dialog).toHaveCount(0);
    expect(await relaunches()).toHaveLength(1);
    expect((await relaunches())[0]?.args).not.toHaveProperty(
      "confirm_full_limit",
    );

    await show();
    await dialog
      .getByRole("button", { name: text.resume, exact: true })
      .click();
    await expect(dialog).toHaveCount(0);
    await expect.poll(relaunches).toHaveLength(3);
    expect((await relaunches())[2]?.args).toMatchObject({
      session: "resume",
      expect_account_id: snapshot.account,
      confirm_full_limit: { read_at: snapshot.readAt },
    });
    await expect(press).toHaveCount(0);
  },
);
