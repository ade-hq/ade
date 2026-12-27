import { expect, test } from "@playwright/test";
import { ru } from "../src/i18n/ru";
import {
  accounts,
  addControlCore,
  controlRequests,
  heldRelaunches,
  roles,
  terminals,
} from "./support/control-core";
import { openFullLimit } from "./support/full-limit";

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
      confirm_full_limit: {
        read_at: snapshot.readAt,
        confirm_extra_charge: true,
      },
    });
    await expect(press).toHaveCount(0);
  },
);

for (const place of ["agents", "overview"] as const) {
  test(
    `${place} shows launch progress only after the full-limit confirmation`,
    { tag: "@webkit" },
    async ({ page }) => {
      const { dialog, panel, press, text } = await openFullLimit(
        page,
        1200,
        "ru",
        true,
        undefined,
        place,
      );
      await dialog
        .getByRole("button", { name: text.resume, exact: true })
        .click();
      await expect(dialog).toHaveCount(0);
      await expect.poll(() => heldRelaunches(page)).toBe(1);
      await expect(
        panel.getByText(ru.terminal.startingRole, { exact: true }),
      ).toBeVisible();
      expect(await heldRelaunches(page, true)).toBe(1);
      await expect(press).toHaveCount(0);
    },
  );
}

test(
  "dismissal restores the pressed button and leaves the current view open",
  { tag: "@webkit" },
  async ({ page }) => {
    const { dialog, press, text, show, snapshot } = await openFullLimit(
      page,
      1200,
      "en",
      false,
      undefined,
      "terminals",
      "keyboard",
    );
    const lastView = page.url();
    await page.keyboard.press("Escape");
    await expect(dialog).toHaveCount(0);
    await expect(press).toBeFocused();
    await expect(page).toHaveURL(lastView);

    await show();
    await dialog.getByRole("button", { name: text.cancel }).click();
    await expect(dialog).toHaveCount(0);
    await expect(press).toBeFocused();
    await expect(page).toHaveURL(lastView);
    const requests = (await controlRequests(page)).filter(
      ({ op }) => op === "agent.relaunch",
    );
    expect(requests).toHaveLength(2);
    for (const request of requests)
      expect(request.args).not.toHaveProperty("confirm_full_limit");

    await show();
    await dialog
      .getByRole("button", { name: text.resume, exact: true })
      .click();
    await expect.poll(() => heldRelaunches(page)).toBe(1);
    expect(await heldRelaunches(page, true)).toBe(1);
    await expect
      .poll(async () => {
        const requests = (await controlRequests(page)).filter(
          ({ op }) => op === "agent.relaunch",
        );
        return requests[3]?.args.confirm_full_limit;
      })
      .toEqual({ read_at: snapshot.readAt });
  },
);

test(
  "an older core leaves the original refusal and offers no confirmation",
  { tag: "@webkit" },
  async ({ page }) => {
    const { dialog, press } = await openFullLimit(
      page,
      390,
      "ru",
      true,
      undefined,
      "global",
      "legacy",
    );
    await press.click();
    await expect
      .poll(
        async () =>
          (await controlRequests(page)).filter(
            ({ op }) => op === "agent.relaunch",
          ).length,
      )
      .toBe(1);
    await expect(
      page.getByText(ru.core.unusable.vendor_limit_reached!, { exact: false }),
    ).toBeVisible();
    await expect(dialog).toHaveCount(0);
  },
);

test(
  "a waiting PM can press Start on the full account chosen under the plan",
  { tag: ["@chromium", "@nightly-webkit"] },
  async ({ page }) => {
    const account = { ...accounts[0]!, overage: "none" as const };
    const pm = {
      ...roles[0]!,
      key: "pm",
      title: "PM",
      control: { ...roles[0]!.control!, set: "pm" as const },
    };
    const readAt = "2026-12-27T07:00:00.000Z";
    await page.setViewportSize({ width: 1200, height: 800 });
    await page.addInitScript(() =>
      localStorage.setItem("ade.ui.language.v1", "ru"),
    );
    await addControlCore(page, {
      available: true,
      approvals: [],
      sessions: [],
      consents: [],
      accounts: [account],
      roles: [pm, roles[1]!],
      terminals: [terminals[0]!],
      launches: ["started"],
      fullLimit: { account: account.id, readAt },
      planPreviews: {
        [pm.id]: {
          active: null,
          next: null,
          outcome: null,
          retry_at: null,
          reason: "vendor_limit_reached",
          limits: [],
          auto_move: false,
          skipped: [],
          choice: {
            account_id: account.id,
            client: "claude_code",
            applies: true,
            reason: "vendor_limit_reached",
            retry_at: null,
          },
        },
      },
    });
    await page.goto(`/?project=${pm.project_id}&tab=agents`);
    const card = page
      .locator("[data-waiting-start]")
      .filter({ hasText: account.label });
    const press = card.getByRole("button", {
      name: ru.team.roster.live.startShort,
    });
    await expect(press).toBeEnabled();
    await press.click();
    const text = ru.core.launchAccount.fullLimit;
    const dialog = page.getByRole("dialog", { name: text.full(account.label) });
    await expect(dialog.getByText(text.startQuestion)).toBeVisible();
    await expect(
      page.getByText(ru.terminal.startingRole, { exact: true }),
    ).toHaveCount(0);
    await dialog.getByRole("button", { name: text.start, exact: true }).click();
    await expect
      .poll(async () =>
        (await controlRequests(page))
          .filter(({ op }) => op === "agent.start")
          .map(({ args }) => args),
      )
      .toMatchObject([
        { account_id: account.id, role: { key: "pm" } },
        {
          account_id: account.id,
          role: { key: "pm" },
          confirm_full_limit: { read_at: readAt },
        },
      ]);
  },
);
