// ADE-485: the account a role starts on in a project with a plan (accounts.md 3.4). The menu and the
// replace form name it before the press, the press sends what they named, and a refusal about it
// offers the plan or another account. The fake core keeps every relaunch it was asked for.
import { expect, test, type Page, type TestInfo } from "@playwright/test";
import { en } from "../src/i18n/en";
import { ru } from "../src/i18n/ru";
import type { Args, ClientFrame, Result } from "../src/ipc/wire";
import type {
  Common_Account,
  Common_AdapterRole,
  Common_Project,
  Common_Terminal,
} from "../src/ipc/wire.generated";
import {
  accounts,
  roles,
  teamProject,
  terminals,
  workerTerminal,
} from "./support/control-core";
import { addCoreBridge, shot, type FixtureBuild } from "./support/core-build";

type Language = "ru" | "en";
type Preview = Result<"account.plan.preview">;
type Relaunch = Args<"agent.relaunch">;
type Refusal = { code: string; details: Record<string, unknown> };
/** What a start would take, by the session it asks for. */
type Previews = { new: Preview; resume: Preview };

const catalogs = { en, ru };
const until = new Date(Date.now() + 3 * 3_600_000).toISOString();

function account(label: string, index: number): Common_Account {
  return {
    ...accounts[0]!,
    id: `01a254bc-f780-7004-8004-5eed0000048${index}`,
    label,
    client: "codex",
  };
}
const own = account("Codex 1", 1);
const planned = account("Codex 2", 2);
const chosen = account("Codex 3", 3);

function preview(
  next: Common_Account | null,
  transition: "start" | "resume",
  choice?: { applies: boolean; reason?: string },
): Preview {
  return {
    outcome: null,
    active: null,
    limits: [],
    skipped: [],
    next: next && {
      account_id: next.id,
      client: next.client,
      model: "gpt-5.6",
      transition,
    },
    reason: next ? null : "vendor_limit_reached",
    retry_at: null,
    auto_move: true,
    choice: choice
      ? {
          account_id: chosen.id,
          client: chosen.client,
          applies: choice.applies,
          reason: choice.reason ?? null,
          retry_at: null,
        }
      : null,
  };
}

const byPlan: Previews = {
  new: preview(planned, "start"),
  resume: preview(own, "resume"),
};
const byChoice: Previews = {
  new: preview(planned, "start", { applies: true }),
  resume: preview(own, "resume", { applies: true }),
};
const choiceStays: Previews = {
  new: preview(planned, "start", { applies: true }),
  resume: preview(own, "resume", { applies: false }),
};
const noRoom: Previews = {
  new: preview(null, "start", { applies: true }),
  resume: preview(null, "resume", { applies: true }),
};

/** The chosen account cannot start, for the reason with the most words. */
const full = { applies: true, reason: "vendor_limit_unknown" };
const choiceFull: Previews = {
  new: preview(planned, "start", full),
  resume: preview(own, "resume", full),
};

type Setup = FixtureBuild & {
  language: Language;
  project: Common_Project;
  accounts: Common_Account[];
  roles: Common_AdapterRole[];
  terminal: Common_Terminal;
  previews: Previews;
  /** Answers the first relaunch; the later ones wait for good. */
  refusal?: Refusal;
  /** The previews after that refusal, when it changes them. */
  after?: Previews;
  /** `hold`: the previews wait for `ADE_NAME_ACCOUNTS`; `refuse`: there are none. */
  naming?: "hold" | "refuse";
};

function bridge(setup: Setup) {
  localStorage.setItem("ade.ui.language.v1", setup.language);
  const at = new Date().toISOString();
  const epoch = "01a254bc-f780-7008-8006-5eed00000485";
  const core = {
    build: setup.build,
    version: "0.1.0",
    instance_id: epoch,
    boot: "fixture",
    state: "ready",
    started_at: at,
  };
  const limits = {
    max_frame_bytes: 4194304,
    max_inflight: 64,
    max_input_bytes: 65536,
    input_queue_bytes: 1048576,
    max_snapshot_bytes: 2097152,
    max_outbound_bytes: 16777216,
    journal_events: 10000,
    journal_ms: 600000,
    max_sub_pending: 2000,
    hello_timeout_ms: 5000,
  };
  const status = {
    core,
    limits,
    store: { state: "ok" },
    git: { available: true, version: null },
    environment: { source: "inherited", warning: null, read_at: at },
    projects_root: "/projects",
  };
  let previews = setup.previews;
  let refusal = setup.refusal;
  const relaunches: Args<"agent.relaunch">[] = [];
  let named = false;
  const held: (() => void)[] = [];
  const callbacks = new Map<number, (message: unknown) => void>();
  let channel: ((message: unknown) => void) | undefined;
  let index = 0;
  const encoder = new TextEncoder();
  const decoder = new TextDecoder();

  function send(frame: object) {
    const bytes = encoder.encode(JSON.stringify(frame));
    const message = new Uint8Array(bytes.length + 1);
    message.set(bytes, 1);
    channel?.({ index: index++, message });
  }

  function answer(frame: Extract<ClientFrame, { t: "req" }>) {
    const { id, op } = frame;
    const result = (value: object) =>
      send({ t: "res", id, ev: 1, ok: true, result: value });
    switch (op) {
      case "core.status":
        return result(status);
      case "events.subscribe":
        return result({
          sub: 1,
          cursor: { epoch, ev: 1 },
          snapshot: {
            core: status,
            projects: [setup.project],
            accounts: setup.accounts,
            operations: [],
            terminals: [setup.terminal],
            worktrees: [],
            roles: setup.roles,
          },
        });
      case "project.list":
        return result({ root: "/projects", projects: [setup.project] });
      case "account.list":
        return result({ accounts: setup.accounts });
      case "terminal.list":
        return result({ terminals: [setup.terminal] });
      case "role.list":
        return result({ roles: setup.roles });
      case "account.detect":
        return result({ clients: [], candidates: [] });
      case "account.plan.get":
        return result({
          revision: 1,
          mode: "managed",
          plan: { auto_move: true, allowed: [], overflow: [] },
          roles: [],
          limits: [],
        });
      case "account.plan.preview": {
        const args = frame.args as { session?: "new" | "resume" };
        const name = () => result(previews[args.session ?? "new"]);
        if (setup.naming === "refuse")
          return send({
            t: "res",
            id,
            ev: 1,
            ok: false,
            error: {
              code: "invalid_argument",
              message: "unknown field",
              retryable: false,
              admitted: false,
              details: {},
            },
          });
        if (setup.naming === "hold" && !named) {
          held.push(name);
          return;
        }
        return name();
      }
      case "agent.handover_pack":
        return result({
          estimate: true,
          resume: {
            available: true,
            via: "relaunch",
            reasons: [],
            checked: [],
            deferred: [],
          },
          note: {
            possible_after_wait: false,
            eligible_now: false,
            reason: "no_note_transport",
            reason_now: "no_note_transport",
          },
          confirm_default: false,
          parts: [],
        });
      case "agent.relaunch": {
        relaunches.push(frame.args as Args<"agent.relaunch">);
        if (!refusal) return;
        send({
          t: "res",
          id,
          ev: 1,
          ok: false,
          error: {
            ...refusal,
            message: "refused",
            retryable: true,
            admitted: false,
          },
        });
        refusal = undefined;
        previews = setup.after ?? previews;
        return;
      }
      default:
        return result({});
    }
  }

  Object.assign(window, {
    isTauri: true,
    ADE_RELAUNCHES: () => relaunches,
    ADE_NAME_ACCOUNTS: () => {
      named = true;
      for (const name of held.splice(0)) name();
    },
    __TAURI_INTERNALS__: {
      transformCallback(callback: (message: unknown) => void) {
        const id = callbacks.size + 1;
        callbacks.set(id, callback);
        return id;
      },
      unregisterCallback(id: number) {
        callbacks.delete(id);
      },
      async invoke(command: string, args: unknown) {
        switch (command) {
          case "desktop_build":
            return setup.desktop;
          case "core_open":
            channel = callbacks.get(
              (args as { channel: { id: number } }).channel.id,
            );
            index = 0;
            return { conn: 1 };
          case "core_send": {
            const frame = JSON.parse(
              decoder.decode((args as Uint8Array).subarray(1)),
            ) as ClientFrame;
            if (frame.t === "hello")
              send({
                t: "welcome",
                protocol: 1,
                core,
                features: ["accounts", "account_plan", "agents"],
                limits,
                principal: { kind: "owner", via: "peer" },
                grants: [{ ops: ["*"], scope: { kind: "all" } }],
              });
            if (frame.t === "req") answer(frame);
            return null;
          }
          default:
            return null;
        }
      },
    },
  });
}

async function open(
  page: Page,
  language: Language,
  width: number,
  scene: Pick<Setup, "previews" | "refusal" | "after" | "naming">,
) {
  const source = terminals[0]!;
  const agent = source.agent!;
  await page.setViewportSize({ width, height: width === 390 ? 844 : 960 });
  await addCoreBridge<Setup>(page, bridge, {
    language,
    project: teamProject,
    accounts: [own, planned, chosen],
    roles: roles.filter((role) => role.id === agent.role_id),
    terminal: {
      ...source,
      state: "running",
      generation: 2,
      title: "Worker 1",
      accounts: [
        { client: "codex", account_id: own.id, resolved_by: "explicit" },
      ],
      agent: {
        ...agent,
        client: "codex",
        model: "gpt-5.6",
        state: "waiting_input",
        notes: [],
        session: {
          ...agent.session,
          client: "codex",
          id: "7d1908e8-0f34-4ec7-9435-f6c3e4ccb485",
          verification: "verified",
          resumable: true,
        },
      },
    },
    ...scene,
  });
  await page.goto(
    `/?project=${teamProject.id}&tab=terminals&terminal=${workerTerminal}`,
  );
  const words = catalogs[language];
  const role = words.terminal.role;
  return {
    words: words.core.launchAccount,
    role,
    handover: words.handover,
    menu: page.getByRole("group", { name: role.more, exact: true }),
    openMenu: () =>
      page.getByRole("button", { name: role.more, exact: true }).click(),
    /** A menu item and the question a running agent asks after it. */
    async press(label: string) {
      await page
        .getByRole("group", { name: role.more, exact: true })
        .getByRole("button", { name: label })
        .click();
      await page
        .getByRole("button", { name: role.confirmYes(label), exact: true })
        .click();
    },
    relaunches: () =>
      page.evaluate(() =>
        (
          window as unknown as { ADE_RELAUNCHES: () => unknown[] }
        ).ADE_RELAUNCHES(),
      ) as Promise<Relaunch[]>,
  };
}

const frame = (
  info: TestInfo,
  name: string,
  language: Language,
  width: number,
) => info.outputPath(`ade-485-${name}-${language}-${width}.png`);

const refusedChoice: Refusal = {
  code: "account_unusable",
  details: {
    reason: "vendor_limit_reached",
    chosen_by: "person",
    role_id: terminals[0]!.agent!.role_id,
    account_id: chosen.id,
    resets_at: until,
  },
};

const sizes: [Language, number][] = [
  ["ru", 390],
  ["ru", 1024],
  ["ru", 1200],
  ["ru", 1440],
  ["en", 390],
  ["en", 1440],
];

for (const [language, width] of sizes) {
  test(`The menu names the account before the press, ${language} ${width}`, async ({
    page,
  }, info) => {
    const view = await open(page, language, width, { previews: byChoice });
    await view.openMenu();
    await expect(
      view.menu.getByText(view.words.sameChosen(chosen.label)),
    ).toBeVisible();
    await expect(
      view.menu.getByText(view.words.newChosen(chosen.label)),
    ).toBeVisible();
    await shot(page, { path: frame(info, "same-chosen", language, width) });
  });

  test(`The menu says a session cannot go to the chosen account, ${language} ${width}`, async ({
    page,
  }, info) => {
    const view = await open(page, language, width, { previews: choiceStays });
    await view.openMenu();
    await expect(
      view.menu.getByText(view.words.sameNotCarried(own.label, chosen.label)),
    ).toBeVisible();
    await shot(page, { path: frame(info, "not-carried", language, width) });
  });

  test(`A refused choice offers the plan and another account, ${language} ${width}`, async ({
    page,
  }, info) => {
    const view = await open(page, language, width, {
      previews: byChoice,
      refusal: refusedChoice,
    });
    await view.openMenu();
    await expect(
      view.menu.getByText(view.words.newChosen(chosen.label)),
    ).toBeVisible();
    await view.press(view.role.newSession);
    const refusal = page.locator(".launch-refusal");
    await expect(refusal).toContainText(
      view.words.refused(chosen.label, view.words.reasons.limitUntil(until)),
    );
    const byPlanButton = refusal.getByRole("button", {
      name: view.words.startByPlan(planned.label),
    });
    await expect(byPlanButton).toBeVisible();
    await expect(
      refusal.getByRole("button", { name: view.words.chooseAnother }),
    ).toBeVisible();
    await refusal.scrollIntoViewIfNeeded();
    await shot(page, { path: frame(info, "refused", language, width) });
    await byPlanButton.click();
    await expect.poll(view.relaunches).toHaveLength(2);
    const [first, second] = await view.relaunches();
    expect(first).toMatchObject({
      session: "new",
      expect_account_id: chosen.id,
    });
    expect(first).not.toHaveProperty("account_id");
    expect(second).toMatchObject({
      session: "new",
      by_plan: true,
      expect_account_id: planned.id,
    });
  });

  test(`A refused choice says the plan has no room, ${language} ${width}`, async ({
    page,
  }, info) => {
    const view = await open(page, language, width, {
      previews: noRoom,
      refusal: refusedChoice,
    });
    await view.openMenu();
    await view.press(view.role.newSession);
    const refusal = page.locator(".launch-refusal");
    await expect(refusal.getByText(view.words.planNoRoom)).toBeVisible();
    await refusal.scrollIntoViewIfNeeded();
    await shot(page, { path: frame(info, "no-room", language, width) });
    await refusal
      .getByRole("button", { name: view.words.chooseAnother })
      .click();
    await expect(
      page.getByRole("combobox", {
        name: view.handover.account,
        exact: true,
      }),
    ).toBeFocused();
  });

  test(`An account that changed starts nothing and is shown, ${language} ${width}`, async ({
    page,
  }, info) => {
    const view = await open(page, language, width, {
      previews: { ...byPlan, new: preview(own, "start") },
      refusal: {
        code: "conflict",
        details: {
          reason: "account_changed",
          expected_account_id: own.id,
          account_id: planned.id,
        },
      },
      after: byPlan,
    });
    await view.openMenu();
    await expect(
      view.menu.getByText(view.words.newByPlan(own.label)),
    ).toBeVisible();
    await view.press(view.role.newSession);
    const notice = page.locator(".launch-refusal");
    await expect(notice).toContainText(
      view.words.changed(own.label, planned.label),
    );
    await notice.scrollIntoViewIfNeeded();
    await shot(page, { path: frame(info, "changed", language, width) });
    await view.openMenu();
    await expect(
      view.menu.getByText(view.words.newByPlan(planned.label)),
    ).toBeVisible();
    await view.press(view.role.newSession);
    await expect.poll(view.relaunches).toHaveLength(2);
    const asked = await view.relaunches();
    expect(asked.map((args) => args.expect_account_id)).toEqual([
      own.id,
      planned.id,
    ]);
  });
}

for (const session of ["new", "resume"] as const) {
  test(`A press on a chosen account without room leaves the agent running, ${session}`, async ({
    page,
  }, info) => {
    const view = await open(page, "ru", 390, { previews: choiceFull });
    await view.openMenu();
    const reason = view.words.reasons.unread;
    const line = view.menu.getByText(
      view.words.chosenBlocked(chosen.label, reason),
    );
    await expect(line).toHaveCount(2);
    if (session === "new") {
      await line.last().scrollIntoViewIfNeeded();
      await shot(page, {
        path: frame(info, "no-room-before-press", "ru", 390),
      });
    }
    await view.menu
      .getByRole("button", {
        name:
          session === "new" ? view.role.newSession : view.role.restartSession,
      })
      .click();
    // At once: no question about the running agent, and nothing sent.
    const refusal = page.locator(".launch-refusal");
    await expect(refusal).toContainText(
      view.words.refused(chosen.label, reason),
    );
    await expect(page.locator(".core-confirm")).toHaveCount(0);
    await expect(
      refusal.getByRole("button", { name: view.words.chooseAnother }),
    ).toBeVisible();
    const target = session === "new" ? planned : own;
    const byPlanButton = refusal.getByRole("button", {
      name: view.words.startByPlan(target.label),
    });
    await expect(byPlanButton).toBeVisible();
    expect(await view.relaunches()).toEqual([]);
    await byPlanButton.click();
    await expect.poll(view.relaunches).toHaveLength(1);
    expect((await view.relaunches())[0]).toMatchObject({
      session,
      by_plan: true,
      expect_account_id: target.id,
    });
  });
}

test("The menu starts nothing until the core names the account", async ({
  page,
}) => {
  const view = await open(page, "ru", 1440, {
    previews: byPlan,
    naming: "hold",
  });
  await view.openMenu();
  const item = view.menu.getByRole("button", { name: view.role.newSession });
  const same = view.menu.getByRole("button", {
    name: view.role.restartSession,
  });
  await expect(item).toBeDisabled();
  await expect(same).toBeDisabled();
  await expect(
    view.menu.getByText(catalogs.ru.accounts.plan.checking),
  ).toHaveCount(2);
  await page.evaluate(() =>
    (
      window as unknown as { ADE_NAME_ACCOUNTS: () => void }
    ).ADE_NAME_ACCOUNTS(),
  );
  await expect(
    view.menu.getByText(view.words.newByPlan(planned.label)),
  ).toBeVisible();
  await expect(same).toBeEnabled();
  await view.press(view.role.newSession);
  await expect.poll(view.relaunches).toHaveLength(1);
  expect((await view.relaunches())[0]).toMatchObject({
    expect_account_id: planned.id,
  });
});

test("A core that cannot name the account still starts the agent", async ({
  page,
}) => {
  const view = await open(page, "ru", 1440, {
    previews: byPlan,
    naming: "refuse",
  });
  await view.openMenu();
  await view.press(view.role.newSession);
  await expect.poll(view.relaunches).toHaveLength(1);
  const [sent] = await view.relaunches();
  expect(sent).toMatchObject({ session: "new" });
  expect(sent).not.toHaveProperty("expect_account_id");
  expect(sent).not.toHaveProperty("account_id");
});

test("The replace form sends an account only when the person picked one", async ({
  page,
}) => {
  const view = await open(page, "ru", 1440, {
    previews: byChoice,
    // Each press is refused once, so the form's next one can be read as well.
    refusal: refusedChoice,
  });
  await view.openMenu();
  await view.menu
    .getByRole("button", { name: view.handover.menu, exact: true })
    .click();
  const field = page.getByRole("combobox", {
    name: view.handover.account,
    exact: true,
  });
  await expect(field).toContainText(chosen.label);
  const submit = page.getByRole("button", {
    name: view.handover.submit,
    exact: true,
  });
  const confirm = page.getByRole("button", {
    name: view.role.confirmYes(view.handover.submit),
    exact: true,
  });
  await submit.click();
  await confirm.click();
  await expect.poll(view.relaunches).toHaveLength(1);
  const [untouched] = await view.relaunches();
  expect(untouched).toMatchObject({
    session: "resume",
    expect_account_id: chosen.id,
  });
  expect(untouched).not.toHaveProperty("account_id");

  // The first item takes the role back to the plan.
  await field.click();
  await page
    .getByRole("option", { name: view.words.byPlan(own.label) })
    .click();
  await submit.click();
  await confirm.click();
  await expect.poll(view.relaunches).toHaveLength(2);
  const back = (await view.relaunches())[1];
  expect(back).toMatchObject({ by_plan: true, expect_account_id: own.id });
  expect(back).not.toHaveProperty("account_id");
});

test("The replace form sends the account the person picked", async ({
  page,
}) => {
  const view = await open(page, "ru", 1440, { previews: byPlan });
  await view.openMenu();
  await view.menu
    .getByRole("button", { name: view.handover.menu, exact: true })
    .click();
  const field = page.getByRole("combobox", {
    name: view.handover.account,
    exact: true,
  });
  await expect(field).toContainText(view.words.byPlan(own.label));
  await field.click();
  await page.getByRole("option", { name: chosen.label }).click();
  await page
    .getByRole("button", { name: view.handover.submit, exact: true })
    .click();
  await page
    .getByRole("button", {
      name: view.role.confirmYes(view.handover.submit),
      exact: true,
    })
    .click();
  await expect.poll(view.relaunches).toHaveLength(1);
  const [sent] = await view.relaunches();
  expect(sent).toMatchObject({ account_id: chosen.id });
  expect(sent).not.toHaveProperty("by_plan");
  expect(sent).not.toHaveProperty("expect_account_id");
});
