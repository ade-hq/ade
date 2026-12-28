import { expect, test, type Page } from "@playwright/test";
import { writeFile } from "node:fs/promises";
import { en } from "../src/i18n/en";
import { ru } from "../src/i18n/ru";
import type { Args, ClientFrame, Result } from "../src/ipc/wire";
import type {
  Common_Account,
  Common_AccountPlan,
  Common_AdapterRole,
  Common_Project,
  Common_Terminal,
  Events_account_updated,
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
type Read = Result<"account.plan.get">;
type Preview = Result<"account.plan.preview">;

const catalogs = { en, ru };
const baseAccount = accounts[0];
if (!baseAccount) throw new Error("Account fixture is missing");
function fixtureAccount(label: string, index: number): Common_Account {
  return {
    ...baseAccount!,
    id: `01a254bc-f780-7004-8004-5eed0000001${index}`,
    label,
    client: index === 0 ? "claude_code" : "codex",
    sign_in: {
      ...baseAccount!.sign_in,
      method: index === 0 ? "claude.ai" : "chatgpt",
    },
  };
}
const claude = fixtureAccount("Claude Code 1", 0);
const active = fixtureAccount("Codex 1", 1);
const next = fixtureAccount("Codex 2", 2);
const overflow: Common_Account = {
  ...fixtureAccount("Codex 3", 3),
  overage: "none",
};
const extra = fixtureAccount("Codex 4", 4);

const plan: Common_AccountPlan = {
  auto_move: true,
  allowed: [claude, active, next].map((row) => ({
    account_id: row.id,
    client: row.client,
    spend_cap: null,
    limit_share_percent: 30,
    five_hour_share_percent: null,
  })),
  overflow: [
    {
      account_id: overflow.id,
      client: overflow.client,
      maximum: { window: "seven_day", max_percent: 80 },
    },
  ],
};

type Setup = FixtureBuild & {
  language: Language;
  project: Common_Project;
  accounts: Common_Account[];
  roles: Common_AdapterRole[];
  terminal: Common_Terminal;
  initial: Read;
  preview: Preview;
  /** The same role while the saved list has no account of the first preview. */
  previewWithoutNext: Preview;
  /** A tab of the second role, which runs no more. */
  otherTerminal?: Common_Terminal;
  heldUntil?: string;
  collide: boolean;
  holdEditedPreview?: boolean;
  reviewerSignedOutAccount?: string;
};

function bridge(setup: Setup) {
  localStorage.setItem("ade.ui.language.v1", setup.language);
  const at = new Date().toISOString();
  const epoch = "01a254bc-f780-7008-8006-5eed00000001";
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
  let plan = setup.initial;
  let template: Read = {
    revision: 0,
    mode: "template",
    plan: null,
    roles: [],
    limits: [],
  };
  const tabs = setup.otherTerminal
    ? [setup.terminal, setup.otherTerminal]
    : [setup.terminal];
  let collide = setup.collide;
  const callbacks = new Map<number, (message: unknown) => void>();
  let channel: ((message: unknown) => void) | undefined;
  let index = 0;
  let eventSequence = 1;
  const encoder = new TextEncoder();
  const decoder = new TextDecoder();

  function send(frame: object) {
    const bytes = encoder.encode(JSON.stringify(frame));
    const message = new Uint8Array(bytes.length + 1);
    message.set(bytes, 1);
    channel?.({ index: index++, message });
  }

  if (setup.holdEditedPreview) {
    document.addEventListener(
      "update-preview-account",
      () => {
        // The last fixture account is outside the plan, so its label does not
        // change the text or layout of the preview being measured.
        const accountIndex = setup.accounts.length - 1;
        const account = {
          ...setup.accounts[accountIndex]!,
          label: "Codex 4 updated",
        };
        setup.accounts[accountIndex] = account;
        send({
          t: "evt",
          sub: 1,
          ev: ++eventSequence,
          name: "account.updated",
          data: { account },
        } satisfies Events_account_updated);
      },
      { once: true },
    );
  }

  function answer(frame: Extract<ClientFrame, { t: "req" }>) {
    const { id, op } = frame;
    const result = (value: object) =>
      send({ t: "res", id, ev: eventSequence, ok: true, result: value });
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
            terminals: tabs,
            worktrees: [],
            roles: setup.roles,
          },
        });
      case "project.list":
        return result({ root: "/projects", projects: [setup.project] });
      case "account.list":
        return result({ accounts: setup.accounts });
      case "terminal.list":
        return result({ terminals: tabs });
      case "role.list":
        return result({ roles: setup.roles });
      case "account.detect":
        return result({ clients: [], candidates: [] });
      case "pick.hold.list":
        return result({
          holds: setup.heldUntil
            ? [
                {
                  hold_id: epoch,
                  account_id: setup.preview.outcome!.from_account_id!,
                  issuer: { kind: "owner" },
                  why: "Fixture",
                  issued_at: at,
                  until: setup.heldUntil,
                },
              ]
            : [],
        });
      case "account.project.get":
        return result({
          settings: {
            project_id: setup.project.id,
            allowed: [],
            auto_move: true,
          },
        });
      case "account.plan.get":
        return result(
          (frame.args as Args<"account.plan.get">).project_id ? plan : template,
        );
      case "account.plan.preview": {
        const args = frame.args as Args<"account.plan.preview">;
        if (
          setup.holdEditedPreview &&
          args.plan?.allowed.some((row) => row.limit_share_percent === 35) &&
          setup.preview.next
        ) {
          const limits = setup.preview.limits.map((row) => ({
            ...row,
            gates: row.gates.map((gate) => ({
              ...gate,
              limit_percent: 35,
              gate: {
                ...gate.gate,
                state: eventSequence === 1 ? "unknown" : "at",
              },
            })),
          }));
          document.addEventListener(
            "release-edited-preview",
            () => result({ ...setup.preview, limits }),
            { once: true },
          );
          document.documentElement.dataset.editedPreview =
            eventSequence === 1 ? "held" : "held-after-account-update";
          return;
        }
        const listed = args.plan ?? plan.plan;
        return result(
          args.role_id === setup.roles[0]?.id
            ? !setup.preview.next ||
              listed?.allowed.some(
                (row) => row.account_id === setup.preview.next!.account_id,
              )
              ? setup.preview
              : setup.previewWithoutNext
            : {
                ...setup.preview,
                next: null,
                active: null,
                outcome: null,
                reason: setup.reviewerSignedOutAccount
                  ? "signed_out"
                  : "billing_unverified",
                skipped: setup.reviewerSignedOutAccount
                  ? [
                      {
                        account_id: setup.reviewerSignedOutAccount,
                        reason: "signed_out",
                      },
                    ]
                  : [],
              },
        );
      }
      case "account.plan.set": {
        const args = frame.args as Args<"account.plan.set">;
        const current = args.project_id ? plan : template;
        if (collide && args.project_id) {
          collide = false;
          plan = { ...plan, revision: plan.revision + 1 };
        }
        const stored = args.project_id ? plan : template;
        if (stored.revision !== args.revision)
          return send({
            t: "res",
            id,
            ev: 1,
            ok: false,
            error: {
              code: "conflict",
              message: "Conflict",
              retryable: true,
              admitted: false,
              details: {
                reason: "account_plan_changed",
                revision: stored.revision,
              },
            },
          });
        const saved = {
          ...current,
          revision: current.revision + 1,
          plan: args.plan,
        };
        if (args.project_id) plan = saved;
        else template = saved;
        return result(saved);
      }
      default:
        return result({});
    }
  }

  Object.assign(window, {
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
  path: string,
  options: {
    collide?: boolean;
    reviewerSignedOut?: boolean;
    holdEditedPreview?: boolean;
    /** The second role has a tab too, and nobody works in it. */
    reviewerTab?: boolean;
    /** The only other account of the plan is on hold until this moment. */
    heldUntil?: string;
    /** Claude was restored after Codex failed to begin work. */
    cutTurnReset?: string;
    antigravityRefusal?: "antigravity_adc" | "possible_overage";
    returnDelay?: Common_Terminal["account_return_delay"];
  } = {},
) {
  const source = terminals[0];
  const agent = source?.agent;
  if (!source || !agent) throw new Error("The role fixture has no agent");
  const terminal: Common_Terminal = {
    ...source,
    state: "running",
    generation: 2,
    title: "Worker 1",
    ...(options.returnDelay
      ? { account_return_delay: options.returnDelay }
      : {}),
    accounts: [
      { client: "codex", account_id: active.id, resolved_by: "explicit" },
    ],
    agent: {
      ...agent,
      client: "codex",
      model: "gpt-5.6",
      state: "waiting_input",
      session: {
        ...agent.session,
        client: "codex",
        verification: "verified",
        resumable: true,
      },
    },
  };
  const reset = options.cutTurnReset;
  if (reset && terminal.agent) {
    const refusal = options.antigravityRefusal;
    if (!refusal) terminal.cut_turn_reset_at = reset;
    terminal.accounts = [
      { client: "claude_code", account_id: claude.id, resolved_by: "explicit" },
    ];
    terminal.agent = {
      ...terminal.agent,
      client: "claude_code",
      model: "claude-opus-4-8",
      state: "at_limit",
      session: { ...terminal.agent.session, client: "claude_code" },
      limit: { kind: "usage_limit", resets_at: reset, source: "forwarder" },
    };
    terminal.account_move_blocked = {
      block_id: "01a254bc-f780-7004-8004-5eed00000075",
      terminal_id: terminal.id,
      role_id: terminal.agent.role_id,
      client: "claude_code",
      from_account_id: claude.id,
      evidence: {
        signal: refusal
          ? "claude_cut_turn_handover"
          : "claude_cut_turn_codex_failed",
        detail: "The limit cut the turn",
        reading: null,
      },
      skipped: refusal
        ? [
            {
              account_id: "01a254bc-f780-7004-8004-5eed00000076",
              reason: "unavailable",
              explanation: { reason: refusal },
            },
          ]
        : [{ account_id: active.id, reason: "successor_did_not_start" }],
      created_at: reset,
    };
  }
  const worker = roles.find((role) => role.id === agent.role_id);
  const reviewer = roles.find(
    (role) => role.project_id === teamProject.id && role.id !== agent.role_id,
  );
  if (!worker || !reviewer) throw new Error("Role fixtures are missing");
  const team = [
    { ...worker, title: "Worker 1" },
    { ...reviewer, title: "Reviewer 1" },
  ];
  const reviewerAgent = {
    ...terminal.agent!,
    role_id: reviewer.id,
    state: "ended" as const,
  };
  const current = reset ? claude : active;
  const currentAccount = { account_id: current.id, client: current.client };
  const observed: Read["limits"] = reset
    ? []
    : [
        {
          account_id: active.id,
          gates: [
            {
              kind: "project_share",
              limit_percent: 30,
              gate: {
                state: "under",
                percent: 24,
                window: "seven_day",
                resets_at: null,
              },
              vendor_percent: 61,
            },
          ],
        },
      ];
  await addCoreBridge<Setup>(page, bridge, {
    language,
    project: teamProject,
    terminal,
    roles: team,
    accounts: [
      options.reviewerSignedOut
        ? { ...claude, sign_in: { ...claude.sign_in, state: "signed_out" } }
        : claude,
      {
        ...active,
        limits: {
          read_at: new Date().toISOString(),
          source: "codex_app_server",
          verdict: "room",
          windows: [
            {
              name: "five_hour",
              used_percent: 10,
              resets_at: null,
              window_minutes: 300,
              reached: false,
            },
          ],
        },
      },
      next,
      overflow,
      extra,
    ],
    ...(options.reviewerTab
      ? {
          otherTerminal: {
            ...terminal,
            id: reviewerTerminal,
            title: "Reviewer 1",
            state: "exited",
            agent: reviewerAgent,
          },
        }
      : {}),
    heldUntil: options.heldUntil,
    collide: options.collide ?? false,
    holdEditedPreview: options.holdEditedPreview,
    reviewerSignedOutAccount: options.reviewerSignedOut ? claude.id : undefined,
    initial: {
      revision: 1,
      mode: "managed",
      plan,
      roles: team.map(({ id, title }) => ({ id, title })),
      limits: observed,
    },
    previewWithoutNext: {
      active: currentAccount,
      next: reset
        ? null
        : {
            account_id: claude.id,
            client: claude.client,
            model: "claude-opus-4-8",
            transition: "handover",
          },
      reason: null,
      retry_at: null,
      limits: observed,
      auto_move: true,
      skipped: [],
      outcome: null,
    },
    preview: {
      active: currentAccount,
      next:
        reset || options.heldUntil
          ? null
          : {
              account_id: next.id,
              client: next.client,
              model: "gpt-5.6",
              transition: "resume",
            },
      reason: options.heldUntil ? "account_held" : null,
      retry_at: options.heldUntil ?? null,
      limits: observed,
      auto_move: true,
      skipped: [],
      outcome: reset
        ? null
        : {
            id: "01a254bc-f780-7004-8004-5eed00000040",
            from_account_id: next.id,
            to_account_id: active.id,
            transition: "resume",
            done: true,
            share_percent: 30,
            failure: null,
          },
    },
  });
  await page.goto(path);
}

const projectSettings = `/?project=${teamProject.id}&tab=settings`;
const reviewerTerminal = "01a254bc-f780-7002-8002-5eed00000088";
const agentTab = (terminal: string) =>
  `/?project=${teamProject.id}&tab=terminals&terminal=${terminal}`;

for (const language of ["en", "ru"] as const) {
  test(`@webkit the spare-account line appears after the return has waited 30 minutes (${language})`, async ({
    page,
  }, info) => {
    const showAt = new Date("2026-12-27T10:30:00.000Z");
    await page.clock.install({ time: new Date(showAt.valueOf() - 60_000) });
    await open(page, language, agentTab(workerTerminal), {
      returnDelay: {
        account_id: next.id,
        show_at: showAt.toISOString(),
        reason: { kind: "no_reading" },
      },
    });
    const expected =
      language === "ru"
        ? `Агент пока на запасном аккаунте: свежих данных о свободном лимите на «${next.label}» ещё нет.`
        : `Still on the spare account: no fresh reading of free limit on “${next.label}” yet.`;
    const switched = catalogs[language].accounts.plan.switched(
      active.label,
      next.label,
    );
    const line = page.locator(".role-tab-notice").filter({ hasText: expected });
    await expect(page.locator(".account-plan-status:visible")).toBeVisible();
    await expect(
      page.locator(".role-tab-header").getByText(switched, { exact: true }),
    ).toBeVisible();
    await expect(line).toHaveCount(0);
    await page.clock.fastForward(60_001);
    await expect(line).toBeVisible();
    for (const [width, height] of [
      [390, 844],
      [1024, 768],
      [1200, 800],
      [1440, 960],
    ] as const) {
      await page.setViewportSize({ width, height });
      await line.scrollIntoViewIfNeeded();
      await page.evaluate(() => document.fonts.ready.then(() => undefined));
      expect(
        await page.evaluate(() => document.documentElement.scrollWidth),
      ).toBeLessThanOrEqual(width);
      await shot(page, {
        path: info.outputPath(`ade-1062-return-${language}-${width}.png`),
        animations: "disabled",
      });
    }
  });
}

const rowOf = (page: Page, id: string) =>
  page.locator(`.account-plan li[data-account="${id}"]`);
const tickOf = (page: Page, account: Common_Account) =>
  rowOf(page, account.id).getByRole("checkbox", {
    name: account.label,
    exact: true,
  });
/** Back to a place in the same window, so that the saved list stays. */
async function goInside(page: Page, path: string) {
  await page.evaluate((to) => {
    history.pushState(null, "", to);
    window.dispatchEvent(new PopStateEvent("popstate"));
  }, path);
}

test("@webkit the account plan names the program that can resume the session", async ({
  page,
}) => {
  await page.setViewportSize({ width: 1440, height: 960 });
  await open(page, "en", agentTab(workerTerminal));
  const status = page.locator(".account-plan-status:visible");
  await expect(status).toContainText(
    "The session continues if Codex verifies the move",
  );
  await expect(
    page.getByRole("heading", {
      name: teamProject.name,
      level: 2,
      exact: true,
    }),
  ).toBeVisible();
  await expect(
    page.getByText("Could not load projects.", { exact: true }),
  ).toHaveCount(0);
  // Without that account the next one is of another program, and the tab says so.
  await goInside(page, projectSettings);
  await tickOf(page, next).uncheck();
  await page
    .locator(".account-plan")
    .getByRole("button", { name: en.accounts.choice.save, exact: true })
    .click();
  await expect(page.locator(".account-plan")).toContainText(
    en.accounts.choice.saved,
  );
  await goInside(page, agentTab(workerTerminal));
  await expect(status).toContainText(en.accounts.plan.handover);
  await expect(status).not.toContainText(
    "The session continues if Codex verifies the move",
  );
});

for (const language of ["ru", "en"] as const) {
  const text = catalogs[language].accounts.plan;
  const words = catalogs[language].accounts.choice;
  for (const width of [390, 1024, 1200, 1440]) {
    test(`Account plan editor and template, ${language} ${width}`, async ({
      page,
    }, info) => {
      await page.setViewportSize({ width, height: width === 390 ? 844 : 960 });
      await open(page, language, projectSettings);
      const editor = page.locator(".account-plan");
      const account = (id: string) => rowOf(page, id);
      await expect(
        editor.getByRole("heading", { name: words.title, exact: true }),
      ).toBeVisible();
      for (const row of [claude, active, next, overflow])
        await expect(tickOf(page, row)).toBeChecked();
      await expect(tickOf(page, extra)).not.toBeChecked();
      await expect(account(overflow.id)).toContainText(words.spare);
      await expect(account(overflow.id)).toContainText(
        words.spareIs(80, text.weekWindow.toLowerCase()),
      );
      await expect(account(active.id)).toContainText(
        words.limitIs(30, text.weekWindow.toLowerCase()),
      );
      await account(active.id)
        .getByRole("button", { name: `${words.setLimit} · Codex 1` })
        .click();
      const week = account(active.id).getByRole("spinbutton", {
        name: words.limitWeek,
      });
      await expect(week).toBeFocused();
      await expect(week).toHaveValue("30");
      await week.fill("");
      await expect(account(active.id)).not.toContainText(
        words.limitIs(30, text.weekWindow.toLowerCase()),
      );
      await week.fill("40");
      const save = editor.getByRole("button", {
        name: words.save,
        exact: true,
      });
      await expect(save).toBeEnabled();
      await expect(save).toBeInViewport({ ratio: 1 });

      if (width >= 1024) await expect(page.locator("#projects")).toBeVisible();
      if (width >= 1200) await expect(page.locator(".sections")).toBeVisible();
      await editor
        .locator("h4")
        .evaluate((element) => element.scrollIntoView({ block: "start" }));
      await page.evaluate(() => document.fonts.ready);
      expect(
        await page.evaluate(() => document.documentElement.scrollWidth),
      ).toBe(width);
      const capture = (name: string) =>
        shot(page, {
          path: info.outputPath(
            `${info.project.name}-account-plan-${name}-${language}-${width}.png`,
          ),
          animations: "disabled",
          fullPage: width === 390,
        });
      await expect(editor.locator("select")).toHaveCount(0);
      await capture("project");
      if (width === 1024) {
        await page.locator(".topbar-menu").click();
        await expect(page.locator("dialog.drawer[open]")).toBeVisible();
        await capture("project-rail");
        await page.keyboard.press("Escape");
      }
      await save.click();
      await expect(editor.getByRole("status")).toHaveText(words.saved);
      await expect(save).toHaveCount(0);
      await expect(account(active.id)).toContainText(
        words.limitIs(40, text.weekWindow.toLowerCase()),
      );
      await capture("saved");
      await page.goto("/?section=settings&settings=accounts");
      await expect(
        editor.getByRole("heading", { name: words.template }),
      ).toBeVisible();
      await tickOf(page, active).check();
      await save.click();
      await expect(editor.getByRole("status")).toHaveText(words.saved);
      await expect(tickOf(page, active)).toBeChecked();
      await expect(tickOf(page, next)).not.toBeChecked();
      await editor
        .locator("h4")
        .evaluate((element) => element.scrollIntoView({ block: "start" }));
      await capture("template");
      if (width === 1024) {
        await page.locator(".topbar-menu").click();
        await expect(page.locator("dialog.drawer[open]")).toBeVisible();
        await capture("template-rail");
      }
    });
  }
}

for (const language of ["ru", "en"] as const) {
  const text = catalogs[language];
  for (const width of [390, 1440]) {
    test(`The plan names the hold that keeps the next account out, ${language} ${width}`, async ({
      page,
    }, info) => {
      await page.setViewportSize({ width, height: width === 390 ? 844 : 960 });
      await open(page, language, projectSettings, {
        heldUntil: new Date(Date.now() + 3_600_000).toISOString(),
      });
      const blocked = rowOf(page, next.id)
        .locator("p")
        .filter({
          has: page.getByRole("link", {
            name: text.core.pickPolicy.lift,
            exact: true,
          }),
        });
      await expect(blocked).toContainText(
        language === "ru" ? /На паузе до .*\d/ : /On hold until .*\d/,
      );
      await expect(
        blocked.getByRole("link", {
          name: text.core.pickPolicy.lift,
          exact: true,
        }),
      ).toHaveAttribute("href", /settings=pick_policy/);
      await blocked.scrollIntoViewIfNeeded();
      await page.evaluate(() => document.fonts.ready.then(() => undefined));
      expect(
        await page.evaluate(() => document.documentElement.scrollWidth),
      ).toBeLessThanOrEqual(width);
      await shot(page, {
        path: info.outputPath(`ade-489-plan-${language}-${width}.png`),
        animations: "disabled",
      });
    });
  }
}

test("An edited share keeps the previous preview rows in place until the reply", async ({
  page,
}) => {
  const words = en.accounts.choice;
  await page.setViewportSize({ width: 1440, height: 960 });
  await open(page, "en", projectSettings, { holdEditedPreview: true });
  const row = rowOf(page, active.id);
  await row
    .getByRole("button", { name: `${words.setLimit} · Codex 1` })
    .click();
  const week = row.getByRole("spinbutton", { name: words.limitWeek });
  // This edit is answered at once; the case is about the one after it.
  await tickOf(page, extra).check();
  const rows = page.locator(".account-plan li[data-account] > p");
  const limit = row.locator("p", { hasText: /Project limit/ }).first();
  await expect(limit).toHaveText("Project limit: 30% (week)");
  await page.evaluate(() => document.fonts.ready);
  const readRows = () =>
    rows.evaluateAll((elements) =>
      elements.map((element) => ({
        text: element.textContent,
        top:
          element.getBoundingClientRect().top -
          element.closest(".account-plan")!.getBoundingClientRect().top,
      })),
    );
  const placed = async () => (await readRows()).map(({ top }) => top);
  await week.fill("36");
  await expect(limit).toHaveText("Project limit: 36% (week)");
  const previous = await placed();

  await week.fill("35");
  await expect(page.locator("html")).toHaveAttribute(
    "data-edited-preview",
    "held",
  );
  await expect(limit).toHaveText("Project limit: 35% (week)");
  expect(await placed()).toEqual(previous);

  await page.evaluate(() => {
    document.dispatchEvent(new Event("update-preview-account"));
  });
  await expect(rowOf(page, extra.id)).toContainText("Codex 4 updated");
  // The page asks again only after this answer, which is out of date by now.
  await page.evaluate(() => {
    document.dispatchEvent(new Event("release-edited-preview"));
  });
  await expect(page.locator("html")).toHaveAttribute(
    "data-edited-preview",
    "held-after-account-update",
  );
  expect(await placed()).toEqual(previous);
  await expect(row).not.toContainText(en.accounts.gate.shareUnknown(35));

  await page.evaluate(() => {
    document.dispatchEvent(new Event("release-edited-preview"));
  });
  await expect(limit).toHaveText(en.accounts.gate.shareReached(35, null));
  expect(await placed()).toEqual(previous);
});

function observePrimaryDrag(page: Page) {
  return page.evaluateHandle(
    ({ fixtureIds, source, target }) => {
      const selector = "#project-account-plan ul.account-choice-list";
      const list = () => document.querySelector(selector);
      const identities = new WeakMap<Element, number>();
      const statuses = new WeakMap<
        Element,
        { text: string; revision: number }
      >();
      let nextIdentity = 0;
      function identity(element: Element | null) {
        if (!element) return null;
        const id = identities.get(element) ?? ++nextIdentity;
        identities.set(element, id);
        return id;
      }
      function account(row: Element | null) {
        const id = row?.getAttribute("data-account");
        return id && fixtureIds.includes(id) ? id : null;
      }
      function statusRevision(status: Element | null) {
        if (!status) return null;
        const text = status.textContent ?? "";
        const previous = statuses.get(status);
        if (previous?.text === text) return previous.revision;
        const revision = ++nextIdentity;
        statuses.set(status, { text, revision });
        return revision;
      }
      const grip = (row: Element | null) =>
        row?.querySelector(".account-plan-grip") ?? null;
      function rendered() {
        const element = list();
        return {
          list: identity(element),
          rows: Array.from(element?.children ?? [], (row) => {
            return {
              account: account(row),
              row: identity(row),
              grip: identity(grip(row)),
              chosen:
                row.querySelector<HTMLInputElement>("input[type=checkbox]")
                  ?.checked ?? null,
              statusRevision: statusRevision(
                row.querySelector(":scope > p.muted"),
              ),
            };
          }),
        };
      }

      let sequence = 0;
      const stamp = () => ({ sequence: ++sequence, at: performance.now() });
      function retain<T>(records: T[], record: T, limit: number) {
        // Keep the first samples and the latest sample in each phase.
        if (records.length < limit) records.push(record);
        else records[limit - 1] = record;
      }
      function sample(event: MouseEvent, eventId: number) {
        const element = event.target instanceof Element ? event.target : null;
        const row =
          element?.closest("#project-account-plan li[data-account]") ?? null;
        const rowList = row?.parentElement ?? null;
        const primaryList = list();
        const order = Array.from(primaryList?.children ?? [], account);
        return {
          ...stamp(),
          eventId,
          xy: [event.clientX, event.clientY],
          target: identity(element),
          account: account(row),
          row: identity(row),
          grip: identity(grip(row)),
          rowList: identity(rowList),
          list: identity(primaryList),
          rowIndex:
            rowList && row ? Array.from(rowList.children).indexOf(row) : -1,
          sourceIndex: order.indexOf(source),
          targetIndex: order.indexOf(target),
          order,
          defaultPrevented: event.defaultPrevented,
          cancelable: event.cancelable,
        };
      }

      const initial = { ...stamp(), state: rendered() };
      let previous = JSON.stringify(initial.state);
      const changes: (typeof initial)[] = [];
      let changesSeen = 0;
      function recordChange() {
        const state = rendered();
        const key = JSON.stringify(state);
        if (key !== previous) {
          previous = key;
          changesSeen++;
          retain(changes, { ...stamp(), state }, 16);
        }
        return state;
      }
      const observer = new MutationObserver(recordChange);
      const listeners = new AbortController();
      const types = [
        "pointerdown",
        "pointercancel",
        "dragstart",
        "dragenter",
        "dragover",
        "dragleave",
        "drop",
        "dragend",
      ] as const;
      let nextEvent = 0;
      try {
        observer.observe(document.body, {
          subtree: true,
          childList: true,
          characterData: true,
          attributes: true,
          attributeFilter: ["aria-label", "data-account", "draggable"],
        });
        const phases = types.map((type) => {
          const eventIds = new WeakMap<Event, number>();
          let paired = 0;
          const read = [true, false].map((capture) => {
            const records: ReturnType<typeof sample>[] = [];
            let seen = 0;
            window.addEventListener(
              type,
              (event) => {
                seen++;
                let id = eventIds.get(event);
                if (capture || id === undefined) {
                  id = ++nextEvent;
                  if (capture) eventIds.set(event, id);
                } else {
                  paired++;
                }
                retain(records, sample(event, id), 8);
              },
              { capture, passive: true, signal: listeners.signal },
            );
            return () => ({
              phase: capture ? "capture" : "bubble",
              seen,
              lost: seen - records.length,
              unmatched: seen - paired,
              records,
            });
          });
          return () => ({ type, phases: read.map((phase) => phase()) });
        });
        return (collect: boolean) => {
          try {
            if (!collect) return;
            let final: typeof initial | null = null;
            try {
              observer.takeRecords();
              const state = recordChange();
              final = { ...stamp(), state };
            } catch {
              // Retain the event records even if the final DOM snapshot fails.
            }
            return {
              collection: final ? "drained" : "partial",
              source,
              target,
              initial,
              events: phases.map((read) => read()),
              changes,
              changesLost: changesSeen - changes.length,
              final,
            };
          } finally {
            observer.disconnect();
            listeners.abort();
          }
        };
      } catch (error) {
        observer.disconnect();
        listeners.abort();
        throw error;
      }
    },
    {
      source: next.id,
      target: active.id,
      fixtureIds: [claude.id, active.id, next.id, overflow.id, extra.id],
    },
  );
}

test("Keyboard and drag reorder, addition, removal and revision conflict", async ({
  page,
}, testInfo) => {
  await page.setViewportSize({ width: 1440, height: 960 });
  await open(page, "en", projectSettings, { collide: true });
  const text = en.accounts.plan;
  const words = en.accounts.choice;
  const editor = page.locator(".account-plan");
  const primary = editor.locator("ul.account-choice-list");
  const row = (id: string) => rowOf(page, id);
  const trace = await observePrimaryDrag(page).catch(() => null);
  let failed = true;
  try {
    const menu = row(active.id).getByRole("button", {
      name: `${text.actions} · Codex 1`,
    });
    await menu.focus();
    await page.keyboard.press("Enter");
    const up = row(active.id).getByRole("button", {
      name: text.up,
      exact: true,
    });
    await up.focus();
    await page.keyboard.press("Enter");
    await expect(primary.locator("li").first()).toHaveAttribute(
      "data-account",
      active.id,
    );
    const dropTarget = row(active.id);
    await primary.evaluate((list) => list.scrollIntoView({ block: "center" }));
    await expect(row(next.id).locator(".account-plan-grip")).toBeInViewport({
      ratio: 1,
    });
    await expect(dropTarget).toBeInViewport({ ratio: 1 });
    await row(next.id).locator(".account-plan-grip").hover();
    await page.mouse.down();
    // The first move can start the drag. Move again to deliver dragover.
    await dropTarget.hover();
    await dropTarget.hover();
    await page.mouse.up();
    await expect(primary.locator("li").first()).toHaveAttribute(
      "data-account",
      next.id,
    );
    failed = false;
  } finally {
    const evidence = await trace
      ?.evaluate((stop, collect) => stop(collect), failed)
      .catch(() => null);
    await trace?.dispose().catch(() => {});
    if (failed) {
      try {
        await writeFile(
          testInfo.outputPath("ade-319-drag.json"),
          JSON.stringify(evidence ?? { collection: "unavailable" }),
        );
      } catch {
        // Keep the original gesture or assertion failure.
      }
    }
  }
  await tickOf(page, extra).check();
  await tickOf(page, claude).uncheck();
  await editor.getByRole("button", { name: words.save, exact: true }).click();
  await expect(editor.getByRole("alert")).toContainText(words.conflict);
  // The draft stays in sight until the person asks for the new choice.
  await expect(tickOf(page, extra)).toBeChecked();
  await expect(tickOf(page, claude)).not.toBeChecked();
  await editor.getByRole("button", { name: words.showNew }).click();
  await expect(tickOf(page, claude)).toBeChecked();
  await expect(tickOf(page, extra)).not.toBeChecked();
  await expect(primary.locator("li").first()).toHaveAttribute(
    "data-account",
    claude.id,
  );
});

// A mixed plan no longer promises that a cut turn always stays in Claude Code.
for (const [language, line] of [
  [
    "ru",
    "Если агент Claude Code упирается в лимит посреди работы, он остаётся в Claude Code и ждёт сброса лимита или свободного аккаунта Claude.",
  ],
  [
    "en",
    "If a Claude Code agent hits its account limit mid-task, it stays in Claude Code and waits for the reset or an available Claude account.",
  ],
] as const)
  for (const width of [390, 1440])
    test(`A mixed plan omits the temporary Claude-only sentence, ${language} ${width}`, async ({
      page,
    }, info) => {
      await page.setViewportSize({ width, height: width === 390 ? 844 : 960 });
      await open(page, language, projectSettings);
      const editor = page.locator(".account-plan");
      const said = editor.getByText(line, { exact: true });
      await expect(said).toHaveCount(0);
      await editor
        .locator("h4")
        .evaluate((element) => element.scrollIntoView({ block: "start" }));
      await page.evaluate(() => document.fonts.ready.then(() => undefined));
      await shot(page, {
        path: info.outputPath(`ade-744-plan-${language}-${width}.png`),
        animations: "disabled",
      });
      expect(
        await page.evaluate(() => document.documentElement.scrollWidth),
      ).toBeLessThanOrEqual(width);
      if (width !== 1440) return;
      await tickOf(page, claude).uncheck();
      await expect(said).toHaveCount(0);
    });

for (const language of ["ru", "en"] as const)
  for (const [width, height] of [
    [390, 844],
    [800, 600],
    [1024, 900],
    [1200, 900],
    [1440, 960],
  ] as const) {
    test(`Overview shows a refused Claude handover, ${language} ${width}`, async ({
      page,
    }, info) => {
      await page.setViewportSize({ width, height });
      const reset = new Date(Date.now() + 3_600_000).toISOString();
      await open(page, language, `/?project=${teamProject.id}&tab=overview`, {
        cutTurnReset: reset,
      });
      const copy = language === "ru" ? ru : en;
      const role = copy.terminal.role;
      const reason =
        language === "ru"
          ? "Codex не начал работу."
          : "Codex did not begin work.";
      const waiting = page.getByText(
        role.moveCutTurn(
          "Worker 1",
          copy.accounts.clients.claude_code,
          reset,
          reason,
        ),
        {
          exact: true,
        },
      );
      await expect(waiting).toBeVisible();
      await waiting.scrollIntoViewIfNeeded();
      await page.evaluate(() => document.fonts.ready.then(() => undefined));
      const layout = await waiting.evaluate((element) => {
        const box = element.getBoundingClientRect();
        const range = new Range();
        range.selectNodeContents(element);
        const lines = [...range.getClientRects()].filter(
          ({ width }) => width > 0,
        );
        const fits =
          lines.length > 0 &&
          lines.every(
            (line) =>
              line.left >= box.left - 1 &&
              line.right <= box.right + 1 &&
              line.top >= box.top - 1 &&
              line.bottom <= box.bottom + 1,
          );
        const walker = document.createTreeWalker(element, NodeFilter.SHOW_TEXT);
        while (walker.nextNode()) {
          const text = walker.currentNode;
          for (const word of (text.textContent ?? "").matchAll(/\p{L}+/gu)) {
            range.setStart(text, word.index);
            range.setEnd(text, word.index + word[0].length);
            if (range.getClientRects().length > 1) {
              return { fits, splitWord: word[0] };
            }
          }
        }
        return { fits, splitWord: null };
      });
      expect(layout).toEqual({ fits: true, splitWord: null });
      expect(
        await page.evaluate(() => document.documentElement.scrollWidth),
      ).toBeLessThanOrEqual(width);
      await shot(page, {
        path: info.outputPath(
          `ade-744-overview-${language}-${width}x${height}.png`,
        ),
        animations: "disabled",
      });
      await goInside(page, agentTab(workerTerminal));
      const continuation = page.getByText(role.cutTurnWillContinue(reset), {
        exact: true,
      });
      await expect(continuation).toBeVisible();
      await continuation.scrollIntoViewIfNeeded();
      await page.evaluate(() => document.fonts.ready.then(() => undefined));
      expect(
        await page.evaluate(() => document.documentElement.scrollWidth),
      ).toBeLessThanOrEqual(width);
      await shot(page, {
        path: info.outputPath(
          `ade-744-restored-${language}-${width}x${height}.png`,
        ),
        animations: "disabled",
      });
    });
  }

for (const language of ["ru", "en"] as const)
  for (const refusal of ["antigravity_adc", "possible_overage"] as const) {
    test(`Overview explains Antigravity's refusal, ${refusal} ${language}`, async ({
      page,
    }) => {
      const reset = new Date(Date.now() + 3_600_000).toISOString();
      await open(page, language, `/?project=${teamProject.id}&tab=overview`, {
        cutTurnReset: reset,
        antigravityRefusal: refusal,
      });
      const copy = catalogs[language];
      const why = {
        en: {
          antigravity_adc:
            "Google Cloud sign-in is enabled. Work may be billed there instead of to the subscription.",
          possible_overage:
            "extra charges beyond the subscription are possible here.",
        },
        ru: {
          antigravity_adc:
            "включён вход через Google Cloud: работа может списываться там, а не с подписки.",
          possible_overage: "на этом аккаунте возможна доплата после лимита.",
        },
      }[language][refusal];
      await expect(
        page.getByText(
          copy.terminal.role.moveCutTurn(
            "Worker 1",
            copy.accounts.clients.claude_code,
            reset,
            why,
          ),
          { exact: true },
        ),
      ).toBeVisible();
    });
  }

test("Phone row menu and named blocked role", async ({ page }) => {
  await page.setViewportSize({ width: 390, height: 844 });
  await open(page, "ru", agentTab(reviewerTerminal), { reviewerTab: true });
  const text = ru.accounts.plan;
  const words = ru.accounts.choice;
  const blocked = page
    .locator(".account-plan-status:visible")
    .getByText(text.blocked("Reviewer 1", text.billing));
  await expect(blocked).toBeVisible();

  await goInside(page, projectSettings);
  const editor = page.locator(".account-plan");
  const row = rowOf(page, active.id);
  await row.getByRole("button", { name: `${text.actions} · Codex 1` }).click();
  for (const name of [text.up, text.down, words.makeSpare])
    await expect(row.getByRole("button", { name, exact: true })).toBeVisible();
  await row.getByRole("button", { name: text.up, exact: true }).press("Enter");
  await expect(editor.locator("li[data-account]").first()).toHaveAttribute(
    "data-account",
    active.id,
  );
  await editor.getByRole("button", { name: words.save, exact: true }).click();
  await expect(editor.getByRole("status")).toHaveText(words.saved);
  await goInside(page, agentTab(reviewerTerminal));
  await expect(blocked).toBeVisible();
});

test(
  "The role's header shows a recorded switch once, beside the dialogue too",
  { tag: "@nightly-webkit" },
  async ({ page }) => {
    await page.setViewportSize({ width: 1440, height: 960 });
    await open(
      page,
      "en",
      `/?project=${teamProject.id}&tab=terminals&terminal=${workerTerminal}`,
    );
    const line = en.accounts.plan.switched("Codex 1", "Codex 2");
    const inHeader = page
      .locator(".role-tab-header")
      .getByText(line, { exact: true });
    await expect(inHeader).toBeVisible();
    const dialogue = page.locator(".role-view-dialogue");
    if (!(await dialogue.isVisible()))
      await page.locator(".role-tab-dialog").click();
    await expect(dialogue).toBeVisible();
    await expect(inHeader).toBeVisible();
    await expect(page.getByText(line, { exact: true })).toHaveCount(1);
  },
);

test("Five-hour controls and the blocked account sign-in link", async ({
  page,
}) => {
  await page.setViewportSize({ width: 1440, height: 960 });
  await open(page, "ru", projectSettings, { reviewerSignedOut: true });
  const text = ru.accounts.plan;
  const words = ru.accounts.choice;
  const supported = rowOf(page, active.id);
  await supported
    .getByRole("button", { name: `${words.setLimit} · Codex 1` })
    .click();
  await expect(
    supported.getByRole("spinbutton", { name: words.limitFive }),
  ).toBeVisible();
  const unsupported = rowOf(page, next.id);
  await unsupported
    .getByRole("button", { name: `${words.setLimit} · Codex 2` })
    .click();
  await expect(
    unsupported.getByRole("spinbutton", { name: words.limitWeek }),
  ).toBeVisible();
  await expect(
    unsupported.getByRole("spinbutton", { name: words.limitFive }),
  ).toHaveCount(0);

  const signIn = rowOf(page, claude.id).getByRole("link", {
    name: text.signIn,
  });
  await expect(signIn).toBeVisible();
  await signIn.click();
  const target = page.locator(`#account-${claude.id}`);
  await expect(target).toBeFocused();
  await expect(
    target.getByRole("button", { name: ru.accounts.signInButton, exact: true }),
  ).toBeVisible();
});

// ADE-512: the plan's time and fields are those of the other forms.
for (const language of ["ru", "en"] as const) {
  const words = catalogs[language].accounts.choice;
  for (const width of [390, 1024, 1200, 1440])
    test(`The plan's time and fields look like the other forms, ${language} ${width}`, async ({
      page,
    }, info) => {
      await page.setViewportSize({ width, height: width === 390 ? 844 : 960 });
      await open(page, language, projectSettings, {
        heldUntil: new Date(2030, 11, 24, 6, 17).toISOString(),
      });
      const editor = page.locator(".account-plan");
      const row = rowOf(page, active.id);
      const tick = tickOf(page, active);
      await row
        .getByRole("button", { name: `${words.setLimit} · Codex 1` })
        .click();
      const percent = row.getByRole("spinbutton", { name: words.limitWeek });
      await percent.fill("100");
      expect((await percent.boundingBox())!.height).toBeGreaterThanOrEqual(44);
      expect((await tick.boundingBox())!.width).toBe(20);
      expect(
        await percent.evaluate((node) => node.scrollWidth - node.clientWidth),
      ).toBeLessThanOrEqual(0);
      await page.evaluate(() => document.fonts.ready.then(() => undefined));
      await editor
        .locator("h4")
        .evaluate((node) => node.scrollIntoView({ block: "start" }));
      const capture = (name: string) =>
        shot(page, {
          path: info.outputPath(
            `ade-512-plan-${name}-${language}-${width}.png`,
          ),
          animations: "disabled",
        });
      await capture("fields");
      const blocked = rowOf(page, next.id);
      await expect(blocked).toContainText(
        language === "ru"
          ? "На паузе до 24 дек., 06:17"
          : "On hold until Dec 24, 06:17",
      );
      await blocked.scrollIntoViewIfNeeded();
      await capture("time");
      expect(
        await page.evaluate(() => document.documentElement.scrollWidth),
      ).toBeLessThanOrEqual(width);
    });
}
