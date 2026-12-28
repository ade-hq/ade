import { expect, test, type Locator, type Page } from "@playwright/test";
import { ru } from "../src/i18n/ru";
import type { Result } from "../src/ipc/wire";
import type {
  Common_Account,
  Common_ProjectCreation,
  Common_Terminal,
  Terminals_PastSession,
} from "../src/ipc/wire.generated";
import {
  accounts,
  addControlCore,
  ago,
  controlRequests,
  mainAccount,
  roles,
  singleId,
  teamId,
  terminals,
  updateAccount,
  type ControlSetup,
} from "./support/control-core";
import { shot } from "./support/core-build";
import {
  addLateAnswers,
  answerIsLate,
  answerWith,
  holdAnswers,
  publishEvent,
  receivedTimes,
  refuseFromLoad,
  releaseAnswers,
  sentTimes,
} from "./support/late-answer";

const roleText = ru.terminal.role;
const accountText = ru.core.launchAccount;
const rosterText = ru.team.roster.live;
const original = { ...accounts[0]!, overage: "none" as const };
const alternative = { ...accounts[1]!, overage: "none" as const };
const chargeable = { ...original, overage: "possible" as const };
const planOp = "account.plan.preview";
const engines = {
  tag: ["@chromium", "@nightly-webkit"],
  annotation: {
    type: "why-engines",
    description:
      "A focus change between pointer-down and click must keep the original terms.",
  },
};

function plan(
  account: Common_Account = original,
  transition: "start" | "resume" = "start",
  model = "claude-opus-5-5",
): Result<"account.plan.preview"> {
  return {
    outcome: null,
    active: null,
    next: { account_id: account.id, client: account.client, model, transition },
    limits: [],
    reason: null,
    retry_at: null,
    auto_move: false,
    skipped: [],
  };
}

function ended(source: Common_Terminal, resumable = false): Common_Terminal {
  return {
    ...source,
    state: "exited",
    exit: {
      status: { kind: "unix_code", code: 1 },
      reason: "exited",
      forced: false,
      at: ago(1),
    },
    agent: {
      ...source.agent!,
      state: "ended",
      state_since: ago(1),
      session: {
        ...source.agent!.session,
        verification: resumable ? "verified" : "unverified",
        resumable,
      },
    },
  };
}

async function setup(
  page: Page,
  overrides: Partial<ControlSetup> = {},
  hold?: string,
) {
  await page.setViewportSize({ width: 1024, height: 768 });
  await page.addInitScript(() =>
    localStorage.setItem("ade.ui.language.v1", "ru"),
  );
  await addLateAnswers(page, hold);
  await addControlCore(page, {
    available: true,
    approvals: [],
    sessions: [],
    consents: [],
    accounts: [original, alternative],
    launches: ["no_account", "no_account"],
    ...overrides,
  });
}

async function withTerminal(
  page: Page,
  terminal: Common_Terminal,
  tab: string,
) {
  const role = roles.find(({ id }) => id === terminal.agent!.role_id)!;
  const global = tab === "global";
  await setup(
    page,
    {
      terminals: [terminal],
      roles: [{ ...role, state: terminal.agent!.state }],
      planPreviews: global
        ? undefined
        : {
            [role.id]: plan(),
          },
      handoverFiles: [],
      dialogueTurn: null,
    },
    global ? "account.resolve" : undefined,
  );
  await page.goto(
    global
      ? "/?section=agents"
      : `/?project=${terminal.project_id}&tab=${tab}&terminal=${terminal.id}`,
  );
  if (global) {
    await answerIsLate(page);
    await answerWith(page, "account.resolve", resolution(original));
    await releaseAnswers(page);
  }
}

async function blur(page: Page) {
  await page.evaluate(
    () =>
      new Promise<void>((resolve) => {
        window.dispatchEvent(new Event("blur"));
        setTimeout(resolve, 0);
      }),
  );
}

async function clickFromPointer(button: Locator) {
  await expect(button).toBeEnabled();
  await button.dispatchEvent("click", {
    bubbles: true,
    cancelable: true,
    detail: 1,
  });
}

/**
 * Reproduce the click that reaches the same control after the window loses focus.
 * Target identity is checked separately so a remount cannot pass as a blocked submit.
 */
async function clickAfterBlur(button: Locator, change: () => Promise<void>) {
  await expect(button).toBeEnabled();
  const pressed = await button.elementHandle();
  try {
    await button.dispatchEvent("pointerdown", {
      button: 0,
      buttons: 1,
      pointerId: 1,
      pointerType: "mouse",
      bubbles: true,
    });
    await blur(button.page());
    await change();
    expect(
      await button.evaluate((current, initial) => current === initial, pressed),
      "the release reaches the button that was pressed",
    ).toBe(true);
    await button.dispatchEvent("pointerup", {
      button: 0,
      pointerId: 1,
      pointerType: "mouse",
      bubbles: true,
    });
    await clickFromPointer(button);
  } finally {
    await pressed.dispose();
  }
}

async function expectNoRequest(page: Page, operation: string, before = 0) {
  await page.evaluate(
    () =>
      new Promise<void>((resolve) =>
        requestAnimationFrame(() => requestAnimationFrame(() => resolve())),
      ),
  );
  const count = await sentTimes(page, operation);
  expect(count, "changed terms were accepted").toBe(before);
}

async function expectFreshPress(
  button: Locator,
  operation: string,
  before = 0,
) {
  const page = button.page();
  await button.click();
  await expect.poll(() => sentTimes(page, operation)).toBe(before + 1);
  await expectNoRequest(page, operation, before + 1);
}

async function changePlan(
  page: Page,
  next: Result<"account.plan.preview">,
  projectId = teamId,
) {
  await answerWith(page, planOp, next);
  await publishEvent(page, "account.project.updated", 80, {
    settings: { project_id: projectId, auto_move: false, allowed: [] },
  });
}

test.describe.configure({ mode: "parallel" });

test.describe("ADE-1096 start terms", () => {
  for (const surface of [
    "project roster",
    "global roster",
    "single-agent tab",
    "Dialogue header",
  ] as const) {
    test(
      `${surface} Start refuses a pointer click without its own down`,
      engines,
      async ({ page }) => {
        const single = surface === "single-agent tab";
        const global = surface === "global roster";
        const terminal = ended(terminals[single ? 1 : 0]!);
        if (global) terminal.state = "lost";
        await withTerminal(
          page,
          terminal,
          surface === "global roster"
            ? "global"
            : single
              ? "overview"
              : surface === "project roster"
                ? "agents"
                : "terminals",
        );
        if (surface === "Dialogue header") {
          await page.locator(".terminal-head .role-tab-dialog").click();
          await expect(page.locator(".role-view-dialogue")).toBeVisible();
        }
        const roster = surface === "project roster";
        const start = roster
          ? page.getByRole("button", {
              name: rosterText.start(terminal.title),
              exact: true,
            })
          : global
            ? page.locator(".global-roster-relaunch").getByRole("button", {
                name: roleText.newSession,
                exact: true,
              })
            : page
                .locator(".role-tab-header:visible")
                .getByRole("button", { name: roleText.start, exact: true });
        await expect(start).toBeEnabled();
        const cost = page
          .locator(".role-launch-cost:visible")
          .filter({
            hasText:
              /Когда лимит подписки кончится, .+ тратить|Когда лимит подписки кончится, могут тратиться/,
          })
          .first();
        await expect(cost).toHaveCount(0);
        await blur(page);
        if (global)
          await answerWith(page, "account.resolve", resolution(chargeable));
        await updateAccount(page, chargeable);
        await expect(cost).toBeVisible();
        await clickFromPointer(start);
        await expectNoRequest(page, "agent.relaunch");
        await start.focus();
        await page.keyboard.press("Enter");
        await expect.poll(() => sentTimes(page, "agent.relaunch")).toBe(1);
      },
    );
  }

  test(
    "first Start in the project roster cannot use a different plan account after blur",
    engines,
    async ({ page }) => {
      const waiting = { ...roles[0]!, model: null };
      await setup(page, {
        roles: [waiting],
        terminals: [],
        planPreviews: { [waiting.id]: plan() },
      });
      await page.goto(`/?project=${teamId}&tab=agents`);
      const row = page.locator(
        `.agent-row-waiting[data-role-key="${waiting.key}"]`,
      );
      const button = row.getByRole("button", {
        name: rosterText.start(waiting.title),
        exact: true,
      });
      await expect(row.getByText(/Opus 5\.5/i)).toBeVisible();
      await clickAfterBlur(button, async () => {
        await changePlan(page, plan(alternative, "start", "claude-sonnet-4-6"));
        await expect(row.getByText(/Sonnet 4\.6/i)).toBeVisible();
      });
      await expectNoRequest(page, "agent.start");
      await expectFreshPress(button, "agent.start");
    },
  );

  test(
    "a saved single agent cannot accept a new Google Cloud warning after blur",
    engines,
    async ({ page }) => {
      const waiting = {
        ...roles[2]!,
        client: google.client,
        model: null,
        terminal_id: null,
        state: "never_started" as const,
      };
      await setup(page, {
        accounts: [google],
        roles: [waiting],
        terminals: [],
        planPreviews: { [waiting.id]: plan(google, "start", "gemini-3-flash") },
      });
      await page.goto(`/?project=${singleId}&tab=overview`);
      const card = page.locator(".single-agent-idle");
      const button = card.getByRole("button", {
        name: rosterText.start(waiting.title),
        exact: true,
      });
      const warning = card.getByText(ru.core.antigravityRoute.warning, {
        exact: true,
      });
      await expect(warning).toHaveCount(0);
      await clickAfterBlur(button, async () => {
        await updateAccount(page, googleCloud);
        await expect(warning).toBeVisible();
      });
      await expectNoRequest(page, "agent.start");
      await expectFreshPress(button, "agent.start");
    },
  );

  for (const single of [false, true]) {
    test(
      `${single ? "single-agent" : "team-agent"} form does not submit the newly drawn plan after blur`,
      engines,
      async ({ page }) => {
        const role = roles[single ? 2 : 0]!;
        await setup(
          page,
          {
            roles: [{ ...role, state: "ended", terminal_id: null }],
            terminals: [],
            planPreviews: { [role.id]: plan() },
          },
          planOp,
        );
        await page.goto(
          `/?project=${single ? singleId : teamId}&tab=${single ? "overview" : "agents"}`,
        );
        let form = page.locator(".single-agent-start:visible");
        if (single) {
          await page
            .getByRole("button", {
              name: ru.projectRun.startAgent,
              exact: true,
            })
            .click();
        } else {
          await page
            .getByRole("button", { name: ru.team.roster.add, exact: true })
            .click();
          form = page.getByRole("form", { name: ru.team.roleForm.title });
          await form
            .getByRole("radio", {
              name: ru.team.roleForm.areas.design,
              exact: true,
            })
            .check();
        }
        await answerIsLate(page);
        await answerWith(page, planOp, plan());
        await releaseAnswers(page);
        const button = single
          ? form.locator('button[type="submit"]')
          : form.getByRole("button", {
              name: rosterText.startShort,
              exact: true,
            });
        await expect(form.getByText(/Opus 5\.5/i).first()).toBeVisible();
        await clickAfterBlur(button, async () => {
          await changePlan(
            page,
            plan(alternative, "start", "claude-sonnet-4-6"),
            single ? singleId : teamId,
          );
          await expect(form.getByText(/Sonnet 4\.6/i).first()).toBeVisible();
        });
        await expectNoRequest(page, "agent.start");
        await expectFreshPress(button, "agent.start");
      },
    );
  }

  test(
    "the replacement form cannot submit the newly named account after blur",
    engines,
    async ({ page }) => {
      await withTerminal(page, ended(terminals[0]!), "terminals");
      await page.locator(".terminal-head .role-tab-more").click();
      await page
        .getByRole("group", { name: roleText.more })
        .getByRole("button", { name: ru.handover.menu, exact: true })
        .click();
      const form = page.getByRole("dialog", { name: ru.handover.title });
      const account = form.getByRole("combobox", {
        name: ru.handover.account,
        exact: true,
      });
      await expect(account).toContainText(original.label);
      const button = form.getByRole("button", {
        name: ru.handover.submit,
        exact: true,
      });
      await clickAfterBlur(button, async () => {
        await changePlan(page, plan(alternative));
        await expect(account).toContainText(alternative.label);
      });
      await expectNoRequest(page, "agent.relaunch");
      expect(
        (await controlRequests(page)).filter(
          ({ op }) => op === "agent.handover_confirm",
        ),
      ).toEqual([]);
      await expectFreshPress(button, "agent.relaunch");
    },
  );

  test(
    "retry by the plan cannot agree to a different alternative account after blur",
    engines,
    async ({ page }) => {
      const terminal = ended(terminals[0]!);
      const role = roles[1]!;
      const blockedPlan = (
        next: Common_Account,
      ): Result<"account.plan.preview"> => ({
        ...plan(next),
        choice: {
          account_id: mainAccount,
          client: original.client,
          applies: true,
          reason: "signed_out",
          retry_at: null,
        },
      });
      await setup(page, {
        accounts: [
          {
            ...original,
            sign_in: { ...original.sign_in, state: "signed_out" },
          },
          alternative,
          { ...accounts[3]!, overage: "none" },
        ],
        roles: [{ ...role, state: "ended" }],
        terminals: [terminal],
        planPreviews: { [role.id]: blockedPlan(alternative) },
      });
      await page.goto(`/?project=${teamId}&tab=agents`);
      await page
        .getByRole("button", {
          name: rosterText.start(terminal.title),
          exact: true,
        })
        .click();
      const third = { ...accounts[3]!, overage: "none" as const };
      const refusal = page
        .locator(".roster-item")
        .filter({
          has: page.locator(`[data-opener="roster:${terminal.id}"]`),
        })
        .getByRole("alert");
      const button = refusal.locator("button.primary");
      await expect(button).toHaveText(
        accountText.startByPlan(alternative.label),
      );
      const before = await sentTimes(page, "agent.relaunch");
      await clickAfterBlur(button, async () => {
        await answerWith(page, planOp, blockedPlan(third));
        await updateAccount(page, { ...third, updated_at: ago(0) });
        await expect(button).toHaveText(accountText.startByPlan(third.label));
      });
      await expectNoRequest(page, "agent.relaunch", before);
      await expectFreshPress(button, "agent.relaunch", before);
    },
  );
});

const history: Terminals_PastSession[] = [
  {
    client: "claude_code",
    account_id: original.id,
    session_id: "49a74f00-4a17-442e-b4ca-d660142e17d2",
    title: "Первый разговор",
    worktree_id: null,
    last_activity: ago(1),
    live: false,
    can_move_to_plan: false,
  },
  {
    client: "claude_code",
    account_id: alternative.id,
    session_id: "963a8320-62f6-4ad0-aa80-1eb94474dcde",
    title: "Второй разговор",
    worktree_id: null,
    last_activity: ago(2),
    live: false,
    can_move_to_plan: false,
  },
];

function resolution(account: Common_Account): Result<"account.resolve"> {
  return {
    account,
    binding: {
      account_id: account.id,
      client: account.client,
      resolved_by: "explicit",
    },
  };
}

test.describe("ADE-1096 outside review controls", () => {
  async function openRoleForm(page: Page, holdResolve = false) {
    await setup(
      page,
      {
        terminals: [],
        roles: [],
        planPreviews: {},
        ...(holdResolve ? { accounts: [chargeable, alternative] } : {}),
      },
      holdResolve ? "account.resolve" : undefined,
    );
    await page.goto(`/?project=${teamId}&tab=agents`);
    await answerWith(page, "account.resolve", {
      ...resolution(original),
      binding: {
        ...resolution(original).binding,
        resolved_by: "client_default",
      },
    } satisfies Result<"account.resolve">);
    await page
      .getByRole("button", { name: ru.team.roster.add, exact: true })
      .click();
    const form = page.getByRole("form", { name: ru.team.roleForm.title });
    await form
      .getByRole("textbox", { name: ru.team.roleForm.name, exact: true })
      .fill("Штатный агент");
    return form;
  }

  test(
    "a role form rejects charges changed on the default account during its press",
    engines,
    async ({ page }) => {
      const form = await openRoleForm(page);
      const start = form.locator('button[type="submit"]');
      await expect(start).toBeEnabled();
      await start.scrollIntoViewIfNeeded();
      const box = (await start.boundingBox())!;
      const x = box.x + box.width / 2;
      const y = box.y + box.height / 2;
      await page.mouse.move(x, y);
      await page.mouse.down();
      const latest = { ...chargeable, updated_at: ago(0) };
      await updateAccount(page, latest);
      await expect(start).toBeEnabled();
      await page.mouse.up();
      await expectNoRequest(page, "agent.start");

      await start.click();
      await expect.poll(() => sentTimes(page, "agent.start")).toBe(1);
      await expectNoRequest(page, "agent.start", 1);
    },
  );

  test(
    "a role form rejects a different default account named during its press",
    engines,
    async ({ page }) => {
      const form = await openRoleForm(page);
      const start = form.locator('button[type="submit"]');
      await expect(start).toBeEnabled();
      await start.scrollIntoViewIfNeeded();
      const box = (await start.boundingBox())!;
      await page.mouse.move(box.x + box.width / 2, box.y + box.height / 2);
      await page.mouse.down();
      const next = {
        ...alternative,
        is_default: true,
        overage: "possible" as const,
        updated_at: ago(0),
      };
      const resolved = resolution(next);
      await answerWith(page, "account.resolve", {
        ...resolved,
        binding: { ...resolved.binding, resolved_by: "client_default" },
      } satisfies Result<"account.resolve">);
      await updateAccount(page, {
        ...original,
        is_default: false,
        updated_at: ago(0),
      });
      await updateAccount(page, next);
      await page.mouse.up();
      await expectNoRequest(page, "agent.start");

      await expect(
        form.getByRole("combobox", { name: ru.terminal.single.account }),
      ).toContainText(next.label);
      await start.click();
      await expect.poll(() => sentTimes(page, "agent.start")).toBe(1);
      const requests = (await controlRequests(page)).filter(
        ({ op }) => op === "agent.start",
      );
      expect(requests).toHaveLength(1);
      expect(requests[0]?.args).toMatchObject({ expect_account_id: next.id });
      await expectNoRequest(page, "agent.start", 1);
    },
  );

  test(
    "holding Enter in the role name cannot start again after charges change",
    engines,
    async ({ page }) => {
      const form = await openRoleForm(page);
      await form
        .getByRole("combobox", {
          name: ru.terminal.single.account,
          exact: true,
        })
        .click();
      await page
        .getByRole("option", { name: original.label, exact: true })
        .click();
      const name = form.getByRole("textbox", {
        name: ru.team.roleForm.name,
        exact: true,
      });
      const start = form.locator('button[type="submit"]');
      await expect(start).toBeEnabled();
      await name.focus();
      await page.keyboard.down("Enter");
      await expect.poll(() => sentTimes(page, "agent.start")).toBe(1);
      await expect(start).toBeEnabled();
      await updateAccount(page, { ...chargeable, updated_at: ago(0) });
      await name.focus();
      await page.keyboard.down("Enter");
      await page.keyboard.up("Enter");
      await expectNoRequest(page, "agent.start", 1);

      await name.focus();
      await page.keyboard.press("Enter");
      await expect.poll(() => sentTimes(page, "agent.start")).toBe(2);
      await expectNoRequest(page, "agent.start", 2);
    },
  );

  test(
    "holding Enter makes new lines in the role's first task without starting",
    engines,
    async ({ page }) => {
      const form = await openRoleForm(page);
      const task = form.getByRole("textbox", {
        name: ru.team.roleForm.instruction,
        exact: true,
      });
      await expect(form.locator('button[type="submit"]')).toBeEnabled();
      await task.fill("Первая строка");
      await page.keyboard.down("End");
      await page.keyboard.up("End");
      await page.keyboard.down("Enter");
      await page.keyboard.down("Enter");
      await page.keyboard.down("Enter");
      await page.keyboard.up("Enter");
      await page.keyboard.insertText("Последняя строка");
      await expect(task, "the first task keeps all the new lines").toHaveValue(
        "Первая строка\n\n\nПоследняя строка",
      );
      await expectNoRequest(page, "agent.start");
    },
  );

  async function checkHeldEnterInModel(form: Locator, operation: string) {
    const page = form.page();
    const list = form.getByRole("combobox", {
      name: ru.modelPicker.model,
      exact: true,
    });
    const model = form.getByRole("textbox", {
      name: ru.modelPicker.custom,
      exact: true,
    });
    await list.click();
    await expect(
      page.getByRole("option", { name: ru.modelPicker.other, exact: true }),
    ).toBeVisible();
    await page.keyboard.press("End");
    // The first keydown belongs to the list. Its repeat reaches the new field.
    await page.keyboard.down("Enter");
    await expect(model).toBeFocused();
    await model.fill("claude-opus-5-5");
    await expect(form.locator('button[type="submit"]')).toBeEnabled();
    await expectNoRequest(page, operation);
    await page.keyboard.down("Enter");
    await page.keyboard.up("Enter");
    await expectNoRequest(page, operation);

    await expect(model).toBeFocused();
    await page.keyboard.press("Enter");
    await expect.poll(() => sentTimes(page, operation)).toBe(1);
    await expectNoRequest(page, operation, 1);
  }

  test(
    "holding Enter from the model list cannot start the single agent",
    engines,
    async ({ page }) => {
      const role = roles[2]!;
      await setup(page, {
        roles: [{ ...role, state: "ended", terminal_id: null }],
        terminals: [],
        planPreviews: { [role.id]: plan() },
      });
      await page.goto(`/?project=${singleId}&tab=overview`);
      await page
        .getByRole("button", { name: ru.projectRun.startAgent, exact: true })
        .click();
      const form = page.locator(".single-agent-start:visible");
      await form
        .getByRole("combobox", {
          name: ru.terminal.single.account,
          exact: true,
        })
        .click();
      await page
        .getByRole("option", { name: original.label, exact: true })
        .click();
      await checkHeldEnterInModel(form, "agent.start");
    },
  );

  test(
    "holding Enter from the model list cannot submit a handover",
    engines,
    async ({ page }) => {
      await withTerminal(page, ended(terminals[0]!, true), "terminals");
      await page.locator(".terminal-head .role-tab-more").click();
      await page
        .getByRole("group", { name: roleText.more })
        .getByRole("button", { name: ru.handover.menu, exact: true })
        .click();
      const form = page.getByRole("dialog", { name: ru.handover.title });
      await expect(
        form.getByRole("combobox", { name: ru.handover.account, exact: true }),
      ).toContainText(original.label);
      await checkHeldEnterInModel(form, "agent.relaunch");
    },
  );

  async function releaseWithNamedDefault(form: Locator, button: Locator) {
    const page = form.page();
    const before = await sentTimes(page, "agent.start");
    const pointer = {
      button: 0,
      pointerId: 1,
      pointerType: "mouse",
      bubbles: true,
    };
    await button.dispatchEvent("pointerdown", { ...pointer, buttons: 1 });
    const late = resolution(chargeable);
    await answerWith(page, "account.resolve", {
      ...late,
      binding: { ...late.binding, resolved_by: "client_default" },
    } satisfies Result<"account.resolve">);
    await releaseAnswers(page);
    await expect
      .poll(() => receivedTimes(page, "account.resolve"))
      .toBeGreaterThan(0);
    await button.dispatchEvent("pointerup", pointer);
    await clickFromPointer(button);
    await expectNoRequest(page, "agent.start", before);
    await expect(
      form.getByRole("combobox", { name: ru.terminal.single.account }),
    ).toContainText(chargeable.label);
    await expectFreshPress(button, "agent.start", before);
  }

  test(
    "a role form can ask after five seconds of silence from account.resolve",
    engines,
    async ({ page }) => {
      const form = await openRoleForm(page, true);
      const start = form.locator('button[type="submit"]');
      await answerIsLate(page);
      await expect(start).toBeDisabled();
      await expect(
        start,
        "Start opens after the five-second account wait",
      ).toBeEnabled({
        timeout: 6_500,
      });
      expect(await receivedTimes(page, "account.resolve")).toBe(0);
      await releaseWithNamedDefault(form, start);
    },
  );

  test(
    "a silent account.resolve does not disable the single-agent form",
    engines,
    async ({ page }) => {
      const role = roles[2]!;
      await setup(
        page,
        {
          planPreviews: {},
          accounts: [chargeable, alternative],
          roles: [{ ...role, state: "ended", terminal_id: null }],
          terminals: [],
        },
        "account.resolve",
      );
      await page.goto(`/?project=${singleId}&tab=overview`);
      await page
        .getByRole("button", { name: ru.projectRun.startAgent, exact: true })
        .click();
      const form = page.locator(".single-agent-start:visible");
      const start = form.locator('button[type="submit"]');
      await answerIsLate(page);
      await expect(start).toBeEnabled();
      expect(await receivedTimes(page, "account.resolve")).toBe(0);
      await releaseWithNamedDefault(form, start);
    },
  );
});

test.describe("ADE-1096 unnamed account at Start", () => {
  const resolveOp = "account.resolve";
  const checking = ru.accounts.plan.checking;
  const choose = ru.accounts.extraCharges.unchosen;

  for (const surface of ["role form", "single-agent form"] as const) {
    const single = surface === "single-agent form";
    async function open(page: Page, account: Common_Account, refused = false) {
      const role = roles[2]!;
      await setup(
        page,
        {
          accounts: [account],
          roles: single ? [{ ...role, state: "ended", terminal_id: null }] : [],
          terminals: [],
          planPreviews: {},
        },
        refused ? undefined : resolveOp,
      );
      if (refused) await refuseFromLoad(page, [resolveOp]);
      await page.goto(
        single
          ? `/?project=${singleId}&tab=overview`
          : `/?project=${teamId}&tab=agents`,
      );
      await page
        .getByRole("button", {
          name: single ? ru.projectRun.startAgent : ru.team.roster.add,
          exact: true,
        })
        .click();
      const form = single
        ? page.locator(".single-agent-start:visible")
        : page.getByRole("form", { name: ru.team.roleForm.title });
      if (!single)
        await form
          .getByRole("textbox", { name: ru.team.roleForm.name, exact: true })
          .fill("Штатный агент");
      const start = form.locator('button[type="submit"]');
      if (refused) {
        await expect
          .poll(() => receivedTimes(page, resolveOp))
          .toBeGreaterThan(0);
      } else {
        await answerIsLate(page);
      }
      await expect(start).toBeEnabled({ timeout: single ? 1_500 : 6_500 });
      return { form, start };
    }

    const resolveAs = async (page: Page, account: Common_Account) => {
      const next = resolution(account);
      await answerWith(page, resolveOp, {
        ...next,
        binding: { ...next.binding, resolved_by: "client_default" },
      } satisfies Result<"account.resolve">);
      await releaseAnswers(page);
    };

    const selectAccount = async (form: Locator, account: Common_Account) => {
      await form
        .getByRole("combobox", { name: ru.terminal.single.account })
        .click();
      await form
        .page()
        .getByRole("option", { name: account.label, exact: true })
        .click();
    };

    test(
      `${surface} focuses the account field and accepts a late answer without starting`,
      {
        annotation: {
          type: "why-engines",
          description:
            "Both engines must keep the focus indicator and label visible below the sticky project bar.",
        },
      },
      async ({ page }, info) => {
        const { form, start } = await open(page, chargeable);
        await page.setViewportSize({ width: 390, height: 900 });
        const status = form
          .locator(".choose-launch-account")
          .and(form.getByRole("status"));
        await expect(status).toBeAttached();
        await expect(status).toBeEmpty();
        await start.click();
        const chooseAccount = status.getByRole("button", {
          name: choose,
          exact: true,
        });
        await expect(chooseAccount).toBeVisible({ timeout: 6_500 });
        await expect(start).toBeDisabled();
        await chooseAccount.click();
        const field = form.getByRole("combobox", {
          name: ru.terminal.single.account,
        });
        await expect(field).toBeFocused();
        await expect(field).toHaveCSS("outline-style", "solid");
        await expect(field).toHaveCSS("outline-width", "2px");
        await expect(field).toBeInViewport({ ratio: 1 });
        const label = form
          .locator("label")
          .and(form.getByText(ru.terminal.single.account, { exact: true }));
        const projectBar = page.locator(".project-head-main:visible");
        await expect(label).toBeInViewport({ ratio: 1 });
        await expect
          .poll(
            async () => {
              const [labelBox, barBox] = await Promise.all([
                label.boundingBox(),
                projectBar.boundingBox(),
              ]);
              return labelBox && barBox
                ? labelBox.y - (barBox.y + barBox.height)
                : -1;
            },
            { message: "The account label clears the sticky project bar" },
          )
          .toBeGreaterThanOrEqual(0);
        const png = await shot(page, {
          scale: "css",
          path: info.outputPath(
            `${single ? "single-agent" : "role-form"}-account-focused-ru-390.png`,
          ),
        });
        expect(png.readUInt32BE(16), "the PNG width").toBe(390);
        await expectNoRequest(page, "agent.start");

        await resolveAs(page, chargeable);
        await expect(chooseAccount).toHaveCount(0);
        await expect(field).toContainText(chargeable.label);
        await expect(start).toBeEnabled();
        await expectNoRequest(page, "agent.start");
        await expectFreshPress(start, "agent.start");
        const requests = (await controlRequests(page)).filter(
          ({ op }) => op === "agent.start",
        );
        expect(requests[0]?.args).toMatchObject({
          expect_account_id: chargeable.id,
        });
      },
    );

    for (const overage of ["possible", "unknown"] as const) {
      test(
        `${surface} asks before starting on an unnamed account with ${overage} charges`,
        engines,
        async ({ page }) => {
          const account = { ...original, overage };
          const { form, start } = await open(page, account);
          const unnamed = form.getByText(accountText.maybePaidStart, {
            exact: true,
          });
          await expect
            .soft(unnamed, "An unnamed account has the unknown-charge line")
            .toBeVisible();
          await expect
            .soft(start)
            .toHaveAccessibleDescription(accountText.maybePaidStart, {
              timeout: 1_000,
            });
          const initialReads = await sentTimes(page, resolveOp);
          await start.click();
          await expectNoRequest(page, "agent.start");
          await expect(start).toHaveText(checking);
          await expect(start).toBeDisabled();
          await expect
            .poll(() => sentTimes(page, resolveOp))
            .toBe(initialReads + 1);

          await resolveAs(page, account);
          await expect(unnamed).toHaveCount(0);
          await expect(
            form.getByRole("combobox", { name: ru.terminal.single.account }),
          ).toContainText(account.label);
          const cost =
            overage === "possible"
              ? accountText.overagePossible
              : accountText.overageUnknown;
          await expect(
            form.getByText(cost(account.label), { exact: true }),
          ).toBeVisible();
          await expectNoRequest(page, "agent.start");
          await expectFreshPress(start, "agent.start");
          const requests = (await controlRequests(page)).filter(
            ({ op }) => op === "agent.start",
          );
          expect(requests[0]?.args).toMatchObject({
            expect_account_id: account.id,
          });
        },
      );
    }

    test(
      `${surface} starts with one press on a named account with no extra charges`,
      engines,
      async ({ page }) => {
        const { form, start } = await open(page, original);
        await resolveAs(page, original);
        await expect(
          form.getByRole("combobox", { name: ru.terminal.single.account }),
        ).toContainText(original.label);
        await expect(
          form.getByText(accountText.maybePaidStart, { exact: true }),
        ).toHaveCount(0);
        await expectFreshPress(start, "agent.start");
        const requests = (await controlRequests(page)).filter(
          ({ op }) => op === "agent.start",
        );
        expect(requests[0]?.args).toMatchObject({
          expect_account_id: original.id,
        });
      },
    );

    for (const outcome of ["silent", "refused"] as const) {
      test(
        `${surface} can name an account by hand after the check is ${outcome} twice`,
        engines,
        async ({ page }) => {
          const { form, start } = await open(
            page,
            chargeable,
            outcome === "refused",
          );
          const initialReads = await sentTimes(page, resolveOp);
          await start.click();
          await expectNoRequest(page, "agent.start");
          await expect
            .poll(() => sentTimes(page, resolveOp))
            .toBe(initialReads + 1);
          await expect(
            form.getByText(choose, { exact: true }),
            "The form asks for a manual choice when the check cannot name an account",
          ).toBeVisible({ timeout: 6_500 });
          await expect(start).toHaveAccessibleDescription(
            `${accountText.maybePaidStart} ${choose}`,
          );
          await expectNoRequest(page, "agent.start");
          await selectAccount(form, chargeable);
          await expect(
            form.getByText(accountText.overagePossible(chargeable.label), {
              exact: true,
            }),
          ).toBeVisible();
          await expectFreshPress(start, "agent.start");
          const requests = (await controlRequests(page)).filter(
            ({ op }) => op === "agent.start",
          );
          expect(requests[0]?.args).toMatchObject({
            account_id: chargeable.id,
          });
        },
      );
    }
  }
});

for (const single of [true, false]) {
  test(
    `ADE-1096 ${single ? "single-agent Resume" : "Past Sessions Continue"} keeps the source that was pressed`,
    engines,
    async ({ page }) => {
      await setup(page, { roles: [], terminals: [] });
      await page.goto(
        `/?project=${singleId}&tab=${single ? "overview" : "terminals"}`,
      );
      let form = page.locator(".single-agent-start:visible");
      await answerWith(page, "account.resolve", resolution(original));
      await answerWith(page, "terminal.list", {
        terminals: [],
        past_sessions: { plan_account_id: original.id, sessions: history },
      } satisfies Result<"terminal.list">);
      if (single) {
        await page
          .getByRole("button", { name: ru.projectRun.startAgent, exact: true })
          .click();
      } else {
        await page
          .getByRole("button", { name: "Терминал с агентом", exact: true })
          .click();
        await page
          .getByRole("button", {
            name: ru.terminal.single.separateAgent("Claude Code"),
          })
          .click();
        form = page.getByRole("dialog", { name: "Claude Code" });
      }
      const session = (title: string) =>
        form.getByRole("button", { name: new RegExp(title) });
      await expect(session(history[0]!.title!)).toHaveAttribute(
        "aria-pressed",
        "true",
      );
      const button = form.locator('button[type="submit"]');
      await clickAfterBlur(button, async () => {
        // Keyboard selection supplies another displayed source without pressing Continue.
        const next = session(history[1]!.title!);
        await next.focus();
        await page.keyboard.press("Enter");
        await expect(next).toHaveAttribute("aria-pressed", "true");
      });
      await expectNoRequest(page, single ? "agent.start" : "terminal.create");
      await expectFreshPress(
        button,
        single ? "agent.start" : "terminal.create",
      );
    },
  );
}

const google: Common_Account = {
  ...original,
  client: "antigravity",
  label: "Antigravity",
  sign_in: { ...original.sign_in, method: "google" },
};
const googleCloud = { ...google, antigravity_google_cloud: true };

test(
  "ADE-1096 a failed plan read keeps the single-agent default's Google Cloud warning",
  engines,
  async ({ page }) => {
    await setup(page, {
      accounts: [googleCloud],
      roles: [{ ...roles[2]!, state: "ended", terminal_id: null }],
      terminals: [],
      planPreviews: {},
    });
    await refuseFromLoad(page, ["account.plan.get"]);
    await page.goto(`/?project=${singleId}&tab=overview`);
    const resolvedCloud = resolution(googleCloud);
    await answerWith(page, "account.resolve", {
      ...resolvedCloud,
      binding: { ...resolvedCloud.binding, resolved_by: "client_default" },
    } satisfies Result<"account.resolve">);
    await page
      .getByRole("button", { name: ru.projectRun.startAgent, exact: true })
      .click();
    const form = page.locator(".single-agent-start:visible");
    await form
      .getByRole("combobox", { name: ru.terminal.single.client })
      .click();
    await page
      .getByRole("option", { name: "Antigravity", exact: true })
      .click();
    await expect(
      form.getByRole("combobox", { name: ru.terminal.single.account }),
    ).toHaveText(ru.terminal.single.launchOrderAccount(googleCloud.label));
    const start = form.locator('button[type="submit"]');
    await expect(start).toBeEnabled();
    const planReads = await sentTimes(page, "account.plan.get");
    await start.click();
    await expect
      .poll(() => sentTimes(page, "account.plan.get"))
      .toBeGreaterThan(planReads);
    await expectNoRequest(page, "agent.start");
    await expect(
      form.getByText(ru.core.antigravityRoute.warning, { exact: true }),
      "The named Google Cloud account keeps its warning after the plan read fails",
    ).toBeVisible();
  },
);

test(
  "ADE-1096 single-agent adoption requires its own pointer-down",
  engines,
  async ({ page }) => {
    const source: Common_Terminal = {
      ...terminals[1]!,
      agent: undefined,
      hand_session: {
        client: original.client,
        account_id: original.id,
        session_id: history[0]!.session_id,
      },
    };
    await setup(page, { roles: [], terminals: [source] });
    await page.goto(`/?project=${singleId}&tab=overview`);
    await answerWith(page, "terminal.list", {
      terminals: [source],
      adoption: {
        account_id: original.id,
        client: original.client,
        session_id: history[0]!.session_id,
      },
    } satisfies Result<"terminal.list">);
    const card = page.locator(".single-agent-idle");
    await card
      .getByRole("button", { name: ru.terminal.single.adopt, exact: true })
      .click();
    const confirmation = card.locator('input[name="confirm_stop"]');
    await confirmation.check();
    await expect(confirmation).toBeChecked();
    const start = card.getByRole("button", {
      name: ru.terminal.single.adopt,
      exact: true,
    });
    // A complete press on this button reaches the core. The fixture refuses
    // it so the same confirmation remains available for the unmatched click.
    await start.click();
    await expect.poll(() => sentTimes(page, "agent.start")).toBe(1);
    await expect(start).toBeEnabled();
    await blur(page);
    await clickFromPointer(start);
    await expectNoRequest(page, "agent.start", 1);
  },
);

const path = { display: "/projects/press", canonical: "/projects/press" };
const projectPlan: Result<"project.plan"> = {
  plan_hash: "a".repeat(64),
  plan: {
    root: { display: "/projects", canonical: "/projects" },
    target: path,
    root_missing: false,
    kind: "new",
    found: "none",
    branch: "main",
    key: "press",
    name: "Press",
    agent_mode: "single",
    roles: [
      {
        key: "agent",
        title: "Агент",
        client: "antigravity",
        account_id: google.id,
        start: "now",
      },
    ],
    writes: [],
    problems: [],
  },
};
const failedCreation = (creationId: string): Common_ProjectCreation => ({
  id: creationId,
  op_id: creationId,
  name: "Press",
  key: "press",
  kind: "new",
  path: path.display,
  agent_mode: "single",
  plan_hash: projectPlan.plan_hash,
  state: "failed",
  steps: [{ step: "start", state: "failed" }],
  project_id: null,
  failure: {
    step: "start",
    error: {
      code: "unavailable",
      message: "fixture",
      retryable: true,
      admitted: true,
      details: {},
    },
    next: ["retry"],
  },
  left: [],
  created_at: ago(1),
  updated_at: ago(1),
});

for (const continuing of [false, true]) {
  test(
    `ADE-1096 wizard ${continuing ? "Continue" : "Create"} does not accept a cost warning drawn after blur`,
    engines,
    async ({ page }) => {
      await setup(
        page,
        { createProject: true, roles: [], terminals: [], accounts: [google] },
        "project.plan",
      );
      await page.goto("/");
      await page.locator("[data-new-project]").click();
      const box = page.getByRole("region", {
        name: "Новый проект",
        exact: true,
      });
      const next = box.getByRole("button", { name: "Далее", exact: true });
      await box.getByLabel("Название", { exact: true }).fill("Press");
      await next.click();
      await next.click();
      await box.getByRole("radio", { name: /Один агент/ }).check();
      await next.click();
      await answerIsLate(page);
      await answerWith(page, "project.plan", projectPlan);
      await releaseAnswers(page);
      const create = box.getByRole("button", {
        name: "Да, создать",
        exact: true,
      });
      if (continuing) {
        await holdAnswers(page, "project.create");
        await create.click();
        await answerIsLate(page);
        const creationId = await page.evaluate(() => {
          const draft = JSON.parse(
            sessionStorage.getItem("ade.newProject") ?? "{}",
          ) as {
            creation?: string;
          };
          return draft.creation;
        });
        if (!creationId)
          throw new Error("the first Create did not keep its operation id");
        await answerWith(page, "project.create", {
          creation: failedCreation(creationId),
        });
        await releaseAnswers(page);
        await answerWith(page, "project.plan", {
          ...projectPlan,
          plan_hash: "b".repeat(64),
          plan: { ...projectPlan.plan, creation_id: creationId },
        } satisfies Result<"project.plan">);
        await box
          .getByRole("button", { name: "Повторить", exact: true })
          .click();
      }
      const before = await sentTimes(page, "project.create");
      const warning = box.getByText(ru.core.antigravityRoute.warning, {
        exact: true,
      });
      const button = continuing
        ? box.getByRole("button", { name: "Да, продолжить", exact: true })
        : create;
      await expect(warning).toHaveCount(0);
      await clickAfterBlur(button, async () => {
        await updateAccount(page, googleCloud);
        await expect(warning).toBeVisible();
      });
      await expectNoRequest(page, "project.create", before);
      await expectFreshPress(button, "project.create", before);
    },
  );
}
