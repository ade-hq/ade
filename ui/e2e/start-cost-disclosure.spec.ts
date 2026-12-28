import { expect, test, type Locator, type Page } from "@playwright/test";
import { ru } from "../src/i18n/ru";
import type { Result } from "../src/ipc/wire";
import type {
  Common_Account,
  Common_Terminal,
} from "../src/ipc/wire.generated";
import {
  accounts,
  addControlCore,
  ago,
  controlRequests,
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
  releaseAnswers,
  sentTimes,
} from "./support/late-answer";

const words = ru.core.launchAccount;
const roster = ru.team.roster.live;
const subscription = { ...accounts[0]!, overage: "none" as const };
const spare = { ...accounts[1]!, overage: "none" as const };

function plan(account: Common_Account): Result<"account.plan.preview"> {
  return {
    outcome: null,
    active: null,
    next: {
      account_id: account.id,
      client: account.client,
      model: "claude-opus-5-5",
      transition: "start",
    },
    limits: [],
    reason: null,
    retry_at: null,
    auto_move: false,
    skipped: [],
  };
}

function stoppedWorker(): Common_Terminal {
  const terminal = terminals[0]!;
  const agent = terminal.agent!;
  return {
    ...terminal,
    state: "exited",
    exit: {
      status: { kind: "unix_code", code: 1 },
      reason: "exited",
      forced: false,
      at: ago(1),
    },
    agent: {
      ...agent,
      state: "ended",
      state_since: ago(1),
      session: {
        ...agent.session,
        verification: "unverified",
        resumable: false,
      },
    },
  };
}

function resumableWorker(): Common_Terminal {
  const stopped = stoppedWorker();
  const agent = stopped.agent!;
  return {
    ...stopped,
    agent: {
      ...agent,
      notes: agent.notes.filter((note) => note !== "managed_dialogue"),
      session: {
        ...agent.session,
        verification: "verified",
        resumable: true,
      },
    },
  };
}

function confirmedWorker(generation: number) {
  const worker = roles[1]!;
  const control = worker.control!;
  const launch = control.launch!;
  return {
    ...worker,
    state: "ended" as const,
    control: {
      ...control,
      launch: {
        generation,
        state: "brief_running" as const,
        evidence: "usage",
        spawned_at: launch.spawned_at,
        at: launch.at,
      },
    },
  };
}

async function setup(
  page: Page,
  options: Partial<ControlSetup> = {},
  hold?: string,
) {
  await page.setViewportSize({ width: 390, height: 844 });
  await page.addInitScript(() =>
    localStorage.setItem("ade.ui.language.v1", "ru"),
  );
  await addLateAnswers(page, hold);
  await addControlCore(page, {
    available: true,
    approvals: [],
    sessions: [],
    consents: [],
    roles: [],
    terminals: [],
    accounts: [subscription, spare],
    launches: ["no_account", "no_account", "no_account"],
    ...options,
  });
}

async function resolveSubscription(
  page: Page,
  resolvedBy: Result<"account.resolve">["binding"]["resolved_by"] = "explicit",
) {
  await answerWith(page, "account.resolve", {
    account: subscription,
    binding: {
      client: subscription.client,
      account_id: subscription.id,
      resolved_by: resolvedBy,
    },
  } satisfies Result<"account.resolve">);
}

function rendered(page: Page) {
  return page.evaluate(
    () =>
      new Promise<void>((resolve) =>
        requestAnimationFrame(() => requestAnimationFrame(() => resolve())),
      ),
  );
}

const pointer = {
  button: 0,
  pointerId: 1,
  pointerType: "mouse",
  bubbles: true,
};

async function releaseOnNewTerms(button: Locator, change: () => Promise<void>) {
  await expect(button).toBeEnabled();
  const pressed = await button.elementHandle();
  try {
    await button.dispatchEvent("pointerdown", { ...pointer, buttons: 1 });
    await change();
    await rendered(button.page());
    // Some forms recheck the account after the event. A disabled or replaced
    // control must not pass for a press that rejected the new terms.
    await expect(button).toBeEnabled();
    expect(
      await button.evaluate((current, initial) => current === initial, pressed),
      "release reaches the same Start button",
    ).toBe(true);
    await button.dispatchEvent("pointerup", pointer);
    await button.dispatchEvent("click", {
      detail: 1,
      bubbles: true,
      cancelable: true,
    });
  } finally {
    await pressed.dispose();
  }
}

function wording(
  scope: Locator,
  label: string,
  overage: "unknown" | "possible",
) {
  const [short, named] =
    overage === "unknown"
      ? [words.narrowOverageUnknown, words.overageUnknown(label)]
      : [words.narrowOveragePossible, words.overagePossible(label)];
  return scope
    .getByText(short, { exact: true })
    .or(scope.getByText(named, { exact: true }));
}

function visibleDialogueCost(
  dialogue: Locator,
  label: string,
  overage: "unknown" | "possible",
) {
  return wording(dialogue, label, overage).filter({ visible: true });
}

function headerStart(page: Page) {
  return page.locator(".terminal-head .role-tab-lead button.primary");
}

async function expectCostDescription(button: Locator, line: Locator) {
  await expect(button).toBeVisible();
  await expect(line).toBeVisible();
  const id = await line.getAttribute("id");
  expect(id, "the visible cost line has a description ID").toBeTruthy();
  await expect
    .poll(async () =>
      (await button.getAttribute("aria-describedby"))?.split(/\s+/),
    )
    .toContain(id);
  const wording = (await line.innerText()).replace(
    /[.*+?^${}()|[\]\\]/g,
    "\\$&",
  );
  await expect(button).toHaveAccessibleDescription(new RegExp(wording));
}

async function expectChargeDisclosure(
  scope: Locator,
  button: Locator,
  account: Common_Account,
  operation: "agent.start" | "agent.relaunch" | "terminal.create",
) {
  const page = button.page();
  const before = await sentTimes(page, operation);
  await expect(button).toBeEnabled();
  await button.scrollIntoViewIfNeeded();
  await rendered(page);
  const buttonBox = await button.boundingBox();
  expect(
    buttonBox,
    "Start has a visible box before charges change",
  ).not.toBeNull();
  for (const overage of ["unknown", "possible"] as const)
    await expect(wording(scope, account.label, overage)).toHaveCount(0);

  for (const [index, overage] of (["unknown", "possible"] as const).entries()) {
    await test.step(`Account charges become ${overage} under the press`, async () => {
      const previous = overage === "unknown" ? "possible" : "unknown";
      await releaseOnNewTerms(button, () =>
        updateAccount(page, {
          ...account,
          overage,
          updated_at: ago(2 - index),
        }),
      );
      await rendered(page);
      expect(
        await sentTimes(page, operation),
        "a press cannot accept changed charges",
      ).toBe(before);
      await expect
        .soft(
          wording(scope, account.label, overage),
          `The ${overage} cost line is visible beside Start after release`,
        )
        .toBeVisible();
      await expect(wording(scope, account.label, previous)).toHaveCount(0);
      expect(
        await button.boundingBox(),
        "the cost line leaves Start in its original position",
      ).toEqual(buttonBox);
    });
  }

  // The first press with the new terms can reach the mock core. Repeating
  // Enter while the key stays down cannot send a second start.
  await button.focus();
  await page.keyboard.down("Enter");
  await page.keyboard.down("Enter");
  await page.keyboard.up("Enter");
  await expect.poll(() => sentTimes(page, operation)).toBe(before + 1);
  await rendered(page);
  expect(await sentTimes(page, operation)).toBe(before + 1);
}

test.describe(
  "ADE-1121 cost disclosure",
  {
    annotation: {
      type: "why-engines",
      description:
        "The pointer press, keyboard repeat and position of Start must agree in both browser engines.",
    },
  },
  costDisclosure,
);

function costDisclosure() {
  test("Enable Dialogue discloses the resumed agent's extra charges", async ({
    page,
  }) => {
    const terminal = resumableWorker();
    const agent = terminal.agent!;
    await setup(page, {
      roles: [confirmedWorker(terminal.generation)],
      terminals: [terminal],
      dialogueTurn: null,
      dialogueItems: [],
      planPreviews: {
        [agent.role_id]: {
          ...plan(subscription),
          next: {
            ...plan(subscription).next!,
            transition: "resume",
          },
        },
      },
    });
    await page.goto(
      `/?project=${teamId}&tab=terminals&terminal=${terminal.id}`,
    );
    await page.locator(".terminal-head .role-tab-dialog").click();
    const dialogue = page.locator(".role-view-dialogue:visible");
    const button = dialogue.getByRole("button", {
      name: ru.terminal.dialogue.composer.enable,
      exact: true,
    });
    await expect(button).toBeEnabled();
    await expect(
      visibleDialogueCost(dialogue, subscription.label, "unknown"),
    ).toHaveCount(0);
    await expect(
      visibleDialogueCost(dialogue, subscription.label, "possible"),
    ).toHaveCount(0);
    await updateAccount(page, {
      ...subscription,
      overage: "unknown",
      updated_at: ago(2),
    });
    await expect
      .soft(
        visibleDialogueCost(dialogue, subscription.label, "unknown"),
        "The unknown cost line is visible beside Enable Dialogue",
      )
      .toBeVisible();
    await updateAccount(page, {
      ...subscription,
      overage: "possible",
      updated_at: ago(1),
    });
    await expect(
      visibleDialogueCost(dialogue, subscription.label, "possible"),
      "The possible cost line is visible beside Enable Dialogue",
    ).toBeVisible();
    const chargeAction = {
      name: ru.accounts.extraCharges.check,
      exact: true,
    };
    const check = page
      .locator(".project-terminals")
      .getByRole("button", chargeAction);
    await expect(check).toHaveCount(0);

    await button.scrollIntoViewIfNeeded();
    await rendered(page);
    const before = await button.boundingBox();
    await releaseOnNewTerms(button, () =>
      updateAccount(page, {
        ...subscription,
        overage: "unknown",
        updated_at: ago(0),
      }),
    );
    await expect(
      visibleDialogueCost(dialogue, subscription.label, "unknown"),
    ).toBeVisible();
    await expect(check).toBeVisible();
    expect(await sentTimes(page, "agent.relaunch")).toBe(0);
    expect(
      await button.boundingBox(),
      "Enable Dialogue stays in place when the cost changes",
    ).toEqual(before);

    const viewport = page.viewportSize();
    await expect(
      visibleDialogueCost(dialogue, subscription.label, "unknown"),
    ).toHaveCount(1);
    await expect(button).toHaveAccessibleDescription(
      words.narrowOverageUnknown,
    );
    if (viewport?.width === 390) {
      const shared = dialogue
        .getByText(words.narrowOverageUnknown, {
          exact: true,
        })
        .filter({ visible: true });
      await expectCostDescription(button, shared);
      await expectCostDescription(headerStart(page), shared);
      const note = dialogue.locator(".stopped-role-notes");
      await expect(note).toBeVisible();
      const spokenNotes = await note.ariaSnapshot();
      expect(spokenNotes).not.toContain(words.narrowOverageUnknown);
      expect(spokenNotes).not.toContain(
        words.overageUnknown(subscription.label),
      );
      for (const line of await note.locator("p:visible, a:visible").all()) {
        await line.scrollIntoViewIfNeeded();
        await expect(line).toBeInViewport();
      }
      await check.scrollIntoViewIfNeeded();
      await expect(check).toBeInViewport();
      await check.focus();
      await page.setViewportSize({ ...viewport, width: 1440 });
      await expect(
        page
          .locator(".stopped-role .stopped-role-notes")
          .getByRole("button", chargeAction),
      ).toBeFocused();
      await page.setViewportSize(viewport);
      await expect(note.getByRole("button", chargeAction)).toBeFocused();
    }

    await button.click();
    await expect.poll(() => sentTimes(page, "agent.relaunch")).toBe(1);
    const requests = (await controlRequests(page)).filter(
      ({ op }) => op === "agent.relaunch",
    );
    expect(requests).toHaveLength(1);
    expect(requests[0]?.args).toMatchObject({
      role_id: agent.role_id,
      expect_generation: terminal.generation,
      session: "resume",
      managed: true,
    });
  });

  for (const width of [390, 1440]) {
    test(`Enable Dialogue and Start each show their own refusal at ${width}`, async ({
      page,
    }, info) => {
      const terminal = resumableWorker();
      const roleId = terminal.agent!.role_id;
      const initial = { ...subscription, overage: "unknown" as const };
      const paid = { ...spare, overage: "possible" as const };
      const next = plan(initial);
      await setup(page, {
        accounts: [initial, paid],
        roles: [confirmedWorker(terminal.generation)],
        terminals: [terminal],
        dialogueTurn: null,
        dialogueItems: [],
        planPreviews: {
          [roleId]: { ...next, next: { ...next.next!, transition: "resume" } },
        },
        launches: [{ changedTo: paid.id }, "no_account"],
      });
      await page.setViewportSize({ width, height: width === 390 ? 844 : 1000 });
      await page.goto(
        `/?project=${teamId}&tab=terminals&terminal=${terminal.id}`,
      );
      if (width === 390)
        await page.locator(".terminal-head .role-tab-dialog").click();
      const terminalsPanel = page.locator(".project-terminals");
      const dialogue = terminalsPanel.locator(".role-view-dialogue:visible");
      const enable = dialogue.getByRole("button", {
        name: ru.terminal.dialogue.composer.enable,
        exact: true,
      });
      const start =
        width === 390
          ? headerStart(page)
          : terminalsPanel.locator(
              ".stopped-role .role-tab-action button.primary",
            );
      const firstCost = words.overageUnknown(initial.label);
      const nextCost = words.overagePossible(paid.label);
      const changed = words.changed(initial.label, paid.label);
      await expect(
        visibleDialogueCost(dialogue, initial.label, "unknown"),
      ).toBeVisible();
      await holdAnswers(page, "account.plan.preview");
      await enable.click();
      await expect(
        dialogue.getByRole("alert").getByText(changed, { exact: true }),
        "the Enable Dialogue refusal belongs to the dialogue panel",
      ).toBeVisible();
      const alert = dialogue.getByRole("alert");
      await expect(terminalsPanel.getByRole("alert")).toHaveCount(1);
      const cost = dialogue.getByText(nextCost, { exact: true });
      await expect(enable).toHaveAccessibleDescription(nextCost);
      await expect(start).toHaveAccessibleDescription(
        `${words.same(initial.label)} ${firstCost}`,
      );
      await expect
        .poll(
          async () => {
            const boxes = await Promise.all(
              [enable, alert, cost].map((part) => part.boundingBox()),
            );
            const [button, refusal, disclosure] = boxes;
            return Boolean(
              button &&
              refusal &&
              disclosure &&
              button.y + button.height <= refusal.y &&
              refusal.y + refusal.height <= disclosure.y,
            );
          },
          {
            message: "the refusal stands between Enable Dialogue and its cost",
          },
        )
        .toBe(true);

      const scrollTop = () =>
        page.evaluate(() => document.scrollingElement?.scrollTop ?? 0);
      if (width === 390) {
        const before = await scrollTop();
        // Leave a margin below the cost before checking what fits on screen.
        await page.mouse.move(width - 2, 800);
        await page.mouse.wheel(0, 32);
        await expect.poll(scrollTop).toBeGreaterThan(before);
      }
      await expect(enable).toBeInViewport({ ratio: 1 });
      await expect(alert).toBeInViewport({ ratio: 1 });
      await expect(cost).toBeInViewport({ ratio: 1 });
      await page.evaluate(() => document.fonts.ready.then(() => undefined));
      const frame = await shot(page, {
        path: info.outputPath(`enable-dialogue-refusal-ru-${width}.png`),
        scale: "css",
      });
      expect(frame.readUInt32BE(16)).toBe(width);

      if (width === 390) {
        const startCost = dialogue
          .locator(".dialogue-stopped-notes")
          .getByText(firstCost, { exact: true });
        const before = await scrollTop();
        // Use the page's right gutter so the wheel reaches the document.
        await page.mouse.move(width - 2, 800);
        await page.mouse.wheel(0, 844);
        await expect.poll(scrollTop).toBeGreaterThan(before);
        await expect(
          startCost,
          "Start's cost is reachable by scrolling down",
        ).toBeInViewport({ ratio: 1 });
      }

      await start.click();
      await expect(dialogue.getByRole("alert")).toHaveCount(0);
      const startAnswer =
        width === 390
          ? terminalsPanel
          : terminalsPanel.locator(".role-view-terminal");
      await expect(startAnswer.getByRole("alert")).toBeVisible();
      await expect(terminalsPanel.getByRole("alert")).toHaveCount(1);
      await expect(page.getByText(changed, { exact: true })).toHaveCount(0);
      expect(
        (await controlRequests(page))
          .filter(({ op }) => op === "agent.relaunch")
          .map(({ args }) => args),
      ).toMatchObject([
        { expect_account_id: initial.id, managed: true, session: "resume" },
        { expect_account_id: initial.id, session: "resume" },
      ]);
    });
  }

  test("Enable Dialogue retries a missing package in the same panel", async ({
    page,
  }) => {
    const terminal = resumableWorker();
    const roleId = terminal.agent!.role_id;
    const account = { ...subscription, overage: "unknown" as const };
    const next = plan(account);
    const composer = ru.terminal.dialogue.composer;
    await setup(page, {
      accounts: [account, spare],
      roles: [confirmedWorker(terminal.generation)],
      terminals: [terminal],
      dialogueTurn: null,
      dialogueItems: [],
      planPreviews: {
        [roleId]: { ...next, next: { ...next.next!, transition: "resume" } },
      },
      launches: ["package_unavailable", "package_unavailable"],
    });
    await page.goto(
      `/?project=${teamId}&tab=terminals&terminal=${terminal.id}`,
    );
    await page.locator(".terminal-head .role-tab-dialog").click();
    const terminalsPanel = page.locator(".project-terminals");
    const dialogue = terminalsPanel.locator(".role-view-dialogue:visible");
    const enable = dialogue.getByRole("button", {
      name: composer.enable,
      exact: true,
    });
    const alert = dialogue.getByRole("alert");
    const refusal = alert.getByText(composer.fetchFailed, { exact: true });
    const cost = words.narrowOverageUnknown;
    await expect(enable).toHaveAccessibleDescription(cost);
    await enable.click();
    await expect(refusal).toBeVisible();
    await expect(terminalsPanel.getByRole("alert")).toHaveCount(1);

    await holdAnswers(page, "agent.relaunch");
    await alert.getByRole("button", { name: composer.prepareAgain }).click();
    await answerIsLate(page);
    await expect.poll(() => sentTimes(page, "agent.relaunch")).toBe(2);
    await expect(terminalsPanel.getByRole("alert")).toHaveCount(0);
    await releaseAnswers(page);

    await expect(refusal).toBeVisible();
    await expect(terminalsPanel.getByRole("alert")).toHaveCount(1);
    await expect(enable).toHaveAccessibleDescription(cost);
    const requests = (await controlRequests(page))
      .filter(({ op }) => op === "agent.relaunch")
      .map(({ args }) => args);
    expect(requests).toHaveLength(2);
    expect(requests[0]).toMatchObject({
      role_id: roleId,
      expect_generation: terminal.generation,
      expect_account_id: account.id,
      managed: true,
      session: "resume",
    });
    expect(requests[1]).toEqual(requests[0]);
  });

  for (const [planned, width] of [
    [true, 390],
    [true, 1440],
    [false, 390],
  ] as const) {
    test(`Enable Dialogue shows the next account after a refusal ${planned ? "with" : "without"} a plan at ${width}`, async ({
      page,
    }) => {
      const terminal = resumableWorker();
      const roleId = terminal.agent!.role_id;
      const initial = { ...subscription, overage: "unknown" as const };
      const next = plan(initial);
      const paid = { ...spare, overage: "possible" as const };
      await setup(page, {
        accounts: [initial, paid],
        roles: [confirmedWorker(terminal.generation)],
        terminals: [terminal],
        dialogueTurn: null,
        dialogueItems: [],
        planPreviews: planned
          ? {
              [roleId]: {
                ...next,
                next: { ...next.next!, transition: "resume" },
              },
            }
          : {},
        launches: [{ changedTo: paid.id }, "no_account"],
      });
      await page.setViewportSize({ width, height: width === 390 ? 844 : 1000 });
      await page.goto(
        `/?project=${teamId}&tab=terminals&terminal=${terminal.id}`,
      );
      if (width === 390)
        await page.locator(".terminal-head .role-tab-dialog").click();
      const dialogue = page.locator(".role-view-dialogue:visible");
      const button = dialogue.getByRole("button", {
        name: ru.terminal.dialogue.composer.enable,
        exact: true,
      });
      const requests = async () =>
        (await controlRequests(page))
          .filter(({ op }) => op === "agent.relaunch")
          .map(({ args }) => args);
      const start =
        width === 390
          ? headerStart(page)
          : page.locator(".stopped-role .role-tab-action button.primary");
      const notes = page.locator(
        width === 390
          ? ".dialogue-stopped-notes"
          : ".stopped-role .stopped-role-notes",
      );

      await expect(
        visibleDialogueCost(dialogue, initial.label, "unknown"),
      ).toBeVisible();
      await expect(
        visibleDialogueCost(dialogue, paid.label, "possible"),
      ).toHaveCount(0);
      if (planned) {
        const originalCost =
          width === 390
            ? dialogue
                .locator(".launch-cost-slot")
                .getByText(words.narrowOverageUnknown, { exact: true })
            : notes.getByText(words.overageUnknown(initial.label), {
                exact: true,
              });
        await expectCostDescription(start, originalCost);
      }
      if (planned) await holdAnswers(page, "account.plan.preview");
      await button.click();
      await expect(
        page.getByText(words.changed(subscription.label, paid.label), {
          exact: true,
        }),
      ).toBeVisible();
      await expect(
        visibleDialogueCost(dialogue, paid.label, "possible"),
      ).toBeVisible();
      if (planned) {
        const previousCost = notes.getByText(
          words.overageUnknown(initial.label),
          { exact: true },
        );
        const offeredCost = dialogue
          .locator(".launch-cost-slot")
          .getByText(words.overagePossible(paid.label), { exact: true });
        await expectCostDescription(start, previousCost);
        await expectCostDescription(button, offeredCost);
        await expect(button).toHaveAccessibleDescription(
          words.overagePossible(paid.label),
        );
      } else {
        await expect(
          visibleDialogueCost(dialogue, initial.label, "unknown"),
        ).toHaveCount(0);
      }
      expect(await requests()).toMatchObject([
        {
          expect_account_id: subscription.id,
          managed: true,
          session: "resume",
        },
      ]);

      await button.click();
      await expect.poll(requests).toMatchObject([
        {
          expect_account_id: subscription.id,
          managed: true,
          session: "resume",
        },
        { expect_account_id: paid.id, managed: true, session: "resume" },
      ]);
    });
  }

  for (const planned of [true, false]) {
    test(`Enable Dialogue wakes after a refusal without an account ${planned ? "with" : "without"} a plan`, async ({
      page,
    }) => {
      const terminal = resumableWorker();
      const roleId = terminal.agent!.role_id;
      const initial = { ...subscription, overage: "unknown" as const };
      const offer = plan(initial);
      await setup(page, {
        accounts: [initial],
        roles: [confirmedWorker(terminal.generation)],
        terminals: [terminal],
        dialogueTurn: null,
        dialogueItems: [],
        planPreviews: planned ? { [roleId]: offer } : {},
        launches: [{ changedTo: null }, "no_account"],
      });
      await page.goto(
        `/?project=${teamId}&tab=terminals&terminal=${terminal.id}`,
      );
      await page.locator(".terminal-head .role-tab-dialog").click();
      const dialogue = page.locator(".role-view-dialogue:visible");
      const button = dialogue.getByRole("button", {
        name: ru.terminal.dialogue.composer.enable,
        exact: true,
      });
      const noAccount = dialogue.getByText(ru.accounts.plan.noCandidate, {
        exact: true,
      });
      await expect(
        visibleDialogueCost(dialogue, initial.label, "unknown"),
      ).toBeVisible();
      if (planned) await holdAnswers(page, "account.plan.preview");
      await button.click();
      await expect(noAccount).toBeVisible();
      await expect(button).toBeDisabled();

      if (planned) {
        await answerIsLate(page);
        await releaseAnswers(page);
      } else {
        await updateAccount(page, {
          ...initial,
          overage: "none",
          updated_at: ago(0),
        });
      }
      await expect(noAccount).toHaveCount(0);
      await expect(button).toBeEnabled();
      expect(await sentTimes(page, "agent.relaunch")).toBe(1);
      await button.click();
      await expect.poll(() => sentTimes(page, "agent.relaunch")).toBe(2);
      const requests = (await controlRequests(page)).filter(
        ({ op }) => op === "agent.relaunch",
      );
      expect(requests.map(({ args }) => args)).toMatchObject([
        { expect_account_id: initial.id },
        { expect_account_id: initial.id },
      ]);
    });
  }

  test("Header Start names its new-session account separately from Enable Dialogue", async ({
    page,
  }) => {
    const resumed = resumableWorker();
    const agent = resumed.agent!;
    const terminal: Common_Terminal = {
      ...resumed,
      agent: { ...agent, notes: [...agent.notes, "lease_held"] },
    };
    const old = { ...subscription, overage: "unknown" as const };
    const fresh = { ...spare, overage: "possible" as const };
    const resume = plan(old);
    await setup(page, {
      accounts: [old, fresh],
      roles: [confirmedWorker(terminal.generation)],
      terminals: [terminal],
      dialogueTurn: null,
      dialogueItems: [],
      planPreviews: {
        [agent.role_id]: {
          ...resume,
          next: { ...resume.next!, transition: "resume" },
        },
      },
      newSessionPlanPreviews: { [agent.role_id]: plan(fresh) },
    });
    await page.setViewportSize({ width: 390, height: 844 });
    await page.goto(
      "/?project=" + teamId + "&tab=terminals&terminal=" + terminal.id,
    );
    await page.locator(".terminal-head .role-tab-dialog").click();
    const dialogue = page.locator(".role-view-dialogue:visible");
    const enable = dialogue.getByRole("button", {
      name: ru.terminal.dialogue.composer.enable,
      exact: true,
    });
    const start = headerStart(page);
    await expectCostDescription(
      enable,
      dialogue.getByText(words.overageUnknown(old.label), { exact: true }),
    );
    await expectCostDescription(
      start,
      dialogue.getByText(words.overagePossible(fresh.label), { exact: true }),
    );
    await expect(enable).toHaveAccessibleDescription(
      words.overageUnknown(old.label),
    );
    await start.click();
    await expect
      .poll(async () =>
        (await controlRequests(page)).filter(
          ({ op }) => op === "agent.relaunch",
        ),
      )
      .toMatchObject([
        { args: { session: "new", expect_account_id: fresh.id } },
      ]);
  });

  test("Past Sessions Continue discloses changed charges", async ({ page }) => {
    const title = "Первый разговор";
    await setup(page);
    await page.goto(`/?project=${singleId}&tab=terminals`);
    await resolveSubscription(page);
    await answerWith(page, "terminal.list", {
      terminals: [],
      past_sessions: {
        plan_account_id: subscription.id,
        sessions: [
          {
            client: "claude_code",
            account_id: subscription.id,
            session_id: "49a74f00-4a17-442e-b4ca-d660142e17d2",
            title,
            worktree_id: null,
            last_activity: ago(1),
            live: false,
            can_move_to_plan: false,
          },
        ],
      },
    } satisfies Result<"terminal.list">);
    await page
      .getByRole("button", { name: "Терминал с агентом", exact: true })
      .click();
    await page
      .getByRole("button", {
        name: ru.terminal.single.separateAgent("Claude Code"),
      })
      .click();
    const dialog = page.getByRole("dialog", { name: "Claude Code" });
    await expect(
      dialog.getByRole("button", { name: new RegExp(title) }),
    ).toHaveAttribute("aria-pressed", "true");
    await expectChargeDisclosure(
      dialog,
      dialog.locator('button[type="submit"]'),
      subscription,
      "terminal.create",
    );
  });

  test("Past Sessions fresh Start discloses and uses the resolved default", async ({
    page,
  }) => {
    await setup(page, {}, "account.resolve");
    await page.goto(`/?project=${singleId}&tab=terminals`);
    await resolveSubscription(page, "client_default");
    await releaseAnswers(page);
    await answerWith(page, "terminal.list", {
      terminals: [],
      past_sessions: {
        plan_account_id: null,
        sessions: [
          {
            client: "claude_code",
            account_id: spare.id,
            session_id: "49a74f00-4a17-442e-b4ca-d660142e17d2",
            title: "Первый разговор",
            worktree_id: null,
            last_activity: ago(1),
            live: false,
            can_move_to_plan: false,
          },
        ],
      },
    } satisfies Result<"terminal.list">);
    await page
      .getByRole("button", { name: "Терминал с агентом", exact: true })
      .click();
    await page
      .getByRole("button", {
        name: ru.terminal.single.separateAgent("Claude Code"),
      })
      .click();
    const dialog = page.getByRole("dialog", { name: "Claude Code" });
    await dialog
      .getByRole("button", { name: ru.terminal.past.fresh, exact: true })
      .click();
    const start = dialog.locator('button[type="submit"]');
    await expect(dialog.locator(".launch-cost-slot")).toBeAttached();
    await expect(start).toBeEnabled();
    await page.evaluate(() => document.fonts.ready.then(() => undefined));
    const initial = await start.boundingBox();
    await holdAnswers(page, "account.resolve");
    await updateAccount(page, { ...subscription, updated_at: ago(3) });
    await answerIsLate(page);
    await rendered(page);
    expect(
      await start.boundingBox(),
      "Past Sessions Start stays in place while the default account refreshes",
    ).toEqual(initial);
    await releaseAnswers(page);
    await expectChargeDisclosure(
      dialog,
      start,
      subscription,
      "terminal.create",
    );
    const request = (await controlRequests(page)).find(
      ({ op }) => op === "terminal.create",
    );
    expect(request?.args).toMatchObject({
      accounts: [{ client: subscription.client, account_id: subscription.id }],
    });
    expect(request?.args).not.toHaveProperty("resume_past");
  });

  test("Retry after a refusal discloses changed charges on the named alternate account", async ({
    page,
  }) => {
    const terminal = stoppedWorker();
    const role = roles[1]!;
    await setup(page, {
      accounts: [
        {
          ...subscription,
          sign_in: { ...subscription.sign_in, state: "signed_out" },
        },
        spare,
      ],
      terminals: [terminal],
      roles: [{ ...role, state: "ended" }],
      planPreviews: {
        [role.id]: {
          ...plan(spare),
          choice: {
            account_id: subscription.id,
            client: subscription.client,
            applies: true,
            reason: "signed_out",
            retry_at: null,
          },
        },
      },
    });
    await page.goto(`/?project=${teamId}&tab=agents`);
    const item = page.locator(".roster-item").filter({
      has: page.locator(`[data-opener="roster:${terminal.id}"]`),
    });
    await item
      .getByRole("button", { name: roster.start(terminal.title), exact: true })
      .click();
    const refusal = item.getByRole("alert");
    await expectChargeDisclosure(
      refusal,
      refusal.getByRole("button", {
        name: words.startByPlan(spare.label),
        exact: true,
      }),
      spare,
      "agent.relaunch",
    );
  });

  test("Compact waiting row Start discloses changed charges on the same plan account", async ({
    page,
  }) => {
    const waiting = { ...roles[0]!, model: "claude-opus-5-5" };
    await setup(page, {
      roles: [waiting],
      planPreviews: { [waiting.id]: plan(subscription) },
    });
    await page.goto(`/?project=${teamId}&tab=agents`);
    const row = page.locator(
      `.agent-row-waiting[data-role-key="${waiting.key}"]`,
    );
    // The button is the direct row action. The saved-account form already
    // has its own cost line and is a different launch surface.
    const button = row.getByRole("button", {
      name: roster.start(waiting.title),
      exact: true,
    });
    await expect(button).toHaveAttribute("data-waiting-start", "");
    await expect(row).toContainText(subscription.label);
    await expectChargeDisclosure(
      page.locator(".roster-item").filter({ has: row }),
      button,
      subscription,
      "agent.start",
    );
  });

  for (const single of [false, true]) {
    test(`${single ? "Single-agent" : "Role"} form Start discloses changed charges on a manually selected account`, async ({
      page,
    }) => {
      await setup(page);
      await page.goto(
        `/?project=${single ? singleId : teamId}&tab=${single ? "overview" : "agents"}`,
      );
      await resolveSubscription(page);
      const form = single
        ? page.locator(".single-agent-start:visible")
        : page.getByRole("form", { name: ru.team.roleForm.title });
      if (single) {
        await page
          .getByRole("button", { name: ru.projectRun.startAgent, exact: true })
          .click();
      } else {
        await page
          .getByRole("button", { name: ru.team.roster.add, exact: true })
          .click();
        await form
          .getByRole("radio", {
            name: ru.team.roleForm.areas.design,
            exact: true,
          })
          .check();
      }
      const account = form.getByRole("combobox", {
        name: ru.terminal.single.account,
        exact: true,
      });
      await account.click();
      await page
        .getByRole("option", { name: subscription.label, exact: true })
        .click();
      await expect(account).toContainText(subscription.label);
      await expectChargeDisclosure(
        form,
        form.locator('button[type="submit"]'),
        subscription,
        "agent.start",
      );
    });
  }

  test("Handover by the plan discloses changed charges on the named account", async ({
    page,
  }) => {
    const terminal = stoppedWorker();
    const role = roles[1]!;
    await setup(page, {
      roles: [{ ...role, state: "ended" }],
      terminals: [terminal],
      planPreviews: { [role.id]: plan(subscription) },
      handoverFiles: [],
      dialogueTurn: null,
    });
    await page.goto(
      `/?project=${teamId}&tab=terminals&terminal=${terminal.id}`,
    );
    await page.locator(".terminal-head .role-tab-more").click();
    await page
      .getByRole("group", { name: ru.terminal.role.more })
      .getByRole("button", { name: ru.handover.menu, exact: true })
      .click();
    const form = page.getByRole("dialog", { name: ru.handover.title });
    await expect(
      form.getByRole("combobox", { name: ru.handover.account, exact: true }),
    ).toContainText(subscription.label);
    await expectChargeDisclosure(
      form,
      form.getByRole("button", { name: ru.handover.submit, exact: true }),
      subscription,
      "agent.relaunch",
    );
  });

  for (const single of [false, true]) {
    const surface = single ? "Saved single agent" : "Saved team role";
    test(`${surface} discloses changed charges on its plan account`, async ({
      page,
    }) => {
      const role = roles[single ? 2 : 0]!;
      const waiting = {
        ...role,
        key: single ? role.key : "pm",
        title: single ? role.title : "ПМ",
        model: null,
        terminal_id: null,
        state: "never_started" as const,
        control: { ...role.control!, launch: null },
      };
      await setup(page, {
        roles: [waiting],
        planPreviews: { [waiting.id]: plan(subscription) },
      });
      await page.goto(
        `/?project=${single ? singleId : teamId}&tab=${single ? "overview" : "agents"}`,
      );
      const card = page
        .locator(
          single
            ? ".single-agent-idle:visible"
            : `.agent-row-waiting[data-role-key="${waiting.key}"]`,
        )
        .locator(".saved-role-start");
      await expect(card).toContainText(subscription.label);
      await expectChargeDisclosure(
        card,
        card.getByRole("button", {
          name: roster.start(waiting.title),
          exact: true,
        }),
        subscription,
        "agent.start",
      );
    });
  }

  for (const single of [false, true]) {
    const surface = single ? "Single-agent" : "Role";
    test(`${surface} form discloses changed charges when starting by the plan`, async ({
      page,
    }) => {
      const role = roles[single ? 2 : 0]!;
      const planOp = "account.plan.preview";
      await setup(
        page,
        {
          roles: [{ ...role, state: "ended", terminal_id: null }],
          planPreviews: { [role.id]: plan(subscription) },
        },
        planOp,
      );
      await page.goto(
        `/?project=${single ? singleId : teamId}&tab=${single ? "overview" : "agents"}`,
      );
      const form = single
        ? page.locator(".single-agent-start:visible")
        : page.getByRole("form", { name: ru.team.roleForm.title });
      if (single) {
        await page
          .getByRole("button", { name: ru.projectRun.startAgent, exact: true })
          .click();
      } else {
        await page
          .getByRole("button", { name: ru.team.roster.add, exact: true })
          .click();
        await form
          .getByRole("radio", {
            name: ru.team.roleForm.areas.design,
            exact: true,
          })
          .check();
      }
      await answerIsLate(page);
      await answerWith(page, planOp, plan(subscription));
      await releaseAnswers(page);
      await expect(form.getByText(/Opus 5\.5/i).first()).toBeVisible();
      await expectChargeDisclosure(
        form,
        single
          ? form.locator('button[type="submit"]')
          : form.getByRole("button", { name: roster.startShort, exact: true }),
        subscription,
        "agent.start",
      );
    });
  }

  for (const single of [false, true]) {
    test(`${single ? "Single-agent" : "Role"} form announces a blocked Start below the button without moving it`, async ({
      page,
    }) => {
      const role = roles[single ? 2 : 0]!;
      const preview = { ...plan(subscription), next: null };
      const planOp = "account.plan.preview";
      await setup(
        page,
        {
          roles: [{ ...role, state: "ended", terminal_id: null }],
          planPreviews: { [role.id]: preview },
        },
        planOp,
      );
      await page.goto(
        `/?project=${single ? singleId : teamId}&tab=${single ? "overview" : "agents"}`,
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
          .getByRole("radio", {
            name: ru.team.roleForm.areas.design,
            exact: true,
          })
          .check();
      await answerIsLate(page);
      await answerWith(page, planOp, preview);
      await releaseAnswers(page);
      await expect(
        form.getByRole("combobox", { name: ru.terminal.single.account }),
      ).toContainText(words.byPlanNone);
      const start = form.locator('button[type="submit"]');
      const note = form
        .getByRole("status")
        .filter({ hasText: words.byPlanNone });
      const position = () =>
        start.evaluate((button) => {
          const box = button.getBoundingClientRect();
          const form = button.closest("form")!.getBoundingClientRect();
          return {
            top: box.top - form.top,
            left: box.left - form.left,
            width: box.width,
            height: box.height,
          };
        });
      await expect(start).toBeEnabled();
      await expect(note).toHaveCount(0);
      const before = await position();
      await start.click();
      await expect(note).toHaveText(words.byPlanNone);
      await expect(note).toBeVisible();
      expect(await position()).toEqual(before);
      expect(await sentTimes(page, "agent.start")).toBe(0);
    });
  }

  test("Single-agent overview adoption discloses changed charges on the live account", async ({
    page,
  }) => {
    const adoption = {
      client: subscription.client,
      account_id: subscription.id,
      session_id: "49a74f00-4a17-442e-b4ca-d660142e17d2",
    };
    const source: Common_Terminal = {
      ...terminals[1]!,
      agent: undefined,
      hand_session: adoption,
    };
    await setup(page, { terminals: [source] });
    await page.goto(`/?project=${singleId}&tab=overview`);
    await answerWith(page, "terminal.list", {
      terminals: [source],
      adoption,
    } satisfies Result<"terminal.list">);
    const card = page.locator(".single-agent-idle");
    await card
      .getByRole("button", { name: ru.terminal.single.adopt, exact: true })
      .click();
    const form = card.locator("form.core-form");
    const confirmation = form.locator('input[name="confirm_stop"]');
    await confirmation.check();
    await expect(confirmation).toBeChecked();
    await expectChargeDisclosure(
      form,
      form.getByRole("button", {
        name: ru.terminal.single.adopt,
        exact: true,
      }),
      subscription,
      "agent.start",
    );
  });

  test("A role form resuming a Claude conversation discloses changed charges", async ({
    page,
  }) => {
    const adoption = {
      client: subscription.client,
      account_id: subscription.id,
      session_id: "2d47d174-fe55-4550-aa7a-32e3c7a48fa5",
    };
    const source: Common_Terminal = {
      ...terminals[0]!,
      agent: undefined,
      hand_session: adoption,
    };
    await setup(page, { terminals: [source] });
    await page.goto(`/?project=${teamId}&tab=agents`);
    await answerWith(page, "terminal.list", {
      terminals: [source],
      adoption,
    } satisfies Result<"terminal.list">);
    await page
      .locator(".roster-standalone")
      .getByRole("button", { name: roster.makeRole, exact: true })
      .click();
    const form = page.getByRole("form", { name: roster.makeRole });
    await expect(form).toContainText(subscription.label);
    await form
      .getByRole("radio", { name: ru.team.roleForm.areas.design, exact: true })
      .check();
    await form.getByRole("checkbox", { name: roster.confirmStop }).check();
    await expectChargeDisclosure(
      form,
      form.getByRole("button", { name: roster.resumeAsRole, exact: true }),
      subscription,
      "agent.start",
    );
  });

  test("A single-agent form resuming a Claude conversation discloses changed charges", async ({
    page,
  }) => {
    const title = "Первый разговор";
    await setup(page);
    await page.goto(`/?project=${singleId}&tab=overview`);
    await resolveSubscription(page);
    await answerWith(page, "terminal.list", {
      terminals: [],
      past_sessions: {
        plan_account_id: null,
        sessions: [
          {
            client: "claude_code",
            account_id: subscription.id,
            session_id: "c4058e3f-1249-42bf-95ef-3f66c9bb5ad8",
            title,
            worktree_id: null,
            last_activity: ago(1),
            live: false,
            can_move_to_plan: false,
          },
        ],
      },
    } satisfies Result<"terminal.list">);
    await page
      .getByRole("button", { name: ru.projectRun.startAgent, exact: true })
      .click();
    const form = page.locator(".single-agent-start:visible");
    await expect(
      form.getByRole("button", { name: new RegExp(title) }),
    ).toHaveAttribute("aria-pressed", "true");
    await expectChargeDisclosure(
      form,
      form.locator('button[type="submit"]'),
      subscription,
      "agent.start",
    );
  });

  test("A single-agent form starting on the default account discloses changed charges", async ({
    page,
  }) => {
    await setup(
      page,
      {
        roles: [{ ...roles[2]!, state: "ended", terminal_id: null }],
        planPreviews: {},
      },
      "account.resolve",
    );
    await page.goto(`/?project=${singleId}&tab=overview`);
    await resolveSubscription(page, "client_default");
    await page
      .getByRole("button", { name: ru.projectRun.startAgent, exact: true })
      .click();
    const form = page.locator(".single-agent-start:visible");
    await answerIsLate(page);
    await releaseAnswers(page);
    await expect(
      form.getByRole("combobox", { name: ru.terminal.single.account }),
    ).toHaveText(ru.terminal.single.launchOrderAccount(subscription.label));
    await expectChargeDisclosure(
      form,
      form.locator('button[type="submit"]'),
      subscription,
      "agent.start",
    );
  });

  for (const managed of [false, true]) {
    test(`The role form puts its ${managed ? "package" : "account"} refusal before the cost`, async ({
      page,
    }) => {
      const account = { ...subscription, overage: "unknown" as const };
      await setup(page, {
        accounts: [account],
        planPreviews: {},
        launches: [
          managed
            ? "package_unavailable"
            : { held: ago(-20), account: account.id },
        ],
      });
      await page.goto(`/?project=${teamId}&tab=agents`);
      await answerWith(page, "account.resolve", {
        account,
        binding: {
          client: account.client,
          account_id: account.id,
          resolved_by: "client_default",
        },
      } satisfies Result<"account.resolve">);
      await page
        .getByRole("button", { name: ru.team.roster.add, exact: true })
        .click();
      const form = page.getByRole("form", { name: ru.team.roleForm.title });
      await form
        .getByRole("radio", {
          name: ru.team.roleForm.areas.design,
          exact: true,
        })
        .check();
      if (managed)
        await form.getByRole("switch", { name: /Писать в диалоге/ }).click();
      await expect(
        form.getByRole("combobox", { name: ru.terminal.single.account }),
      ).toContainText(account.label);
      const start = form.locator('button[type="submit"]');
      const cost = form.getByText(words.overageUnknown(account.label), {
        exact: true,
      });
      await expect(cost).toBeVisible();
      await start.click();
      const refusal = page.locator(".core-role-form").getByRole("alert");
      await expect(refusal).toBeVisible();
      await expect
        .poll(
          async () => {
            const [button, alert, line] = await Promise.all([
              start.boundingBox(),
              refusal.boundingBox(),
              cost.boundingBox(),
            ]);
            return !!(
              button &&
              alert &&
              line &&
              button.y + button.height <= alert.y &&
              alert.y + alert.height <= line.y
            );
          },
          { message: "The role form's refusal stands between Start and cost" },
        )
        .toBe(true);
      expect(await sentTimes(page, "agent.start")).toBe(1);
    });
  }

  test("A role form starting on the default account discloses changed charges", async ({
    page,
  }) => {
    await setup(page, { planPreviews: {} });
    await page.goto(`/?project=${teamId}&tab=agents`);
    await resolveSubscription(page, "client_default");
    await page
      .getByRole("button", { name: ru.team.roster.add, exact: true })
      .click();
    const form = page.getByRole("form", { name: ru.team.roleForm.title });
    await form
      .getByRole("radio", { name: ru.team.roleForm.areas.design, exact: true })
      .check();
    const button = form.locator('button[type="submit"]');
    await expect(button).toBeEnabled();
    await expect(wording(form, subscription.label, "unknown")).toHaveCount(0);
    await expect(wording(form, subscription.label, "possible")).toHaveCount(0);

    // Without a default-account read this form can send the held press. Show
    // the two missing lines independently before exercising the press itself.
    await updateAccount(page, {
      ...subscription,
      overage: "unknown",
      updated_at: ago(2),
    });
    await expect
      .soft(
        wording(form, subscription.label, "unknown"),
        "The unknown default-account cost line is visible beside Start",
      )
      .toBeVisible();
    await updateAccount(page, {
      ...subscription,
      overage: "possible",
      updated_at: ago(1),
    });
    await expect(
      wording(form, subscription.label, "possible"),
      "The possible default-account cost line is visible beside Start",
    ).toBeVisible();

    const before = await sentTimes(page, "agent.start");
    await button.scrollIntoViewIfNeeded();
    await rendered(page);
    const startBox = await button.boundingBox();
    await releaseOnNewTerms(button, () =>
      updateAccount(page, {
        ...subscription,
        overage: "unknown",
        updated_at: ago(0),
      }),
    );
    await expect(wording(form, subscription.label, "unknown")).toBeVisible();
    await expect(wording(form, subscription.label, "possible")).toHaveCount(0);
    expect(await sentTimes(page, "agent.start")).toBe(before);
    expect(await button.boundingBox()).toEqual(startBox);
    await button.focus();
    await page.keyboard.down("Enter");
    await page.keyboard.down("Enter");
    await page.keyboard.up("Enter");
    await expect.poll(() => sentTimes(page, "agent.start")).toBe(before + 1);
  });
}
