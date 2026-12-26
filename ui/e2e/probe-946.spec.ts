import { expect, test, type Page } from "@playwright/test";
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
} from "./support/control-core";
import { addCoreBridge, shot, type FixtureBuild } from "./support/core-build";

type Language = "ru" | "en";
type Read = Result<"account.plan.get">;
type Preview = Result<"account.plan.preview">;

const baseAccount = accounts[0];
if (!baseAccount) throw new Error("Account fixture is missing");
function fixtureAccount(label: string, index: number): Common_Account {
  return {
    ...baseAccount!,
    id: `01a254bc-f780-7004-8004-5eed0000001${index}`,
    label,
    client: index === 0 ? "claude_code" : "codex",
  };
}
const claude = fixtureAccount("Claude Code 1", 0);
const active = fixtureAccount("Codex 1", 1);
const next = fixtureAccount("Codex 2", 2);
const overflow = fixtureAccount("Codex 3", 3);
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
          const next = { ...setup.preview.next, model: "gpt-5.6-updated" };
          document.addEventListener(
            "release-edited-preview",
            () => result({ ...setup.preview, next }),
            { once: true },
          );
          document.documentElement.dataset.editedPreview =
            eventSequence === 1 ? "held" : "held-after-account-update";
          return;
        }
        return result(
          args.role_id === setup.roles[0]?.id
            ? setup.preview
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
    /** The only other account of the plan is on hold until this moment. */
    heldUntil?: string;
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
  const worker = roles.find((role) => role.id === agent.role_id);
  const reviewer = roles.find(
    (role) => role.project_id === teamProject.id && role.id !== agent.role_id,
  );
  if (!worker || !reviewer) throw new Error("Role fixtures are missing");
  const team = [
    { ...worker, title: "Worker 1" },
    { ...reviewer, title: "Reviewer 1" },
  ];
  const observed: Read["limits"] = [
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
    preview: {
      active: { account_id: active.id, client: active.client },
      next: options.heldUntil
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
      outcome: {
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

declare global {
  interface Window {
    ADE_PROBE?: string;
  }
}
const scenes = [
  "now",
  "all",
  "chosen",
  "spare",
  "limit",
  "unread",
  "never",
  "eight",
  "eightchosen",
  "moves",
  "stops",
  "saved",
  "conflict",
  "saving",
  "failed",
  "toall",
  "toallsaved",
  "template",
  "templatechosen",
];
const sizes = [
  { width: 390, height: 844 },
  { width: 800, height: 600 },
  { width: 1200, height: 900 },
];
for (const language of ["ru", "en"] as const)
  for (const size of sizes)
    for (const scene of scenes)
      test(`ADE-946 ${scene} ${language} ${size.width}`, async ({ page }) => {
        await page.setViewportSize(size);
        await page.addInitScript((name) => {
          window.ADE_PROBE = name;
        }, scene);
        await open(
          page,
          language,
          scene.startsWith("template")
            ? "/?section=settings&settings=accounts"
            : projectSettings,
        );
        const block = page.locator(".probe-accounts");
        await expect(block).toHaveAttribute("data-scene", scene);
        await page.evaluate(() => document.fonts.ready);
        await block.evaluate((node) => node.scrollIntoView({ block: "start" }));
        const name = `${scene}-${language}-${size.width}`;
        await shot(page, {
          path: `artifacts/browser/frames/${name}-window.png`,
          animations: "disabled",
        });
        // The whole block: a taller window at the same width.
        await page.setViewportSize({ width: size.width, height: 3200 });
        await shot(block, {
          path: `artifacts/browser/frames/${name}-block.png`,
          animations: "disabled",
        });
        expect(
          await page.evaluate(() => document.documentElement.scrollWidth),
        ).toBe(size.width);
      });
