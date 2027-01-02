import { expect, test, type Locator, type Page } from "@playwright/test";
import { ru } from "../src/i18n/ru";
import type { Result } from "../src/ipc/wire";
import type { Common_Account } from "../src/ipc/wire.generated";
import {
  accounts,
  addAccount,
  addControlCore,
  controlRequests,
  teamId,
  type ControlSetup,
} from "./support/control-core";
import { shot } from "./support/core-build";
import {
  addLateAnswers,
  answerIsLate,
  answerWith,
  receivedTimes,
  refuseFromLoad,
  releaseAnswers,
  sentTimes,
} from "./support/late-answer";

// ADE-1096 and ADE-1121: every start sends the account its control showed, and
// the core refuses another one. The cases look at the request, at the place of
// a refusal and at the number of starts.

const resolveOp = "account.resolve";
const startOp = "agent.start";
const choose = ru.accounts.extraCharges.unchosen;
const main = { ...accounts[0]!, overage: "none" as const };
const other = { ...accounts[1]!, overage: "none" as const };
/** An account of another client: the form's own client has none. */
const codexKey = accounts[2]!;

const engines = {
  type: "why-engines",
  description:
    "Start is disabled, enabled and focused by answers that come late, and the desktop window is WebKit.",
};

/** The core names `account` as the default of its client's launch order. */
function launchOrder(account: Common_Account): Result<"account.resolve"> {
  return {
    account,
    binding: {
      account_id: account.id,
      client: account.client,
      resolved_by: "client_default",
    },
  };
}

async function setup(page: Page, overrides: Partial<ControlSetup>) {
  await page.addInitScript(() =>
    localStorage.setItem("ade.ui.language.v1", "ru"),
  );
  await addControlCore(page, {
    available: true,
    approvals: [],
    sessions: [],
    consents: [],
    terminals: [],
    roles: [],
    planPreviews: {},
    launches: ["no_account", "no_account"],
    ...overrides,
  });
}

/**
 * The new role form of a project without a plan, its account field on the
 * launch order. The core's answer about that order is held, or refused.
 */
async function openRoleForm(
  page: Page,
  listed: Common_Account[],
  refused = false,
) {
  await addLateAnswers(page, refused ? undefined : resolveOp);
  if (refused) await refuseFromLoad(page, [resolveOp]);
  await setup(page, { accounts: listed });
  await page.goto(`/?project=${teamId}&tab=agents`);
  await page
    .getByRole("button", { name: ru.team.roster.add, exact: true })
    .click();
  const form = page.getByRole("form", { name: ru.team.roleForm.title });
  await form
    .getByRole("textbox", { name: ru.team.roleForm.name, exact: true })
    .fill("Штатный агент");
  const start = form.locator('button[type="submit"]');
  const field = form.getByRole("combobox", {
    name: ru.terminal.single.account,
  });
  if (refused)
    await expect.poll(() => receivedTimes(page, resolveOp)).toBeGreaterThan(0);
  else await answerIsLate(page);
  return { form, start, field };
}

async function nameLaunchOrder(page: Page, account: Common_Account) {
  await answerWith(page, resolveOp, launchOrder(account));
  await releaseAnswers(page);
}

async function expectNoStart(page: Page, before = 0) {
  await page.evaluate(
    () =>
      new Promise<void>((resolve) =>
        requestAnimationFrame(() => requestAnimationFrame(() => resolve())),
      ),
  );
  expect(await sentTimes(page, startOp), "a start was sent").toBe(before);
}

async function expectOneStart(start: Locator) {
  const page = start.page();
  await start.click();
  await expect.poll(() => sentTimes(page, startOp)).toBe(1);
  await expectNoStart(page, 1);
  const requests = (await controlRequests(page)).filter(
    ({ op }) => op === startOp,
  );
  expect(requests).toHaveLength(1);
  return requests[0]!.args;
}

test.describe.configure({ mode: "parallel" });

test.describe("ADE-1096 the role form sends the account of its launch order", () => {
  test(
    "Start waits five seconds for the launch order, then a late answer names the expected account",
    { annotation: engines },
    async ({ page }) => {
      await page.setViewportSize({ width: 1024, height: 768 });
      const { start, field } = await openRoleForm(page, [main, other]);
      await expect(start).toBeDisabled();
      await expect(
        start,
        "Start opens after the five-second account wait",
      ).toBeEnabled({ timeout: 6_500 });
      expect(await receivedTimes(page, resolveOp)).toBe(0);
      await expectNoStart(page);

      await nameLaunchOrder(page, main);
      await expect(field).toContainText(main.label);
      await expectNoStart(page);
      const args = await expectOneStart(start);
      expect(args).toMatchObject({ expect_account_id: main.id });
      expect(args).not.toHaveProperty("account_id");
    },
  );

  test(
    "one press starts on the account the launch order named",
    { annotation: engines },
    async ({ page }) => {
      await page.setViewportSize({ width: 1024, height: 768 });
      const { start, field } = await openRoleForm(page, [main]);
      await nameLaunchOrder(page, main);
      await expect(field).toContainText(main.label);
      await expect(start).toBeEnabled();
      const args = await expectOneStart(start);
      expect(args).toMatchObject({ expect_account_id: main.id });
      expect(args).not.toHaveProperty("account_id");
    },
  );

  for (const width of [390, 1440]) {
    test(
      `a press without a named account asks, then the account field takes the focus, ${width}`,
      {
        annotation: [
          engines,
          {
            type: "why-widths",
            description:
              "At 390 the field scrolls out from under the project's sticky bar; at 1440 it stays beside Start. Each width gives a frame.",
          },
        ],
      },
      async ({ page }, info) => {
        await page.setViewportSize({ width, height: 900 });
        const { form, start, field } = await openRoleForm(page, [main]);
        await expect(start).toBeEnabled({ timeout: 6_500 });
        const asked = await sentTimes(page, resolveOp);
        await start.click();
        await expectNoStart(page);
        await expect(start).toBeDisabled();
        await expect.poll(() => sentTimes(page, resolveOp)).toBe(asked + 1);
        const chooseAccount = form.getByRole("button", {
          name: choose,
          exact: true,
        });
        await expect(chooseAccount).toBeVisible({ timeout: 6_500 });
        await expect(start).toBeDisabled();
        await shot(page, {
          path: info.outputPath(`role-form-choose-account-ru-${width}.png`),
        });
        await chooseAccount.click();
        await expect(field).toBeFocused();
        await expect(field).toBeInViewport();
        await shot(page, {
          path: info.outputPath(`role-form-account-focused-ru-${width}.png`),
        });
        await expectNoStart(page);

        // The late answer wakes Start and starts nothing by itself.
        await nameLaunchOrder(page, main);
        await expect(chooseAccount).toHaveCount(0);
        await expect(field).toContainText(main.label);
        await expect(start).toBeEnabled();
        await expectNoStart(page);
        const args = await expectOneStart(start);
        expect(args).toMatchObject({ expect_account_id: main.id });
      },
    );
  }

  for (const width of [390, 1440]) {
    test(
      `a press without any account of the client offers to add one, and the added account starts by one press, ${width}`,
      {
        annotation: [
          engines,
          {
            type: "why-widths",
            description:
              "The offer and its button must come into view in the phone layout and in the desktop layout. Each width gives a frame.",
          },
        ],
      },
      async ({ page }, info) => {
        await page.setViewportSize({ width, height: 900 });
        await addLateAnswers(page);
        await setup(page, { accounts: [codexKey] });
        await page.goto(`/?project=${teamId}&tab=agents`);
        await page
          .getByRole("button", { name: ru.team.roster.add, exact: true })
          .click();
        const form = page.getByRole("form", { name: ru.team.roleForm.title });
        await form
          .getByRole("textbox", { name: ru.team.roleForm.name, exact: true })
          .fill("Штатный агент");
        const start = form.locator('button[type="submit"]');
        await expect(start).toBeEnabled({ timeout: 6_500 });
        const asked = await sentTimes(page, resolveOp);
        await start.click();
        await expectNoStart(page);
        await expect.poll(() => sentTimes(page, resolveOp)).toBe(asked + 1);
        const offer = page.locator(".core-role-account").getByRole("button");
        await expect(offer).toBeVisible({ timeout: 6_500 });
        await expect(offer).toBeInViewport();
        await shot(page, {
          path: info.outputPath(`role-form-add-account-ru-${width}.png`),
        });
        await expect(
          page.getByRole("button", { name: choose, exact: true }),
          "There is no account to choose, so no line asks to choose one",
        ).toHaveCount(0);
        await expectNoStart(page);

        // The account news: the person added an account, and the core names it.
        await answerWith(page, resolveOp, launchOrder(main));
        await addAccount(page, main);
        await expect(offer).toHaveCount(0);
        await expect(
          form.getByRole("combobox", { name: ru.terminal.single.account }),
        ).toContainText(main.label);
        await expect(start).toBeEnabled();
        await expectNoStart(page);
        const args = await expectOneStart(start);
        expect(args).toMatchObject({ expect_account_id: main.id });
        expect(args).not.toHaveProperty("account_id");
      },
    );
  }

  test(
    "the core's own no_account answer brings the offer, and the added account starts by one press",
    { annotation: engines },
    async ({ page }) => {
      await page.setViewportSize({ width: 390, height: 900 });
      await addLateAnswers(page);
      await setup(page, { accounts: [codexKey], resolveNoAccount: true });
      await page.goto(`/?project=${teamId}&tab=agents`);
      await page
        .getByRole("button", { name: ru.team.roster.add, exact: true })
        .click();
      const form = page.getByRole("form", { name: ru.team.roleForm.title });
      await form
        .getByRole("textbox", { name: ru.team.roleForm.name, exact: true })
        .fill("Штатный агент");
      const start = form.locator('button[type="submit"]');
      await expect(start).toBeEnabled({ timeout: 6_500 });
      const asked = await sentTimes(page, resolveOp);
      await start.click();
      await expectNoStart(page);
      await expect.poll(() => sentTimes(page, resolveOp)).toBe(asked + 1);
      const offer = page.locator(".core-role-account").getByRole("button");
      await expect(offer).toBeVisible({ timeout: 6_500 });
      await expect(offer).toBeInViewport();
      await expect(
        page.getByRole("button", { name: choose, exact: true }),
      ).toHaveCount(0);
      await expectNoStart(page);

      // The account news; the core itself now names the added default.
      await addAccount(page, main);
      await expect(offer).toHaveCount(0);
      await expect(
        form.getByRole("combobox", { name: ru.terminal.single.account }),
      ).toContainText(main.label);
      await expect(start).toBeEnabled();
      await expectNoStart(page);
      const args = await expectOneStart(start);
      expect(args).toMatchObject({ expect_account_id: main.id });
      expect(args).not.toHaveProperty("account_id");
    },
  );

  for (const outcome of ["silent", "refused"] as const) {
    test(
      `an account named by hand starts after the launch order stays ${outcome}`,
      { annotation: engines },
      async ({ page }) => {
        await page.setViewportSize({ width: 1024, height: 768 });
        const { form, start, field } = await openRoleForm(
          page,
          [main],
          outcome === "refused",
        );
        await expect(start).toBeEnabled({ timeout: 6_500 });
        const asked = await sentTimes(page, resolveOp);
        await start.click();
        await expectNoStart(page);
        await expect.poll(() => sentTimes(page, resolveOp)).toBe(asked + 1);
        const chooseAccount = form.getByRole("button", {
          name: choose,
          exact: true,
        });
        await expect(
          chooseAccount,
          "The form asks for a choice by hand when the check names no account",
        ).toBeVisible({ timeout: 6_500 });
        await expect(start).toBeDisabled();
        await expect(start).toHaveAccessibleDescription(choose);
        await expectNoStart(page);

        await field.click();
        await page
          .getByRole("option", { name: main.label, exact: true })
          .click();
        await expect(chooseAccount).toHaveCount(0);
        const args = await expectOneStart(start);
        expect(args).toMatchObject({ account_id: main.id });
        expect(args).not.toHaveProperty("expect_account_id");
      },
    );
  }
});
