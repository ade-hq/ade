import { expect, test, type Page } from "@playwright/test";
import type { ClientFrame, Result } from "../src/ipc/wire";
import type { Wire } from "../src/ipc/wire.generated";
import {
  accounts,
  roles,
  teamProject,
  terminals,
} from "./support/control-core";
import { addCoreBridge, shot, type FixtureBuild } from "./support/core-build";

type PlanScenario =
  | "empty"
  | "removed"
  | "inherited"
  | "mixed"
  | "one"
  | "several"
  | "none"
  | "failed"
  | "silent"
  | "preview";

type Setup = FixtureBuild & {
  project: typeof teamProject;
  roles: typeof roles;
  terminals: typeof terminals;
  accounts: typeof accounts;
  scenario?: PlanScenario;
  language?: "en" | "ru";
};

type Probe = {
  arm: () => void;
  event: (
    kind: "account" | "role" | "terminal" | "usage",
    turn: number,
  ) => void;
  answer: (
    code?: Wire["error"]["code"],
    revision?: number,
    retryable?: boolean,
  ) => void;
  answerRemovalChecks: () => void;
  refuseNextPreview: () => void;
  previewDrafts: (boolean | null)[];
  counts: () => { asks: number; open: number; peak: number };
  log: unknown[];
};

function bridge(setup: Setup) {
  localStorage.setItem("ade.ui.language.v1", setup.language ?? "en");
  const core = {
    build: setup.build,
    version: "0.1.0",
    instance_id: "01a254bc-f780-7000-8000-5eed00000000",
    boot: "fixture",
    state: "ready",
    started_at: new Date().toISOString(),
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
    environment: {
      source: "inherited",
      warning: null,
      read_at: core.started_at,
    },
    projects_root: "/projects",
    control: { available: true },
  };
  const features = ["agents", "accounts", "account_plan", "control"];
  const projects =
    setup.scenario === "several"
      ? [
          setup.project,
          ...Array.from({ length: 3 }, (_, index) => ({
            ...setup.project,
            id: setup.project.id.slice(0, -2) + String(30 + index),
            key: `fixture-${index}`,
            name: `Fixture ${index + 2}`,
          })),
        ]
      : [setup.project];
  const hasRemoved =
    setup.scenario === "removed" ||
    setup.scenario === "inherited" ||
    setup.scenario === "mixed";
  let registered = hasRemoved ? setup.accounts.slice(1) : setup.accounts;
  const allowed = (account: (typeof accounts)[number]) => ({
    account_id: account.id,
    client: account.client,
    spend_cap: null,
    limit_share_percent: null,
    five_hour_share_percent: null,
  });
  let plan: Result<"account.plan.get"> = {
    revision: 0,
    mode: setup.scenario ? "managed" : "legacy",
    plan: {
      auto_move: false,
      allowed:
        !setup.scenario || setup.scenario === "empty"
          ? []
          : setup.accounts
              .slice(
                0,
                setup.scenario === "none" || setup.scenario === "mixed" ? 2 : 1,
              )
              .map(allowed),
      overflow: [],
    },
    roles: setup.roles.map(({ id, title }) => ({ id, title })),
    limits: hasRemoved
      ? [
          {
            account_id: setup.accounts[0]!.id,
            gates: [],
            unavailable: "removed",
          },
        ]
      : setup.scenario === "none"
        ? [
            {
              account_id: setup.accounts[1]!.id,
              gates: [
                {
                  kind: "ceiling",
                  limit_percent: 0,
                  vendor_percent: null,
                  gate: {
                    state: "at",
                    percent: null,
                    window: null,
                    resets_at: null,
                  },
                },
              ],
            },
          ]
        : [],
  };
  const callbacks = new Map<number, (message: unknown) => void>();
  const encoder = new TextEncoder();
  const decoder = new TextDecoder();
  const pending: number[] = [];
  const log: unknown[] = [];
  let hold = false;
  let holdRemovalCheck = setup.scenario === "silent";
  let refusePreview = false;
  let asks = 0;
  let peak = 0;
  let ev = 1;
  let index = 0;
  let sub = 0;
  let channel: ((message: unknown) => void) | undefined;

  function send(frame: object) {
    const bytes = encoder.encode(JSON.stringify(frame));
    const message = new Uint8Array(bytes.length + 1);
    message.set(bytes, 1);
    channel?.({ index: index++, message });
  }

  const reply = (id: number, result: object) =>
    send({ t: "res", id, ev, ok: true, result });
  const refuse = (id: number, code: Wire["error"]["code"], retryable = true) =>
    send({
      t: "res",
      id,
      ev,
      ok: false,
      error: {
        code,
        message: "private fixture /tmp/private-fixture",
        retryable,
        admitted: false,
        details: {},
      },
    });
  const publish = (name: string, data: object) =>
    send({ t: "evt", sub: 1, ev: ++ev, name, data });
  const probe: Probe = {
    log,
    previewDrafts: [],
    refuseNextPreview() {
      refusePreview = true;
    },
    answerRemovalChecks() {
      holdRemovalCheck = false;
    },
    arm() {
      hold = true;
    },
    counts: () => ({ asks, open: pending.length, peak }),
    answer(code, revision, retryable) {
      const id = pending.shift();
      if (id === undefined) throw new Error("No pending plan read");
      if (revision !== undefined) {
        const account = setup.accounts[0]!;
        return reply(id, {
          ...plan,
          revision,
          mode: "managed",
          plan: {
            auto_move: revision % 2 === 1,
            allowed: [
              {
                account_id: account.id,
                client: account.client,
                spend_cap: null,
                limit_share_percent: null,
                five_hour_share_percent: null,
              },
            ],
            overflow: [],
          },
        });
      }
      if (code === undefined) return reply(id, plan);
      refuse(id, code, retryable);
    },
    event(kind, turn) {
      const account = setup.accounts[0]!;
      const terminal = setup.terminals[0]!;
      const role = setup.roles[0]!;
      const at = new Date(
        Date.parse(core.started_at) + turn * 1000,
      ).toISOString();
      switch (kind) {
        case "account":
          publish("account.updated", {
            account: { ...account, updated_at: at },
          });
          break;
        case "role":
          publish("role.updated", { role: { ...role, updated_at: at } });
          break;
        case "terminal":
          publish("terminal.updated", {
            terminal: { ...terminal, updated_at: at },
          });
          break;
        case "usage":
          publish("usage.changed", {
            account_ids: [account.id],
            first_hour: at,
            last_hour: at,
          });
          break;
      }
    },
  };

  function answer({ id, op, args }: Extract<ClientFrame, { t: "req" }>) {
    switch (op) {
      case "core.status":
        return reply(id, status);
      case "events.subscribe":
        return reply(id, {
          sub: ++sub,
          cursor: { epoch: core.instance_id, ev },
          snapshot: {
            core: status,
            projects,
            terminals: setup.terminals,
            accounts: registered,
            worktrees: [],
            operations: [],
            roles: setup.roles,
          },
        });
      case "project.list":
        return reply(id, {
          root: "/projects",
          projects,
          creations: [],
        });
      case "account.plan.get": {
        const project = (args as { project_id?: string }).project_id;
        if (!projects.some(({ id: key }) => key === project))
          return reply(id, {
            ...plan,
            plan: setup.scenario === "inherited" ? plan.plan : null,
            mode: "template",
            roles: [],
          });
        if (holdRemovalCheck) return;
        if (setup.scenario === "failed") return refuse(id, "store_unavailable");
        if (!hold) return reply(id, plan);
        asks++;
        pending.push(id);
        peak = Math.max(peak, pending.length);
        return;
      }
      case "account.plan.set":
        plan = {
          ...plan,
          mode: "managed",
          plan: (args as { plan: typeof plan.plan }).plan,
          revision: plan.revision + 1,
        };
        return reply(id, plan);
      case "account.list":
        return reply(id, { accounts: registered });
      case "account.detect":
        return reply(id, { clients: [], candidates: [] });
      case "account.remove": {
        const { account_id } = args as { account_id: string };
        registered = registered.filter((account) => account.id !== account_id);
        publish("account.removed", { account_id });
        return reply(id, { account_id });
      }
      case "account.project.get":
        return reply(id, {
          settings: {
            project_id: setup.project.id,
            auto_move: false,
            allowed: [],
          },
        });
      case "account.plan.preview": {
        const draft = (args as { plan?: { auto_move: boolean } }).plan;
        if (setup.scenario === "preview") {
          probe.previewDrafts.push(draft?.auto_move ?? null);
          if (refusePreview) {
            refusePreview = false;
            return refuse(id, "response_too_large", false);
          }
        }
        const account = setup.accounts[0]!;
        return reply(id, {
          active:
            setup.scenario === "preview"
              ? { account_id: account.id, client: account.client }
              : null,
          next: null,
          reason: null,
          retry_at: null,
          auto_move: false,
          skipped: [],
          limits: [],
        });
      }
      case "role.list":
        return reply(id, { roles: setup.roles });
      case "terminal.list":
        return reply(id, { terminals: setup.terminals });
      case "control.approval.list":
        return reply(id, { approvals: [] });
      case "control.session.list":
        return reply(id, { sessions: [] });
      case "control.overage.list":
        return reply(id, { consents: [] });
      default:
        return reply(id, {});
    }
  }

  Object.assign(window, {
    ADE_PLAN_READ_PROBE: probe,
    isTauri: true,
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
          case "core_request_problem":
            log.push(args);
            return null;
          case "core_send": {
            const frame = JSON.parse(
              decoder.decode((args as Uint8Array).subarray(1)),
            ) as ClientFrame;
            if (frame.t === "hello")
              send({
                t: "welcome",
                protocol: 1,
                core,
                features,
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

declare global {
  interface Window {
    ADE_PLAN_READ_PROBE: Probe;
  }
}

async function fixture(
  page: Page,
  scenario?: PlanScenario,
  language: "en" | "ru" = "en",
  width = 800,
) {
  await page.setViewportSize({ width, height: 900 });
  await addCoreBridge<Setup>(page, bridge, {
    project: teamProject,
    terminals: terminals.filter(
      (terminal) => terminal.project_id === teamProject.id,
    ),
    roles: roles.filter((role) => role.project_id === teamProject.id),
    accounts,
    scenario,
    language,
  });
}

async function open(
  page: Page,
  scenario?: PlanScenario,
  language: "en" | "ru" = "en",
  width = 800,
) {
  await fixture(page, scenario, language, width);
  await page.goto(`/?project=${teamProject.id}&tab=overview`);
  const settings = page.getByRole("tab", {
    name: language === "ru" ? "Настройки" : "Settings",
    exact: true,
  });
  await expect(settings).toBeEnabled();
  await page.evaluate(() => window.ADE_PLAN_READ_PROBE.arm());
  await settings.click();
  const plan = page.locator("#project-account-plan");
  await expect(plan).toBeVisible();
  await expect.poll(async () => (await counts(page)).open).toBeGreaterThan(0);
  return plan;
}

const counts = (page: Page) =>
  page.evaluate(() => window.ADE_PLAN_READ_PROBE.counts());
const answer = (page: Page, code?: Wire["error"]["code"]) =>
  page.evaluate((code) => window.ADE_PLAN_READ_PROBE.answer(code), code);

test("@chromium @nightly-webkit ADE-944 slow reads coalesce team events and show an answer while events continue", async ({
  page,
}, info) => {
  const plan = await open(page);
  const burstMs = await page.evaluate(async () => {
    const start = performance.now();
    const probe = window.ADE_PLAN_READ_PROBE;
    for (let turn = 1; turn <= 68; turn++) {
      probe.event("terminal", turn);
      probe.event("role", turn);
      probe.event("usage", turn);
      probe.event("account", turn);
      await new Promise(requestAnimationFrame);
    }
    return Math.round(performance.now() - start);
  });
  const trace = {
    burstMs,
    events: 272,
    ...(await counts(page)),
    screen: await plan.innerText(),
  };
  await info.attach("slow-core-counts", {
    body: JSON.stringify(trace, null, 2),
    contentType: "application/json",
  });
  console.log(JSON.stringify(trace));
  expect(trace.screen, "waiting for a slow core must stay quiet").not.toContain(
    "Unexpected error",
  );
  expect(
    trace.peak,
    "unanswered account.plan.get requests after normal team events",
  ).toBe(1);
  const clock = await page.evaluate(() => {
    let turn = 100;
    return window.setInterval(() => {
      const probe = window.ADE_PLAN_READ_PROBE;
      probe.event("terminal", turn);
      probe.event("role", turn);
      probe.event("usage", turn);
      probe.event("account", turn++);
    }, 30);
  });
  try {
    const switching = plan.getByRole("checkbox", {
      name: "Switch when the project limit or account limit is reached",
    });
    for (const revision of [1, 2, 3]) {
      await page.evaluate(async (revision) => {
        const probe = window.ADE_PLAN_READ_PROBE;
        probe.event("account", 500 + revision);
        await new Promise(requestAnimationFrame);
        probe.answer(undefined, revision);
      }, revision);
      await expect(switching).toBeChecked({ checked: revision % 2 === 1 });
      await expect(
        plan.getByText(accounts[0]!.label, { exact: true }),
      ).toBeVisible();
      await expect
        .poll(() => counts(page))
        .toEqual({ asks: revision + 1, open: 1, peak: 1 });
    }
  } finally {
    await page.evaluate((handle) => window.clearInterval(handle), clock);
  }
});

test("@chromium @nightly-webkit ADE-944 a refused plan read retries with the previous answer on screen", async ({
  page,
}) => {
  const plan = await open(page);
  await answer(page);
  const edit = plan.getByRole("button", { name: "Set up account plan" });
  await expect(edit).toBeVisible();
  await page.evaluate(() => window.ADE_PLAN_READ_PROBE.event("account", 1));
  await expect.poll(() => counts(page)).toMatchObject({ asks: 2, open: 1 });
  await answer(page, "store_unavailable");
  await expect(edit).toBeVisible();
  await expect
    .poll(() => counts(page), {
      message: "a refusal schedules another read without a click",
    })
    .toMatchObject({ asks: 3, open: 1 });
  await expect(plan.getByRole("alert")).toHaveCount(0);
});

test("@chromium @nightly-webkit ADE-944 a core refusal without localized words leaves a safe window trace", async ({
  page,
}) => {
  const plan = await open(page);
  await answer(page, "response_too_large");
  await expect
    .poll(() => page.evaluate(() => window.ADE_PLAN_READ_PROBE.log), {
      message: "record a single safe line for the refusal",
    })
    .toEqual([
      {
        operation: "account.plan.get",
        kind: "untranslated_core_error",
        pending: 1,
      },
    ]);
  await expect(plan.getByRole("alert")).toHaveText(
    "The account plan is too large for the core to send.",
  );
});

test("@chromium @nightly-webkit ADE-944 a refused changed draft clears the previous preview", async ({
  page,
}) => {
  const plan = await open(page, "preview");
  await answer(page);
  await plan.getByRole("button", { name: "Edit plan" }).click();
  const switchAccounts = plan.getByRole("checkbox", {
    name: "Switch when the project limit or account limit is reached",
  });
  await switchAccounts.check();
  const drafts = () =>
    page.evaluate(() => window.ADE_PLAN_READ_PROBE.previewDrafts);
  await expect.poll(drafts).toContain(true);
  await plan.locator(".account-plan-preview summary").click();
  const preview = plan.locator(".account-plan-status");
  const previous = preview.getByText("Current", { exact: true });
  await expect(previous).toBeVisible();
  await page.evaluate(() => window.ADE_PLAN_READ_PROBE.refuseNextPreview());
  await switchAccounts.uncheck();
  await expect.poll(drafts).toContain(false);
  await expect(
    previous,
    "a refused edit must clear the earlier draft's preview",
  ).toHaveCount(0);
  await expect(preview.getByRole("alert")).toHaveText(
    "The account plan is too large for the core to send.",
  );
});

test("@chromium @nightly-webkit ADE-944 a first preview window error keeps checking and retries", async ({
  page,
}) => {
  const plan = await open(page, "preview");
  await page.evaluate(() => {
    const stringify = JSON.stringify;
    JSON.stringify = new Proxy(stringify, {
      apply(target, receiver, args) {
        const [value] = args;
        if (value?.t === "req" && value.op === "account.plan.preview") {
          JSON.stringify = stringify;
          throw new Error("IPC request exceeds the negotiated limit");
        }
        return Reflect.apply(target, receiver, args);
      },
    });
  });
  await answer(page);
  await plan.getByRole("button", { name: "Edit plan" }).click();
  await plan.locator(".account-plan-preview summary").click();
  const preview = plan.locator(".account-plan-status");
  await expect
    .poll(() => page.evaluate(() => window.ADE_PLAN_READ_PROBE.log))
    .toContainEqual(
      expect.objectContaining({
        operation: "account.plan.preview",
        kind: "request_frame",
      }),
    );
  await expect(
    preview.getByRole("status"),
    "an unanswered preview still shows progress",
  ).toHaveText("Checking account eligibility…");
  await expect(preview.getByText("Current", { exact: true })).toBeVisible();
  await expect(preview.getByRole("alert")).toHaveCount(0);
});

test("@chromium @nightly-webkit ADE-944 a permanent plan refusal waits for manual reload", async ({
  page,
}) => {
  await page.clock.install();
  const plan = await open(page);
  await page.evaluate(() =>
    window.ADE_PLAN_READ_PROBE.answer("response_too_large", undefined, false),
  );
  await expect(plan.getByRole("alert")).toHaveText(
    "The account plan is too large for the core to send.",
  );
  await page.clock.runFor(2_000);
  expect(
    await counts(page),
    "a permanent refusal must not retry on its timer",
  ).toMatchObject({
    asks: 1,
    open: 0,
  });
  await plan.getByRole("button", { name: "Reload plan" }).click();
  await expect.poll(() => counts(page)).toMatchObject({ asks: 2, open: 1 });
  await answer(page);
  await expect(
    plan.getByRole("button", { name: "Set up account plan" }),
  ).toBeVisible();
});

test("@chromium @nightly-webkit ADE-945 a running team's empty plan cannot be saved", async ({
  page,
}) => {
  const plan = await open(page);
  await answer(page);
  await plan.getByRole("button", { name: "Set up account plan" }).click();
  await expect(
    plan.getByRole("button", { name: "Save", exact: true }),
    "saving an empty plan would remove the running agent's account",
  ).toBeDisabled();
  await expect(
    plan.getByText("Add an account to save the plan."),
  ).toBeVisible();
  await expect(
    plan.getByText("No eligible account", { exact: false }),
  ).toHaveCount(0);
});

const noAccount =
  "This project's agents have no available account. Add one for them to work on.";

test("@chromium @nightly-webkit ADE-945 a previously empty plan can be filled and saved", async ({
  page,
}) => {
  const plan = await open(page, "empty");
  await answer(page);
  await expect(plan.getByText(noAccount)).toBeVisible();
  await plan
    .getByRole("button", { name: "Add an account", exact: true })
    .click();
  await expect(
    plan
      .getByRole("region", { name: "Primary accounts" })
      .getByRole("combobox", { name: "Account", exact: true }),
  ).toHaveAttribute("aria-expanded", "true");
  await page.keyboard.press("Escape");
  await plan.getByRole("button", { name: "Cancel", exact: true }).click();
  await plan.getByRole("button", { name: "Edit plan" }).click();
  const primary = plan.getByRole("region", { name: "Primary accounts" });
  await primary.getByRole("combobox", { name: "Account", exact: true }).click();
  await page.getByRole("option", { name: /Claude, основной/ }).click();
  await primary
    .getByRole("button", { name: "Add account", exact: true })
    .click();
  await plan.getByRole("button", { name: "Save", exact: true }).click();
  await expect(plan.getByRole("button", { name: "Edit plan" })).toBeVisible();
  await expect(
    plan.getByText("Claude, основной", { exact: true }),
  ).toBeVisible();
  await expect(plan.getByText(noAccount)).toHaveCount(0);
});

test("@chromium @nightly-webkit ADE-945 removed entries leave the project without an account", async ({
  page,
}) => {
  const plan = await open(page, "removed");
  await answer(page);
  await expect(plan.getByText(noAccount)).toBeVisible();
  await expect(
    plan.getByText("Account removed", { exact: true }).first(),
  ).toBeVisible();
});

async function openRemoval(page: Page, scenario: PlanScenario) {
  await fixture(page, scenario);
  return removalQuestion(page);
}

async function removalQuestion(page: Page) {
  await page.goto("/?section=settings&settings=accounts");
  const label = accounts[0]!.label;
  await page.getByRole("button", { name: `Actions: ${label}` }).click();
  await page
    .getByRole("button", { name: `Remove from adehq: ${label}` })
    .click();
  return page.getByRole("group", { name: `Remove from adehq: ${label}` });
}

test("@chromium @nightly-webkit ADE-945 removing one project's last account names it before removal", async ({
  page,
}) => {
  const confirmation = await openRemoval(page, "one");
  await expect(
    confirmation.getByText(
      `Agents of ${teamProject.name} will have no account.`,
    ),
  ).toBeVisible();
  await expect(
    confirmation.getByText(/You can add the account again\./),
  ).toBeVisible();
  const warning = await confirmation
    .getByText(/will have no account/)
    .boundingBox();
  const remove = await confirmation
    .getByRole("button", { name: "Yes, remove" })
    .boundingBox();
  expect(warning && remove && warning.y + warning.height <= remove.y).toBe(
    true,
  );
  await confirmation.getByRole("button", { name: "Yes, remove" }).click();
  await expect(
    page.getByRole("button", { name: `Actions: ${accounts[0]!.label}` }),
  ).toHaveCount(0);
});

test("@chromium @nightly-webkit ADE-945 the removal question shows at most three affected names", async ({
  page,
}) => {
  const confirmation = await openRemoval(page, "several");
  await expect(
    confirmation.getByText(
      "These projects will have no account for their agents:",
    ),
  ).toBeVisible();
  await expect(confirmation.getByRole("listitem")).toHaveCount(3);
  await expect(confirmation.getByText("and 1 more")).toBeVisible();
});

test("@chromium @nightly-webkit ADE-945 a paused alternative is still an account in the plan", async ({
  page,
}) => {
  const plan = await open(page, "none");
  await answer(page);
  await expect(plan.getByRole("button", { name: "Edit plan" })).toBeVisible();
  await expect(plan.getByText(noAccount)).toHaveCount(0);
  const removal = await removalQuestion(page);
  await expect(
    removal.getByRole("button", { name: "Yes, remove" }),
  ).toBeEnabled();
  await expect(removal.getByText(/no account/i)).toHaveCount(0);
});

test("@chromium @nightly-webkit ADE-945 a failed impact read leaves confirmation available", async ({
  page,
}) => {
  const confirmation = await openRemoval(page, "failed");
  await expect(
    confirmation.getByText(
      "Could not check all projects that use this account.",
    ),
  ).toBeVisible();
  await expect(
    confirmation.getByRole("button", { name: "Yes, remove" }),
  ).toBeEnabled();
});

test("@chromium @nightly-webkit ADE-945 a silent impact read gives up and enables removal", async ({
  page,
}) => {
  const confirmation = await openRemoval(page, "silent");
  const submit = confirmation.getByRole("button", {
    name: "Yes, remove",
    includeHidden: true,
  });
  await expect(submit).toBeDisabled();
  await expect(submit).toBeHidden();
  await expect(
    confirmation.getByText("Checking which projects use this account…"),
  ).toBeVisible();
  await expect(
    confirmation.getByText(
      "Could not check all projects that use this account.",
    ),
  ).toBeVisible({ timeout: 6_000 });
  await expect(submit).toBeEnabled();
  await expect(submit).toBeVisible();
});

test("@chromium @nightly-webkit ADE-945 a draft with only a removed account cannot be saved", async ({
  page,
}) => {
  const plan = await open(page, "mixed");
  // The desktop actions fit next to each row at this width.
  await page.setViewportSize({ width: 1440, height: 900 });
  await answer(page);
  await plan.getByRole("button", { name: "Edit plan", exact: true }).click();
  const live = plan
    .getByRole("region", { name: "Primary accounts" })
    .getByRole("listitem")
    .filter({ hasText: accounts[1]!.label });
  await live.getByRole("button", { name: "Remove", exact: true }).click();
  await expect(
    plan.getByRole("button", { name: "Save", exact: true }),
  ).toBeDisabled();
  await expect(
    plan.getByText("Add an account to save the plan."),
  ).toBeVisible();
});

test("@chromium @nightly-webkit ADE-945 a project that inherited removed accounts offers a way to add one", async ({
  page,
}) => {
  const plan = await open(page, "inherited");
  await answer(page);
  await expect(plan.getByText(noAccount)).toBeVisible();
  await expect(plan.locator(".accounts-warning")).toContainText(noAccount);
  await plan
    .getByRole("button", { name: "Add an account", exact: true })
    .click();
  await expect(
    plan
      .getByRole("region", { name: "Primary accounts" })
      .getByRole("combobox", { name: "Account", exact: true }),
  ).toHaveAttribute("aria-expanded", "true");
});

test("@chromium @nightly-webkit ADE-945 a reopened removal check can answer while the old one is silent", async ({
  page,
}) => {
  const question = await openRemoval(page, "silent");
  await expect(
    question.getByText("Could not check all projects that use this account."),
  ).toBeVisible({ timeout: 6_000 });
  await question.getByRole("button", { name: "Cancel", exact: true }).click();
  await page.evaluate(() => window.ADE_PLAN_READ_PROBE.answerRemovalChecks());
  await page
    .getByRole("button", { name: `Actions: ${accounts[0]!.label}` })
    .click();
  await page
    .getByRole("button", { name: `Remove from adehq: ${accounts[0]!.label}` })
    .click();
  await expect(
    question.getByText(`Agents of ${teamProject.name} will have no account.`),
  ).toBeVisible({ timeout: 3_000 });
});
test("@webkit ADE-944 final account plan frames", async ({ browser }, info) => {
  test.setTimeout(150_000);
  for (const language of ["en", "ru"] as const) {
    for (const width of [800, 390, 1024, 1200, 1440]) {
      for (const state of ["retry", "refusal"] as const) {
        const page = await browser.newPage();
        try {
          const plan = await open(page, undefined, language, width);
          const edit = plan.getByRole("button", {
            name:
              language === "ru"
                ? "Настроить план аккаунтов"
                : "Set up account plan",
          });
          if (state === "retry") {
            await answer(page);
            await expect(edit).toBeVisible();
            await page.evaluate(() =>
              window.ADE_PLAN_READ_PROBE.event("account", 1),
            );
            await expect
              .poll(() => counts(page))
              .toMatchObject({ asks: 2, open: 1 });
            await answer(page, "store_unavailable");
            await expect
              .poll(() => counts(page))
              .toMatchObject({ asks: 3, open: 1 });
            await expect(edit).toBeVisible();
            await expect(plan.getByRole("alert")).toHaveCount(0);
            await expect(plan.getByRole("status")).toContainText(
              language === "ru" ? "Повторяем загрузку" : "Trying to read",
            );
          } else {
            await page.evaluate(() =>
              window.ADE_PLAN_READ_PROBE.answer(
                "response_too_large",
                undefined,
                false,
              ),
            );
            await expect(plan.getByRole("alert")).toContainText(
              language === "ru"
                ? "План аккаунтов слишком большой"
                : "The account plan is too large",
            );
            await expect(
              plan.getByRole("button", {
                name:
                  language === "ru" ? "Загрузить план заново" : "Reload plan",
              }),
            ).toBeVisible();
            await expect(plan.getByRole("status")).toHaveCount(0);
          }
          await plan.evaluate((element) =>
            element.scrollIntoView({ block: "center" }),
          );
          await page.evaluate(() => document.fonts.ready);
          const overflow = await plan.evaluate(
            (element) => element.scrollWidth - element.clientWidth,
          );
          expect(
            overflow,
            `${language} ${width} ${state} horizontal overflow`,
          ).toBeLessThanOrEqual(1);
          await shot(page, {
            animations: "disabled",
            path: info.outputPath(`${language}-${width}-${state}.png`),
          });
        } finally {
          await page.close();
        }
      }
    }
  }
});
