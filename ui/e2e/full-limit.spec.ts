import { shot } from "./support/core-build";
import { expect, test } from "@playwright/test";
import { en } from "../src/i18n/en";
import { ru } from "../src/i18n/ru";
import type { Args } from "../src/ipc/wire";
import type {
  Common_Account,
  Common_AdapterRole,
  Common_Terminal,
} from "../src/ipc/wire.generated";
import {
  accounts,
  addControlCore,
  controlRequests,
  heldRelaunches,
  planQuestions,
  publishTerminal,
  roles,
  singleProject,
  terminals,
} from "./support/control-core";
import { openFullAccountChoice, openFullLimit } from "./support/full-limit";

test(
  "a full reading just received uses the fresh warning and the same buttons",
  { tag: "@webkit" },
  async ({ page }) => {
    const { dialog, text } = await openFullLimit(
      page,
      390,
      "en",
      true,
      undefined,
      "agents",
      "fresh",
    );
    await expect(
      dialog.getByRole("button", { name: text.resume, exact: true }),
    ).toBeEnabled();
    await dialog.getByRole("button", { name: text.cancel }).click();
    await expect(dialog).toHaveCount(0);
    const attempts = (await controlRequests(page)).filter(
      ({ op }) => op === "agent.relaunch",
    );
    expect(attempts).toHaveLength(1);
    expect(attempts[0]?.args).not.toHaveProperty("confirm_full_limit");
  },
);

for (const state of ["possible", "unchecked"] as const) {
  test(
    `89b full-limit charges: a loaded account with ${state} charges`,
    {
      annotation: {
        type: "why-engines",
        description:
          "Both engines must use the approved wording when the account list arrives before the refusal.",
      },
    },
    async ({ page }) => {
      const { dialog, text } = await openFullLimit(
        page,
        1200,
        "en",
        true,
        undefined,
        "agents",
        state === "possible" ? "loaded-possible" : "loaded-unchecked",
      );
      await dialog.getByRole("button", { name: text.cancel }).click();
      await expect(dialog).toHaveCount(0);
      const attempts = (await controlRequests(page)).filter(
        ({ op }) => op === "agent.relaunch",
      );
      expect(attempts).toHaveLength(1);
      expect(attempts[0]?.args).not.toHaveProperty("confirm_full_limit");
    },
  );
}

test.describe("historical full readings", () => {
  test.use({ timezoneId: "Asia/Bangkok" });

  test(
    "a stale undated full reading dates the charge warning",
    { tag: "@webkit" },
    async ({ page }) => {
      await page.clock.setFixedTime(new Date("2026-12-27T08:00:00.000Z"));
      const { dialog, snapshot, text } = await openFullLimit(
        page,
        390,
        "ru",
        true,
        undefined,
        "global",
        "stale-undated",
      );
      await expect(
        dialog.getByText("В 14:00 лимит был исчерпан, новее данных нет.", {
          exact: true,
        }),
      ).toBeVisible();
      await dialog
        .getByRole("button", { name: text.resume, exact: true })
        .click();
      const relaunches = async () =>
        (await controlRequests(page)).filter(
          ({ op }) => op === "agent.relaunch",
        );
      await expect.poll(relaunches).toHaveLength(2);
      expect((await relaunches())[0]?.args).not.toHaveProperty(
        "confirm_full_limit",
      );
      expect((await relaunches())[1]?.args).toMatchObject({
        expect_account_id: snapshot.account,
        confirm_full_limit: {
          read_at: snapshot.readAt,
          confirm_extra_charge: true,
        },
      });
    },
  );

  test(
    "a stale undated full reading names an earlier day in both languages",
    { tag: "@webkit" },
    async ({ context }) => {
      for (const [language, warning] of [
        ["ru", "27 декабря в 14:00 лимит был исчерпан, новее данных нет."],
        [
          "en",
          "On December 27 at 14:00 the limit was used up; there is no newer data.",
        ],
      ] as const) {
        const page = await context.newPage();
        await page.clock.setFixedTime(new Date("2026-12-28T08:00:00.000Z"));
        const { dialog } = await openFullLimit(
          page,
          390,
          language,
          true,
          undefined,
          "global",
          "stale-undated",
        );
        await expect(
          dialog.getByText(warning, { exact: true }),
          "the historical warning uses the reading's calendar day",
        ).toBeVisible();
        await page.close();
      }
    },
  );
});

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

test(
  "a restored tab offers confirmation before resuming",
  { tag: "@webkit" },
  async ({ page }) => {
    const { dialog, press, text, snapshot } = await openFullLimit(
      page,
      1200,
      "en",
      false,
      undefined,
      "terminals",
      "restored",
    );
    const relaunches = async () =>
      (await controlRequests(page)).filter(({ op }) => op === "agent.relaunch");

    await expect(
      dialog.getByRole("button", { name: text.cancel }),
    ).toBeFocused();
    expect(await relaunches()).toHaveLength(1);
    expect((await relaunches())[0]?.args).not.toHaveProperty(
      "confirm_full_limit",
    );
    await dialog
      .getByRole("button", { name: text.resume, exact: true })
      .click();
    await expect(dialog).toHaveCount(0);
    await expect.poll(() => heldRelaunches(page)).toBe(1);
    expect(await heldRelaunches(page, true)).toBe(1);
    await expect(press).toHaveCount(0);
    const attempts = await relaunches();
    expect(attempts).toHaveLength(2);
    expect(attempts[1]?.args).toMatchObject({
      session: "resume",
      expect_account_id: snapshot.account,
      confirm_full_limit: { read_at: snapshot.readAt },
    });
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

test(
  "phone Back cancels the full-limit question even if the project stays mounted",
  { tag: "@webkit" },
  async ({ page }) => {
    const { dialog } = await openFullLimit(
      page,
      390,
      "en",
      true,
      undefined,
      "agents",
    );
    await page.evaluate(() => {
      const project = location.href;
      history.replaceState(null, "", "/");
      history.pushState(null, "", project);
    });
    await page.goBack();
    await expect(page).toHaveURL(new URL("/", page.url()).href);
    await expect(dialog).toHaveCount(0);
    await page.goForward();
    await expect(page.locator("#project-title")).toBeVisible();
    await expect(dialog).toHaveCount(0);
    expect(
      (await controlRequests(page))
        .filter(({ op }) => op === "agent.relaunch")
        .map(({ args }) => args.confirm_full_limit),
    ).toEqual([undefined]);
  },
);

test(
  "opening another project cancels the full-limit question",
  { tag: "@webkit" },
  async ({ page }) => {
    const { dialog, press } = await openFullLimit(
      page,
      1200,
      "en",
      true,
      undefined,
      "agents",
    );
    const address = `/?project=${singleProject.id}`;
    // Navigate within the app so the previous project and its draft stay mounted.
    await page.evaluate((address) => {
      history.pushState(null, "", address);
      window.dispatchEvent(new PopStateEvent("popstate"));
    }, address);
    await expect(page.locator("#project-title")).toHaveText(singleProject.name);
    await expect(dialog).toHaveCount(0);
    await expect
      .poll(() =>
        press.evaluateAll((buttons) =>
          buttons.some((button) => button === document.activeElement),
        ),
      )
      .toBe(false);
    expect(
      (await controlRequests(page))
        .filter(({ op }) => op === "agent.relaunch")
        .map(({ args }) => args.confirm_full_limit),
    ).toEqual([undefined]);
  },
);

test(
  "other agents starting and stopping leave the full-limit question open",
  {
    annotation: {
      type: "why-engines",
      description: "Focus and continued consent after live roster updates",
    },
  },
  async ({ page }) => {
    const worker = terminals[0]!;
    const neighbor = (
      roleId: string,
      tabId: string,
      title: string,
      position: number,
      state: Common_Terminal["state"],
    ) => {
      const tab: Common_Terminal = {
        ...worker,
        id: tabId,
        title,
        title_user: title,
        position,
        state,
        agent: { ...worker.agent!, role_id: roleId },
      };
      const role: Common_AdapterRole = {
        ...roles[1]!,
        id: roleId,
        key: title.toLowerCase(),
        title,
        terminal_id: tabId,
        control: {
          set: "worker",
          started_by: { kind: "owner" },
          keep: null,
          launch: null,
        },
      };
      return { tab, role };
    };
    const first = neighbor(
      "00000000-0000-4000-8000-0000000000b1",
      "00000000-0000-4000-8000-0000000000a1",
      "Designer",
      1,
      "running",
    );
    const second = neighbor(
      "00000000-0000-4000-8000-0000000000b2",
      "00000000-0000-4000-8000-0000000000a2",
      "Writer",
      2,
      "exited",
    );
    const { dialog, show, snapshot, text } = await openFullLimit(
      page,
      1200,
      "en",
      true,
      undefined,
      "agents",
      "click",
      [first, second],
    );
    const cancel = dialog.getByRole("button", { name: text.cancel });
    const requests = async () =>
      (await controlRequests(page))
        .filter(({ op }) => op === "agent.relaunch")
        .map(({ args }) => args.confirm_full_limit);
    const update = async (tab: Common_Terminal, stopped: boolean) => {
      await publishTerminal(page, {
        ...tab,
        state: stopped ? "exited" : "running",
      });
      const row = page.locator(`[data-opener="roster:${tab.id}"]`);
      await expect(row).toBeVisible();
      if (stopped) await expect(row).toHaveAttribute("data-stopped", "");
      else await expect(row).not.toHaveAttribute("data-stopped");
      await expect(
        dialog,
        "the full-limit question survives an unrelated terminal update",
      ).toBeVisible();
      await expect(cancel).toBeFocused();
    };
    await update(first.tab, true);
    await update(second.tab, false);
    await cancel.click();
    await expect(dialog).toHaveCount(0);
    expect(await requests()).toEqual([undefined]);

    await show();
    await update(second.tab, true);
    await update(first.tab, false);
    await dialog
      .getByRole("button", { name: text.resume, exact: true })
      .click();
    await expect(dialog).toHaveCount(0);
    await expect.poll(() => heldRelaunches(page)).toBe(1);
    expect(await heldRelaunches(page, true)).toBe(1);
    await expect
      .poll(requests)
      .toEqual([
        undefined,
        undefined,
        { read_at: snapshot.readAt, confirm_extra_charge: true },
      ]);
  },
);

test(
  "a new session asks about the full Claude choice of a stopped Codex role",
  { tag: "@webkit" },
  async ({ page }) => {
    const account = { ...accounts[0]!, overage: "none" as const };
    const previous = terminals[0]!;
    const role = { ...roles[1]!, client: "codex" as const, model: "gpt-5.6" };
    const readAt = "2026-12-27T07:00:00.000Z";
    await page.setViewportSize({ width: 1200, height: 800 });
    await page.addInitScript(() =>
      localStorage.setItem("ade.ui.language.v1", "en"),
    );
    await addControlCore(page, {
      available: true,
      approvals: [],
      sessions: [],
      consents: [],
      accounts: [account, accounts[2]!],
      roles: [role],
      terminals: [
        {
          ...previous,
          state: "exited",
          accounts: [
            {
              client: "codex",
              account_id: accounts[2]!.id,
              resolved_by: "role",
            },
          ],
          agent: {
            ...previous.agent!,
            client: "codex",
            model: "gpt-5.6",
            session: {
              ...previous.agent!.session,
              client: "codex",
              resumable: false,
            },
          },
        },
      ],
      launches: ["started"],
      fullLimit: { account: account.id, readAt },
      planPreviews: {
        [role.id]: {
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
    await page.goto(
      `/?project=${role.project_id}&tab=terminals&terminal=${previous.id}`,
    );
    await expect
      .poll(() => planQuestions(page))
      .toContainEqual(
        expect.objectContaining({ role_id: role.id, session: "new" }),
      );
    await page
      .locator(".project-terminals")
      .getByRole("button", {
        name: en.terminal.role.start,
        exact: true,
      })
      .click();
    const text = en.core.launchAccount.fullLimit;
    const dialog = page.getByRole("dialog", { name: text.full(account.label) });
    await expect(
      dialog.getByText(text.startQuestion, { exact: true }),
    ).toBeVisible();
    await dialog.getByRole("button", { name: text.start, exact: true }).click();
    await expect
      .poll(async () =>
        (await controlRequests(page))
          .filter(({ op }) => op === "agent.relaunch")
          .map(({ args }) => args),
      )
      .toMatchObject([
        { session: "new", expect_account_id: account.id },
        {
          session: "new",
          expect_account_id: account.id,
          confirm_full_limit: { read_at: readAt },
        },
      ]);
  },
);

test(
  "a second question names changed charges and waits for a new yes",
  { tag: "@webkit" },
  async ({ page }) => {
    const { dialog, text, snapshot } = await openFullLimit(
      page,
      390,
      "en",
      false,
      undefined,
      "global",
      "changing-terms",
    );
    const yes = dialog.getByRole("button", { name: text.resume, exact: true });
    await yes.click();
    await expect(
      dialog.getByText(en.core.launchAccount.overageStart, { exact: true }),
    ).toBeVisible();
    await expect(
      dialog.getByRole("button", { name: text.cancel }),
    ).toBeFocused();
    const attempts = async () =>
      (await controlRequests(page))
        .filter(({ op }) => op === "agent.relaunch")
        .map(({ args }) => args.confirm_full_limit);
    expect(await attempts()).toEqual([undefined, { read_at: snapshot.readAt }]);
    await yes.click();
    await expect(dialog).toHaveCount(0);
    await expect
      .poll(attempts)
      .toEqual([
        undefined,
        { read_at: snapshot.readAt },
        { read_at: snapshot.readAt, confirm_extra_charge: true },
      ]);
  },
);

test(
  "holding Enter on Resume leaves the spending question open",
  { tag: "@webkit" },
  async ({ page }) => {
    const { dialog, text, press } = await openFullLimit(page, 390, "en", true);
    await page.keyboard.press("Escape");
    await expect(press).toBeFocused();

    await page.keyboard.down("Enter");
    const cancel = dialog.getByRole("button", { name: text.cancel });
    await expect(cancel).toBeFocused();
    await page.keyboard.down("Enter");
    await page.keyboard.up("Enter");

    await expect(
      dialog,
      "a held Enter must leave the question open",
    ).toBeVisible();
    await expect(cancel).toBeFocused();
    const attempts = (await controlRequests(page)).filter(
      ({ op }) => op === "agent.relaunch",
    );
    expect(attempts.map(({ args }) => args.confirm_full_limit)).toEqual([
      undefined,
      undefined,
    ]);
  },
);

for (const planned of [true, false]) {
  test(
    planned
      ? "ADE-1010 two full accounts offer the account picker instead of confirmation"
      : "ADE-1010 two full accounts without a plan explain the limit and offer the picker",
    { tag: "@webkit" },
    async ({ page }) => {
      const { panel, refusal, hint, reset } = await openFullAccountChoice(
        page,
        1200,
        "en",
        planned,
      );
      await expect(refusal).toContainText(
        planned
          ? en.core.planRefused.limits(false, reset)
          : en.core.launchAccount.noPlanLimits(reset),
      );
      await expect(page.locator(".full-limit-dialog[open]")).toHaveCount(0);
      await expect(hint).toHaveText("Choose an account and start");
      await hint.click();
      const account = panel.locator(".handover-account").getByRole("combobox");
      await expect(account).toBeVisible();
      await expect(account, "the account picker receives focus").toBeFocused();
      expect(
        (await controlRequests(page)).filter(
          ({ op }) => op === "agent.relaunch",
        ),
      ).toHaveLength(1);
    },
  );
}

test(
  "ADE-1010 switching terminal tabs cancels the full account question",
  { tag: "@webkit" },
  async ({ page }) => {
    const account = { ...accounts[0]!, overage: "possible" as const };
    const previous = terminals[0]!;
    const role = roles[1]!;
    const other = {
      ...terminals[1]!,
      project_id: role.project_id,
      title_user: "Shell",
      shell: { program: "/usr/bin/bash", args: [] },
      agent: undefined,
      accounts: [],
      position: 1,
    };
    const readAt = "2026-12-27T07:00:00.000Z";
    const stopped = {
      ...previous,
      state: "lost" as const,
      restore_limit: { resets_at: null },
      accounts: [
        {
          client: account.client,
          account_id: account.id,
          resolved_by: "role" as const,
        },
      ],
      agent: {
        ...previous.agent!,
        client: account.client,
        model: role.model,
        session: {
          ...previous.agent!.session,
          client: account.client,
          resumable: true,
          verification: "verified" as const,
        },
      },
    };
    await page.setViewportSize({ width: 1200, height: 800 });
    await page.addInitScript(() =>
      localStorage.setItem("ade.ui.language.v1", "en"),
    );
    await addControlCore(page, {
      available: true,
      approvals: [],
      sessions: [],
      consents: [],
      accounts: [account],
      roles: [role],
      terminals: [stopped, other],
      launches: ["started"],
      fullLimit: { account: account.id, readAt, mayChargeExtra: true },
      planPreviews: {
        [role.id]: {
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
            client: account.client,
            applies: true,
            reason: "vendor_limit_reached",
            retry_at: null,
          },
        },
      },
    });
    const project = `/?project=${role.project_id}`;
    const original = `${project}&tab=terminals&terminal=${previous.id}`;
    await page.goto(original);
    const start = page.locator(".project-terminals").getByRole("button", {
      name: en.terminal.role.start,
      exact: true,
    });
    await start.click();
    const text = en.core.launchAccount.fullLimit;
    const dialog = page.getByRole("dialog", { name: text.full(account.label) });
    await expect(dialog).toBeVisible();
    await expect(
      dialog.getByText(en.core.launchAccount.overageStart, { exact: true }),
    ).toBeVisible();
    await expect(
      dialog.getByRole("button", { name: text.cancel }),
    ).toBeFocused();

    const address = page.url();
    const otherTab = page.locator(`[role="tab"][data-terminal="${other.id}"]`);
    // A background selection can change the terminal while the dialog is modal.
    await otherTab.dispatchEvent("click");
    await expect(otherTab).toHaveAttribute("aria-selected", "true");
    await expect(page).toHaveURL(address);
    await expect(dialog).toHaveCount(0);
    await page.locator(`[role="tab"][data-terminal="${previous.id}"]`).click();
    await expect(start).toBeVisible();
    await expect(dialog).toHaveCount(0);
    const requests = (await controlRequests(page)).filter(
      ({ op }) => op === "agent.relaunch" || op === "agent.stop",
    );
    expect(requests.map(({ op }) => op)).toEqual(["agent.relaunch"]);
    expect(requests[0]?.args.confirm_full_limit).toBeUndefined();
  },
);

test(
  "ADE-1010 a full chosen Codex account asks about credits before starting",
  {
    annotation: {
      type: "why-engines",
      description:
        "The full Codex preflight was reported in WebKit and must also allow the question in Chromium",
    },
  },
  async ({ page }) => {
    const subscription = accounts[2]!;
    const account: Common_Account = {
      ...subscription,
      label: "Codex subscription",
      kind: "subscription",
      overage: "none",
      sign_in: { ...subscription.sign_in, method: "chatgpt" },
    };
    const previous = terminals[0]!;
    const role = { ...roles[1]!, client: account.client, model: "gpt-5.6" };
    const stopped: Common_Terminal = {
      ...previous,
      state: "lost",
      restore_limit: { resets_at: null },
      accounts: [
        { client: account.client, account_id: account.id, resolved_by: "role" },
      ],
      agent: {
        ...previous.agent!,
        client: account.client,
        model: role.model,
        session: {
          ...previous.agent!.session,
          client: account.client,
          resumable: true,
          verification: "verified",
        },
      },
    };
    const readAt = "2026-12-27T07:00:00.000Z";
    await page.setViewportSize({ width: 1200, height: 800 });
    await page.addInitScript(() =>
      localStorage.setItem("ade.ui.language.v1", "en"),
    );
    await addControlCore(page, {
      available: true,
      approvals: [],
      sessions: [],
      consents: [],
      accounts: [account],
      roles: [role],
      terminals: [stopped],
      launches: ["started"],
      fullLimit: { account: account.id, readAt, mayChargeExtra: true },
      planPreviews: {
        [role.id]: {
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
            client: account.client,
            applies: true,
            reason: "vendor_limit_reached",
            retry_at: null,
          },
        },
      },
    });
    await page.goto(
      `/?project=${role.project_id}&tab=terminals&terminal=${previous.id}`,
    );
    await page
      .locator(".project-terminals")
      .getByRole("button", {
        name: en.terminal.role.start,
        exact: true,
      })
      .click();
    const text = en.core.launchAccount.fullLimit;
    const dialog = page.getByRole("dialog", { name: text.full(account.label) });
    await expect(
      dialog,
      "a full Codex subscription must offer confirmation",
    ).toBeVisible();
    await expect(
      dialog.getByText(en.core.launchAccount.overageStart, { exact: true }),
    ).toBeVisible();
    const cancel = dialog.getByRole("button", { name: text.cancel });
    await expect(cancel).toBeFocused();
    await cancel.click();
    await expect(dialog).toHaveCount(0);
    const attempts = (await controlRequests(page)).filter(
      ({ op }) => op === "agent.relaunch" || op === "agent.stop",
    );
    expect(attempts.map(({ op }) => op)).toEqual(["agent.relaunch"]);
    expect(attempts[0]?.args.confirm_full_limit).toBeUndefined();
  },
);

test(
  "a saved PM without a plan starts on its default full account without pinning it",
  {
    annotation: {
      type: "why-engines",
      description:
        "The saved card and confirmation use native button focus in both desktop engines.",
    },
  },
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
      fullLimit: { account: account.id, readAt, refusesResolve: true },
    });
    await page.goto(`/?project=${pm.project_id}&tab=agents`);
    const card = page.locator(".saved-role-start");
    await expect(card).toBeVisible();
    const press = card.getByRole("button", {
      name: ru.team.roster.live.start(pm.title),
      exact: true,
    });
    await expect(
      press,
      "the full default account must leave Start available",
    ).toBeEnabled();
    await press.click();
    const text = ru.core.launchAccount.fullLimit;
    const dialog = page.getByRole("dialog", { name: text.full(account.label) });
    await expect(
      dialog.getByRole("button", { name: text.cancel }),
    ).toBeFocused();
    const attempts = async () =>
      (await controlRequests(page))
        .filter(({ op }) => op === "agent.start")
        .map(({ args }) => args);
    await expect.poll(attempts).toHaveLength(1);
    expect((await attempts())[0]).not.toHaveProperty("confirm_full_limit");

    await dialog.getByRole("button", { name: text.start, exact: true }).click();
    await expect.poll(attempts).toHaveLength(2);
    const [first, accepted] = await attempts();
    expect(first).not.toHaveProperty("account_id");
    expect(
      accepted,
      "confirmation must keep using the default",
    ).not.toHaveProperty("account_id");
    expect(accepted).toMatchObject({
      expect_account_id: account.id,
      confirm_full_limit: { read_at: readAt },
    });
    await expect(dialog).toHaveCount(0);
  },
);

test(
  "a saved PM retries on the sole full account when no default is set",
  {
    annotation: {
      type: "why-engines",
      description:
        "Both engines exercise the saved Start button and the confirmation dialog.",
    },
  },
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
      fullLimit: {
        account: account.id,
        readAt,
        refusesResolve: true,
        noDefault: true,
      },
    });
    await page.goto(`/?project=${pm.project_id}&tab=agents`);
    await page
      .locator(".saved-role-start")
      .getByRole("button", {
        name: ru.team.roster.live.start(pm.title),
        exact: true,
      })
      .click();

    const text = ru.core.launchAccount.fullLimit;
    const dialog = page.getByRole("dialog", { name: text.full(account.label) });
    await expect(
      dialog.getByRole("button", { name: text.cancel }),
    ).toBeFocused();
    const attempts = async () =>
      (await controlRequests(page))
        .filter(({ op }) => op === "agent.start")
        .map(({ args }) => args);
    const [first] = await attempts();
    expect(await attempts()).toHaveLength(1);
    expect(first).not.toHaveProperty("account_id");
    expect(first).not.toHaveProperty("confirm_full_limit");

    await dialog.getByRole("button", { name: text.start, exact: true }).click();
    await expect.poll(attempts).toHaveLength(2);
    expect(
      (await attempts())[1],
      "without a default, the confirmed start must name the offered account",
    ).toMatchObject({
      account_id: account.id,
      expect_account_id: account.id,
      confirm_full_limit: { read_at: readAt },
    });
    await expect(dialog).toHaveCount(0);
  },
);

for (const scenario of ["full", "older core", "unknown"] as const) {
  test(
    `89b payer review: a ${scenario} limit question for a Codex conversation`,
    {
      annotation: {
        type: "why-engines",
        description:
          "Both engines must show the payer warning before a limit confirmation and keep focus on Cancel.",
      },
    },
    async ({ page }) => {
      const account: Common_Account = {
        ...accounts[0]!,
        client: "codex",
        label: "Подписка Codex",
        overage: "none",
        sign_in: { ...accounts[0]!.sign_in, method: "chatgpt" },
      };
      const original = terminals[0]!;
      const tab: Common_Terminal = {
        ...original,
        state: "lost",
        accounts: [
          { client: "codex", account_id: account.id, resolved_by: "role" },
        ],
        agent: {
          ...original.agent!,
          client: "codex",
          session: {
            ...original.agent!.session,
            client: "codex",
            resumable: true,
            verification: "verified",
          },
        },
      };
      const paidElsewhere = { kind: "way" } as const;
      const readAt = "2026-12-27T07:00:00.000Z";
      const offerId = "5ed392f8-2cfd-44cb-8495-6f8d45e59f45";
      await page.setViewportSize({ width: 390, height: 844 });
      await page.addInitScript(() =>
        localStorage.setItem("ade.ui.language.v1", "ru"),
      );
      await addControlCore(page, {
        available: true,
        approvals: [],
        sessions: [],
        consents: [],
        accounts: [account],
        roles: [{ ...roles[1]!, client: "codex" }],
        terminals: [tab],
        launches: ["started"],
        ...(scenario === "unknown"
          ? {
              unknownLimit: {
                account: account.id,
                name: account.label,
                offerId,
                mayChargeExtra: true,
                paidElsewhere,
              },
            }
          : {
              fullLimit: {
                account: account.id,
                readAt,
                refusesResolve: true,
                ...(scenario === "full" && { paidElsewhere }),
              },
            }),
      });
      await page.goto("/?section=agents");
      const text = ru.core.launchAccount.fullLimit;
      await page
        .locator(".global-roster-relaunch")
        .getByRole("button", {
          name: text.resume,
          exact: true,
        })
        .click();
      const dialog = page.getByRole("dialog", {
        name: (scenario === "unknown" ? text.unknown : text.full)(
          account.label,
        ),
      });
      await expect(dialog).toBeVisible();
      const firstSentence = ru.waiting.payer.unknown(paidElsewhere);
      const warning = dialog.getByText(
        scenario === "older core"
          ? firstSentence
          : `${firstSentence} ${ru.waiting.payer.resumeCodex}`,
        {
          exact: scenario !== "older core",
        },
      );
      if (scenario === "older core") await expect(warning).toHaveCount(0);
      else {
        await expect(
          warning,
          "Limit confirmation names the conversation payer",
        ).toBeVisible();
        if (scenario === "unknown") {
          const extra = dialog.getByText(ru.core.launchAccount.overageStart, {
            exact: true,
          });
          await expect(extra).toBeVisible();
          expect((await warning.boundingBox())!.y).toBeLessThan(
            (await extra.boundingBox())!.y,
          );
        }
      }
      await expect(
        dialog.getByRole("button", { name: text.cancel }),
      ).toBeFocused();
      const attempts = async () =>
        (await controlRequests(page)).filter(
          ({ op }) => op === "agent.relaunch",
        );
      const first = await attempts();
      expect(first).toHaveLength(1);
      expect(first[0]?.args).toMatchObject({ session: "resume" });
      expect(first[0]?.args).not.toHaveProperty("confirm_full_limit");
      expect(first[0]?.args).not.toHaveProperty("confirm_unknown_limit");
      if (scenario === "older core") {
        await dialog.getByRole("button", { name: text.cancel }).click();
        expect(await attempts()).toHaveLength(1);
      } else {
        await dialog
          .getByRole("button", { name: text.resume, exact: true })
          .click();
        await expect.poll(attempts).toHaveLength(2);
        const second = (await attempts())[1]?.args as Args<"agent.relaunch">;
        expect(second.session).toBe("resume");
        if (scenario === "unknown")
          expect(second.confirm_unknown_limit).toEqual({
            offer_id: offerId,
            confirm_extra_charge: true,
          });
        else expect(second.confirm_full_limit).toEqual({ read_at: readAt });
      }
    },
  );
}

for (const width of [390, 1440]) {
  for (const locale of ["ru", "en"] as const) {
    test(
      `ADE-1211 frames resume ${locale} ${width}`,
      { tag: "@webkit" },
      async ({ page }, info) => {
        const words = locale === "ru" ? ru : en;
        await page.setViewportSize({
          width,
          height: width === 390 ? 844 : 900,
        });
        await page.addInitScript(
          (locale) => localStorage.setItem("ade.ui.language.v1", locale),
          locale,
        );
        const account: Common_Account = {
          ...accounts[0]!,
          client: "codex",
          label: locale === "ru" ? "Подписка Codex" : "Codex subscription",
          overage: "none",
          sign_in: { ...accounts[0]!.sign_in, method: "chatgpt" },
        };
        const original = terminals[0]!;
        const tab: Common_Terminal = {
          ...original,
          state: "lost",
          accounts: [
            { client: "codex", account_id: account.id, resolved_by: "role" },
          ],
          agent: {
            ...original.agent!,
            client: "codex",
            session: {
              ...original.agent!.session,
              client: "codex",
              resumable: true,
              verification: "verified",
            },
          },
        };
        const paidElsewhere = { kind: "way" } as const;

        const offerId = "5ed392f8-2cfd-44cb-8495-6f8d45e59f45";
        await addControlCore(page, {
          available: true,
          approvals: [],
          sessions: [],
          consents: [],
          accounts: [account],
          roles: [{ ...roles[1]!, client: "codex" }],
          terminals: [tab],
          launches: ["started"],
          unknownLimit: {
            account: account.id,
            name: account.label,
            offerId,
            mayChargeExtra: true,
            paidElsewhere,
          },
        });
        await page.goto("/?section=agents");
        const text = words.core.launchAccount.fullLimit;
        await page
          .locator(".global-roster-relaunch")
          .getByRole("button", {
            name: text.resume,
            exact: true,
          })
          .click();
        const dialog = page.getByRole("dialog", {
          name: text.unknown(account.label),
        });
        await expect(dialog).toBeVisible();
        const firstSentence = words.waiting.payer.unknown(paidElsewhere);
        const warning = dialog.getByText(
          `${firstSentence} ${words.waiting.payer.resumeCodex}`,
          { exact: true },
        );
        await expect(warning).toBeVisible();
        await expect(
          dialog.getByRole("button", { name: text.cancel }),
        ).toBeFocused();
        const attempts = async () =>
          (await controlRequests(page)).filter(
            ({ op }) => op === "agent.relaunch",
          );

        const first = await attempts();
        expect(first).toHaveLength(1);
        expect(first[0]?.args).toMatchObject({ session: "resume" });
        expect(first[0]?.args).not.toHaveProperty("confirm_unknown_limit");

        await shot(page, {
          path: info.outputPath(`ade-1211-resume-${locale}-${width}.png`),
          fullPage: true,
        });
      },
    );
  }
}
