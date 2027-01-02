import {
  expect,
  test,
  type Locator,
  type Page,
  type TestInfo,
} from "@playwright/test";
import { en } from "../src/i18n/en";
import { ru as russian } from "../src/i18n/ru";
import type { Args } from "../src/ipc/wire";
import type {
  Common_Account,
  Common_dialogue_read_result,
  Common_Terminal,
  Common_Worktree,
  Session_SandboxAvailability,
} from "../src/ipc/wire.generated";
import { expectColumns } from "./support/columns";
import { addCoreBridge, shot, type FixtureBuild } from "./support/core-build";
import {
  accounts,
  ago,
  epoch,
  keyAccount,
  mainAccount,
  roles,
  teamProject,
  terminals,
  workerRole,
  workerTerminal,
} from "./support/control-core";

// No case leans on another, so each free worker takes the next one: in one process this file was
// the longest of its part.
test.describe.configure({ mode: "parallel" });

const plainId = "01a254bc-f780-7002-8002-5eed0000000a";
const plainGeneration = 1;
const newTerminalId = "01a254bc-f780-7002-8002-5eed0000000b";
const newRoleId = "01a254bc-f780-7003-8003-5eed0000000c";
const conversationId = "72af47dc-b5ed-4185-a9fc-265bb51405b3";
const model = "claude-opus-5-5";
const codexLabel = "Codex, основной";
const singleAgentWorktree: Common_Worktree = {
  id: "01a254bc-f780-7004-8004-5eed00000409",
  project_id: teamProject.id,
  path: "/projects/.worktrees/payments/sandbox",
  canonical_path: "/projects/.worktrees/payments/sandbox",
  location: "sibling",
  origin: "ade",
  task: "sandbox",
  branch: "sandbox",
  head: "5b7d9f1c1f0e9d8a7b6c5d4e3f2a1b0c9d8e7f60",
  base_commit: "5b7d9f1c1f0e9d8a7b6c5d4e3f2a1b0c9d8e7f60",
  state: "ready",
  locked: null,
  prunable: null,
  path_issue: null,
  holders: [],
  created_at: ago(60),
  updated_at: ago(1),
};
const singleAgentMainWorktree: Common_Worktree = {
  ...singleAgentWorktree,
  id: "01a254bc-f780-7004-8004-5eed00000408",
  path: teamProject.path,
  canonical_path: teamProject.canonical_path,
  location: "main",
  origin: "discovered",
  task: null,
  branch: teamProject.default_branch,
  base_commit: null,
};

type HandSession = NonNullable<Common_Terminal["hand_session"]>;
type WorktreeSandbox = Session_SandboxAvailability["worktree"];

// The browser shard has no core binary. Exercise the live project UI against
// the IPC façade here. A real-core run also has to verify the process launch.
function bridge(
  setup: FixtureBuild & {
    project: typeof teamProject;
    terminals: Common_Terminal[];
    role?: (typeof roles)[number];
    agentTemplate: Common_Terminal;
    roleTemplate: (typeof roles)[number];
    roleId: string;
    terminalId: string;
    accounts: typeof accounts;
    epoch: string;
    at: string;
    model: string;
    adoptionSession?: string | null;
    windows?: boolean;
    singleOverview?: "default" | "missing" | "no-default" | "hand" | "plan";
    sandbox?: Session_SandboxAvailability;
    worktrees?: Common_Worktree[];
    /** The one account is on a token, with this answer on extra charges (accounts.md 3.4). */
    token?: Common_Account["overage"];
  },
) {
  const { project, terminals, accounts, epoch, at } = setup;
  const roles = setup.role ? [setup.role] : [];
  // A real core keeps a row of the main folder for every project (ADE-851);
  // a case that names its own rows has it among them.
  const worktrees: Common_Worktree[] = setup.worktrees ?? [
    {
      id: `01a254bc-f780-7851-8851-${project.id.slice(-12)}`,
      project_id: project.id,
      path: project.path,
      canonical_path: project.canonical_path,
      location: "main",
      origin: "discovered",
      task: null,
      branch: project.default_branch,
      head: "9a9b4721c3d5e7f9a1b3c5d7e9f1a3b5c7d9e1f3",
      base_commit: null,
      state: "ready",
      locked: null,
      prunable: null,
      path_issue: null,
      holders: [],
      created_at: at,
      updated_at: at,
    },
  ];
  const core = {
    version: "0.1.0",
    instance_id: epoch,
    boot: "fixture",
    state: "ready",
    started_at: at,
    build: setup.build,
  };
  const limits = {
    max_frame_bytes: 4194304,
    max_inflight: 64,
    max_input_bytes: 65536,
    input_queue_bytes: 65536,
    max_snapshot_bytes: 2097152,
    max_outbound_bytes: 16777216,
    journal_events: 10000,
    journal_ms: 600000,
    max_sub_pending: 2000,
    hello_timeout_ms: 5000,
  };
  const controlAvailable = Boolean(setup.singleOverview);
  const status = {
    core,
    store: {
      state: "ok",
      schema_version: 4,
      path: "/state/ade.sqlite3",
      last_backup: null,
      last_backup_missing: false,
    },
    environment: { source: "inherited", warning: null, read_at: at },
    git: { available: true, version: null },
    projects_root: "/projects",
  };
  const requests: { op: string; args: unknown }[] = [];
  const agentStartCalls: unknown[] = [];
  const callbacks = new Map<number, (message: unknown) => void>();
  const encoder = new TextEncoder();
  const decoder = new TextDecoder();
  let channel: ((message: unknown) => void) | undefined;
  let index = 0;
  let ev = 1;
  let stream = 0;
  let exchanged = false;
  const send = (frame: object) => {
    const payload = encoder.encode(JSON.stringify(frame));
    const message = new Uint8Array(payload.length + 1);
    message.set(payload, 1);
    channel?.({ index: index++, message });
  };
  const event = (name: string, data: object) =>
    send({ t: "evt", sub: 1, ev: ++ev, name, data });
  function answer(id: number, op: string, input: unknown) {
    const reply = (result: object) =>
      send({ t: "res", id, ev, ok: true, result });
    switch (op) {
      case "core.status":
        return reply({
          ...status,
          limits,
          ...(controlAvailable ? { control: { available: true } } : {}),
          ...(setup.sandbox ? { sandbox: setup.sandbox } : {}),
        });
      case "events.subscribe":
        return reply({
          sub: 1,
          cursor: { epoch, ev },
          snapshot: {
            core: status,
            projects: [project],
            terminals,
            operations: [],
            worktrees,
            accounts,
          },
        });
      case "terminal.list": {
        const args = input as Args<"terminal.list">;
        const query = args.adoption;
        if (!query) return reply({ terminals });
        if (setup.windows) {
          return send({
            t: "res",
            id,
            ev,
            ok: false,
            error: {
              code: "not_resumable",
              message: "Foreground agent unavailable",
              retryable: false,
              admitted: false,
              details: { reason: "adoption_windows" },
            },
          });
        }
        const source = terminals.find(
          (terminal) => terminal.id === query.terminal_id,
        );
        if (!source || source.generation !== query.expect_generation) break;
        const { account_id, client } = source.hand_session ?? {};
        const session_id = setup.adoptionSession;
        return reply({
          terminals,
          ...(account_id && client && session_id !== undefined
            ? { adoption: { account_id, client, session_id } }
            : {}),
        });
      }
      case "terminal.attach": {
        const args = input as Args<"terminal.attach">;
        const terminal = terminals.find(({ id }) => id === args.terminal_id);
        if (!terminal?.hand_session) break;
        const bytes = encoder.encode("$ claude\r\n");
        reply({
          stream: ++stream,
          mode: args.mode ?? "control",
          mode_used: "snapshot",
          generation: terminal.generation,
          state: terminal.state,
          size: terminal.size,
          output_epoch: epoch,
          seq_head: bytes.length,
        });
        send({
          t: "evt",
          stream,
          name: "stream.snapshot",
          data: {
            snap: 1,
            seq: bytes.length,
            generation: terminal.generation,
            ...terminal.size,
            encoding: "vt-replay-1",
            bytes: bytes.length,
          },
        });
        const message = new Uint8Array(17 + bytes.length);
        message[0] = 1;
        const header = new DataView(message.buffer, 1);
        header.setUint8(0, 2);
        header.setUint8(1, 1);
        header.setUint32(4, stream);
        header.setBigUint64(8, BigInt(bytes.length));
        message.set(bytes, 17);
        channel?.({ index: index++, message });
        return;
      }
      case "terminal.resize": {
        const { cols, rows } = input as Args<"terminal.resize">;
        return reply({ size: { cols, rows } });
      }
      case "terminal.detach":
        return reply({ stream: (input as Args<"terminal.detach">).stream });
      case "dialogue.read": {
        const args = input as Args<"dialogue.read">;
        const terminal = terminals.find(({ id }) => id === args.terminal_id);
        const client = terminal?.hand_session?.client;
        if (!terminal || !client) break;
        const result: Common_dialogue_read_result = exchanged
          ? {
              state: "available",
              client,
              session_id: "fixture-standalone",
              generation: terminal.generation,
              items: [
                {
                  kind: "message",
                  offset: 0,
                  n: 0,
                  role: "user",
                  text: "Can you hear me?",
                  truncated: false,
                },
                {
                  kind: "message",
                  offset: 40,
                  n: 0,
                  role: "assistant",
                  text: "Yes, I'm here.",
                  truncated: false,
                },
              ],
              start: 0,
              end: 80,
              size: 80,
              older: false,
              more: false,
            }
          : { state: "unavailable", client, reason: "file_missing" };
        return reply(result);
      }
      case "role.list":
        return reply({ roles });
      case "worktree.list": {
        const { project_id } = input as Args<"worktree.list">;
        return reply({
          worktrees: worktrees.filter(
            (worktree) => worktree.project_id === project_id,
          ),
        });
      }
      case "account.list":
        return reply({ accounts });
      case "account.resolve": {
        if (!setup.singleOverview) break;
        const { client } = input as Args<"account.resolve">;
        const account = accounts.find(
          (row) => row.client === client && row.is_default,
        );
        if (account)
          return reply({
            account,
            binding: {
              client,
              account_id: account.id,
              resolved_by: "client_default",
            },
          });
        return send({
          t: "res",
          id,
          ev,
          ok: false,
          error: {
            code: "no_account",
            message: "No account",
            retryable: false,
            admitted: false,
            details:
              setup.singleOverview === "no-default"
                ? { client, reason: "no_default" }
                : { client },
          },
        });
      }
      case "account.plan.get":
        return reply({
          mode: "managed",
          revision: 1,
          plan: null,
          roles: [],
          limits: [],
        });
      case "account.plan.preview": {
        const args = input as Args<"account.plan.preview">;
        if (args.project_id !== project.id || args.target !== "new_agent")
          break;
        if (setup.token) {
          const reason =
            setup.token === "none" ? "billing_unverified" : "metered";
          return reply({
            active: null,
            outcome: null,
            next: null,
            reason,
            retry_at: null,
            limits: [],
            auto_move: true,
            skipped: accounts.map(({ id }) => ({ account_id: id, reason })),
          });
        }
        return reply({
          active: null,
          outcome: null,
          next: {
            account_id: accounts[1]!.id,
            client: "claude_code",
            model: setup.model,
            transition: "start",
          },
          reason: null,
          retry_at: null,
          limits: [],
          auto_move: false,
          skipped: [],
        });
      }
      case "account.model_options":
        return reply({
          default_model: setup.model,
          models: [
            { id: setup.model, output_micros_per_mtok: null, efforts: null },
          ],
          efforts: [],
        });
      case "settings.set": {
        const args = input as Args<"settings.set">;
        requests.push({ op, args });
        if (args.id !== "agent_mode" || args.value !== "team") break;
        project.agent_mode = "team";
        event("project.updated", { project });
        return reply({ value: "team" });
      }
      case "project.set_agent_mode": {
        const args = input as Args<"project.set_agent_mode">;
        requests.push({ op, args });
        if (!controlAvailable || args.project_id !== project.id) break;
        project.agent_mode = args.mode;
        event("project.updated", { project });
        return reply({ project });
      }
      case "control.overage.list":
        return reply({ consents: [] });
      case "agent.start": {
        const args = input as Args<"agent.start">;
        if (setup.sandbox && args.project_id !== project.id) break;
        if (
          project.agent_mode === "single" &&
          (args.role.key !== "agent" || roles.length)
        )
          break;
        requests.push({ op, args });
        const existing = setup.agentTemplate;
        const binding = existing.agent!;
        const resume = args.resume_from_session;
        const sourceIndex = terminals.findIndex(
          (terminal) => terminal.id === resume?.terminal_id,
        );
        const source = terminals[sourceIndex];
        if (
          resume &&
          (!source ||
            !resume.confirm_stop ||
            resume.expect_generation !== source.generation ||
            resume.session_id !== setup.adoptionSession)
        ) {
          break;
        }
        const terminalId = source?.id ?? setup.terminalId;
        const checkout = args.cwd;
        const capability = setup.sandbox?.worktree;
        const sandbox = capability ? (args.sandbox ?? "off") : undefined;
        const worktree = capability
          ? worktrees.find(
              (tree) =>
                tree.project_id === project.id &&
                tree.state === "ready" &&
                (checkout?.kind === "worktree"
                  ? tree.id === checkout.worktree_id
                  : tree.location === "main"),
            )
          : undefined;
        if (
          sandbox === "worktree" &&
          (!capability?.available || !worktree || worktree.location === "main")
        ) {
          const reason = capability?.available
            ? "sandbox_linked_worktree_required"
            : capability?.reason;
          const platformUnavailable =
            reason === "sandbox_windows_unavailable" ||
            reason === "sandbox_macos_unavailable";
          return send({
            t: "res",
            id,
            ev,
            ok: false,
            error: {
              code: platformUnavailable ? "unsupported" : "spawn_failed",
              message: "Worktree sandbox cannot start",
              retryable: false,
              admitted: false,
              details: platformUnavailable
                ? { what: "sandbox_platform_unavailable" }
                : { platform_code: reason },
            },
          });
        }
        if (capability && !worktree) break;
        const role = {
          ...(setup.role ?? setup.roleTemplate),
          id: setup.roleId,
          ...args.role,
          client: args.client ?? "claude_code",
          terminal_id: terminalId,
          model: source?.hand_session?.model ?? args.model ?? null,
          ...(worktree
            ? { worktree_id: worktree.location === "main" ? null : worktree.id }
            : {}),
          ...(sandbox ? { sandbox } : {}),
        };
        const terminal: Common_Terminal = {
          ...existing,
          id: terminalId,
          title: role.title,
          title_user: role.title,
          generation: source ? source.generation + 1 : 1,
          position: source?.position ?? terminals.length,
          ...(worktree ? { worktree_id: worktree.id, cwd: worktree.path } : {}),
          accounts: source?.hand_session?.account_id
            ? [
                {
                  client: role.client,
                  account_id: source.hand_session.account_id,
                  resolved_by: "explicit",
                },
              ]
            : existing.accounts,
          agent: {
            ...binding,
            role_id: role.id,
            client: role.client,
            model: role.model,
            ...(sandbox ? { sandbox } : {}),
            session: {
              ...binding.session,
              client: role.client,
              id: resume?.session_id ?? null,
            },
          },
        };
        roles.push(role);
        if (source) terminals[sourceIndex] = terminal;
        else terminals.push(terminal);
        event("terminal.updated", { terminal });
        return reply({ role, terminal });
      }
      default:
        if (op === "events.unsubscribe") return reply({});
    }
    send({
      t: "res",
      id,
      ev,
      ok: false,
      error: {
        code: "unsupported",
        message: op,
        retryable: false,
        admitted: false,
        details: {},
      },
    });
  }

  Object.assign(window, {
    isTauri: true,
    ADE_ADD_ROLE_REQUESTS: requests,
    ADE_ADD_ROLE_UPDATE_LIMIT(accountId: string, percent: number) {
      const account = accounts.find(({ id }) => id === accountId);
      if (!account?.limits?.windows[0]) return;
      account.limits.windows[0].used_percent = percent;
      event("account.updated", { account });
    },
    ...(setup.sandbox
      ? { ADE_ADD_ROLE_AGENT_START_CALLS: agentStartCalls }
      : {}),
    ADE_ADD_ROLE_UPDATE_HAND_SESSION(patch: Partial<HandSession>) {
      const index = terminals.findIndex((item) => item.hand_session);
      const source = terminals[index];
      if (!source?.hand_session) return;
      const terminal = {
        ...source,
        hand_session: { ...source.hand_session, ...patch },
      };
      terminals[index] = terminal;
      event("terminal.updated", { terminal });
    },
    ADE_ADD_ROLE_EXCHANGE() {
      const terminal = terminals.find((item) => item.hand_session?.client);
      if (!terminal) return;
      exchanged = true;
      event("terminal.dialogue_updated", {
        terminal_id: terminal.id,
        generation: terminal.generation,
        size: 80,
      });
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
          case "core_open":
            channel = callbacks.get(
              (args as { channel: { id: number } }).channel.id,
            );
            index = 0;
            return { conn: 1 };
          case "core_send": {
            const frame = JSON.parse(
              decoder.decode((args as Uint8Array).subarray(1)),
            ) as {
              t: string;
              id: number;
              op: string;
              args: unknown;
            };
            if (frame.t === "hello")
              send({
                t: "welcome",
                protocol: 1,
                core,
                features: [
                  "agents",
                  "accounts",
                  ...(controlAvailable ? ["control"] : []),
                  ...(setup.singleOverview === "plan" ? ["account_plan"] : []),
                  ...(setup.token ? ["account_plan"] : []),
                ],
                limits,
                principal: { kind: "owner", via: "peer" },
                grants: [{ ops: ["*"], scope: { kind: "all" } }],
              });
            if (frame.t === "req") {
              if (setup.sandbox && frame.op === "agent.start") {
                agentStartCalls.push(frame.args);
              }
              answer(frame.id, frame.op, frame.args);
            }
            return null;
          }
          case "desktop_build":
            return setup.desktop;
          case "list_repositories":
            return [];
          default:
            return null;
        }
      },
    },
  });
}

async function openProject(
  page: Page,
  locale: "en" | "ru",
  options: {
    single?: boolean;
    adoption?: "resume" | "fresh";
    accountKnown?: boolean;
    windows?: boolean;
    standaloneOnly?: boolean;
    singleOverview?: "default" | "missing" | "no-default" | "hand" | "plan";
    worktreeSandbox?: WorktreeSandbox;
    token?: Common_Account["overage"];
  } = {},
) {
  const {
    single = false,
    adoption,
    accountKnown = true,
    windows = false,
    standaloneOnly = false,
    singleOverview,
    worktreeSandbox,
    token,
  } = options;
  await page.addInitScript(
    (value) => localStorage.setItem("ade.ui.language.v1", value),
    locale,
  );
  const first = terminals.find(({ id }) => id === workerTerminal)!;
  const codex = {
    ...first,
    title: "Codex",
    shell: { program: "codex", args: [] },
    accounts: [
      { client: "codex", account_id: keyAccount, resolved_by: "role" },
    ],
    agent: {
      ...first.agent!,
      client: "codex",
      model: "gpt-5.5",
      session: { ...first.agent!.session, client: "codex" },
    },
  } satisfies Common_Terminal;
  const role = roles.find(({ id }) => id === workerRole)!;
  await addCoreBridge(page, bridge, {
    project: {
      ...teamProject,
      name: "ADE",
      agent_mode: single ? "single" : "team",
      ...(worktreeSandbox
        ? {
            summary: {
              worktrees: {
                ...teamProject.summary.worktrees,
                total: 2,
                sibling: 1,
              },
              terminals: { running: 0 },
            },
          }
        : {}),
    },
    agentTemplate: first,
    roleTemplate: role,
    role:
      standaloneOnly || singleOverview
        ? undefined
        : { ...role, title: codex.title, client: "codex", session: null },
    terminals: [
      ...(standaloneOnly || singleOverview ? [] : [codex]),
      ...(singleOverview && singleOverview !== "hand"
        ? []
        : [
            {
              ...first,
              id: plainId,
              generation: plainGeneration,
              position: 1,
              agent: undefined,
              accounts: undefined,
              shell: { program: "/bin/bash", args: [] },
              title: "Claude Code",
              title_user: null,
              title_program: "Claude Code",
              hand_session: windows
                ? undefined
                : {
                    client: "claude_code",
                    model,
                    account_id: accountKnown ? mainAccount : undefined,
                    ...(adoption === "resume"
                      ? { session_id: "0898aad5-7913-4fc5-b400-808fd31bff1b" }
                      : {}),
                  },
            } satisfies Common_Terminal,
          ]),
    ],
    roleId: newRoleId,
    terminalId: newTerminalId,
    ...(token ? { token } : {}),
    accounts: token
      ? accounts
          .filter(({ id }) => id === mainAccount)
          .map((account) => ({
            ...account,
            label: "Claude 1",
            overage: token,
            sign_in: { ...account.sign_in, method: "oauth_token" },
          }))
      : singleOverview
        ? accounts
            .filter(
              (account) =>
                singleOverview !== "missing" ||
                account.client !== "claude_code",
            )
            .map((account) =>
              singleOverview === "no-default"
                ? { ...account, is_default: false }
                : account,
            )
            .map((account) =>
              account.id === mainAccount ||
              (singleOverview === "plan" && account.id === accounts[1]?.id)
                ? {
                    ...account,
                    limits: {
                      source: "claude_usage_control",
                      read_at: ago(1),
                      verdict: "room",
                      windows: [
                        {
                          name: "five hour",
                          used_percent: 20,
                          reached: false,
                          resets_at: ago(-60),
                          window_minutes: 300,
                        },
                        {
                          name: "weekly",
                          used_percent: 65,
                          reached: false,
                          resets_at: ago(-1440),
                          window_minutes: 10080,
                        },
                      ],
                    },
                  }
                : account,
            )
        : accounts.map((account) =>
            account.id === keyAccount
              ? {
                  ...account,
                  label: codexLabel,
                  kind: "subscription",
                  sign_in: { ...account.sign_in, method: "chatgpt" },
                  limits: {
                    source: "codex_app_server",
                    read_at: ago(1),
                    verdict: "room",
                    windows: [
                      {
                        name: "five hour",
                        used_percent: 34,
                        reached: false,
                        resets_at: ago(-60),
                        window_minutes: 300,
                      },
                      {
                        name: "weekly",
                        used_percent: 72,
                        reached: false,
                        resets_at: ago(-1440),
                        window_minutes: 10080,
                      },
                    ],
                  },
                }
              : account,
          ),
    epoch,
    at: ago(1),
    model,
    windows,
    singleOverview,
    ...(worktreeSandbox
      ? {
          sandbox: { worktree: worktreeSandbox },
          worktrees: [singleAgentMainWorktree, singleAgentWorktree],
        }
      : {}),
    adoptionSession:
      adoption === "resume"
        ? conversationId
        : adoption === "fresh"
          ? null
          : undefined,
  });
  await page.goto(
    `/?project=${teamProject.id}&tab=${singleOverview ? "overview" : single || standaloneOnly ? "terminals" : "agents"}`,
  );
}

function requests(page: Page) {
  return page.evaluate(
    () =>
      (window as Window & { ADE_ADD_ROLE_REQUESTS?: unknown[] })
        .ADE_ADD_ROLE_REQUESTS,
  );
}

async function capture(page: Page, info: TestInfo, name: string) {
  await page.evaluate(async () => {
    await document.fonts.ready;
  });
  await expectColumns(page);
  await shot(page, {
    path: info.outputPath(`${name}.png`),
    animations: "disabled",
  });
}

async function expectWindow(page: Page, width: number) {
  await expectColumns(page);
  if (width > 390) await expect(page.locator(".shell > .rail")).toBeVisible();
}

async function openAgentsAt(
  page: Page,
  width: number,
  language: "ru" | "en",
  adoption?: "resume" | "fresh",
) {
  await page.setViewportSize({ width, height: width === 390 ? 844 : 950 });
  await openProject(page, language, { adoption });
  await expectWindow(page, width);
  return page.getByRole("tabpanel", {
    name: language === "ru" ? "Агенты" : "Agents",
  });
}

test("@webkit adopting a running agent keeps the separate role draft", async ({
  page,
}) => {
  await page.setViewportSize({ width: 390, height: 844 });
  await openProject(page, "ru", { adoption: "resume", singleOverview: "hand" });
  await page.getByRole("tab", { name: "Агенты", exact: true }).click();
  const panel = page.getByRole("tabpanel", { name: "Агенты", exact: true });
  const overview = page.getByRole("tabpanel", { name: "Обзор", exact: true });
  const addRole = panel.getByRole("button", {
    name: "Добавить роль",
    exact: true,
  });
  const roleForm = panel.getByRole("form", {
    name: "Добавить роль",
    exact: true,
  });
  const name = roleForm.getByRole("textbox", {
    name: "Название роли",
    exact: true,
  });
  const task = roleForm.getByLabel("Первое задание", { exact: true });
  const adopt = panel.locator(".roster-standalone").getByRole("button", {
    name: "Сделать ролью",
    exact: true,
  });
  const adoption = panel.getByRole("form", {
    name: "Сделать ролью",
    exact: true,
  });
  const cancelRoleForm = roleForm.getByRole("button", {
    name: "Отмена",
    exact: true,
  });
  const openPm = async () => {
    await page.getByRole("tab", { name: "Обзор", exact: true }).click();
    await overview
      .getByRole("button", { name: "Добавить ПМ", exact: true })
      .click();
    await expect(name).toHaveValue("PM");
  };

  await addRole.click();
  await name.fill("Дизайнер интерфейса");
  await task.fill("Проверьте форму запуска.");
  await openPm();
  await cancelRoleForm.click();

  await expect(adopt).toBeEnabled();
  await adopt.click();
  await adoption.getByRole("button", { name: "Отмена", exact: true }).click();
  await expect(adopt).toBeFocused();
  await addRole.click();
  await expect(name).toHaveValue("Дизайнер интерфейса");
  await expect(task).toHaveValue("Проверьте форму запуска.");

  await openPm();
  await cancelRoleForm.click();
  await expect(adopt).toBeEnabled();
  await adopt.click();
  await expect(adoption).toBeVisible();
  await openPm();
  await addRole.click();
  await expect(adoption).toHaveCount(0);
  await expect(name).toHaveValue("Дизайнер интерфейса");
  await expect(task).toHaveValue("Проверьте форму запуска.");
});

test(
  "adds a Claude role beside a Codex role from Agents",
  { tag: "@nightly-webkit" },
  async ({ page }) => {
    await openProject(page, "en");
    const panel = page.getByRole("tabpanel", { name: "Agents" });
    await expect(
      panel.getByRole("button", { name: "Codex", exact: true }),
    ).toBeVisible();
    await panel.getByRole("button", { name: "Add role", exact: true }).click();
    const form = panel.getByRole("form", { name: "Add role" });
    await form.getByRole("radio", { name: "Design", exact: true }).check();
    await form.getByRole("textbox", { name: "Role name" }).fill("Design lead");
    await form.getByRole("combobox", { name: "Account" }).click();
    await page
      .getByRole("option", { name: accounts[0]!.label, exact: true })
      .click();
    await form.getByRole("button", { name: "Start", exact: true }).click();
    await expect(
      panel.getByRole("button", { name: "Design lead", exact: true }),
    ).toBeVisible();
    await expect(
      panel.getByRole("button", { name: "Codex", exact: true }),
    ).toBeVisible();
    expect(await requests(page)).toEqual([
      {
        op: "agent.start",
        args: {
          project_id: teamProject.id,
          role: {
            key: expect.stringMatching(/^role-design-/),
            title: "Design lead",
          },
          client: "claude_code",
          account_id: mainAccount,
          cwd: { kind: "project" },
        },
      },
    ]);
  },
);

test(
  "opens the project agent's start form from Terminals",
  { tag: "@nightly-webkit" },
  async ({ page }) => {
    await openProject(page, "en", { single: true, singleOverview: "default" });
    await page.getByRole("tab", { name: "Terminals", exact: true }).click();
    const terminals = page.getByRole("tabpanel", { name: "Terminals" });
    await expect(
      terminals.getByRole("button", { name: /team mode/i }),
    ).toHaveCount(0);
    const start = terminals.getByRole("button", {
      name: "Start the agent",
      exact: true,
    });
    await expect(start).toHaveClass(/\bprimary\b/);
    await start.click();
    await expect(terminals.locator(".single-agent-start")).toBeVisible();
    expect(await requests(page)).toEqual([]);
  },
);

test(
  "offers a fresh role when the foreground account is unknown",
  { tag: "@nightly-webkit" },
  async ({ page }) => {
    await openProject(page, "en", { adoption: "resume", accountKnown: false });
    const row = page.locator(".roster-standalone");
    await row.getByRole("button", { name: "Make a role" }).click();
    await expect(row.getByRole("status")).toContainText("registered account");
    await expect(
      row.getByRole("button", { name: "Start a new role" }),
    ).toBeVisible();
    expect(await requests(page)).toEqual([]);
  },
);

test(
  "explains why Windows offers a fresh role",
  { tag: "@nightly-webkit" },
  async ({ page }) => {
    await openProject(page, "en", { windows: true });
    const row = page.locator(".roster-standalone");
    await row.getByRole("button", { name: "Make a role" }).click();
    await expect(row.getByRole("status")).toContainText("Windows");
    await expect(
      row.getByRole("button", { name: "Start a new role" }),
    ).toBeVisible();
    expect(await requests(page)).toEqual([]);
  },
);

test(
  "clears a failed adoption check when the observed hand session changes",
  { tag: "@nightly-webkit" },
  async ({ page }) => {
    await openProject(page, "en");
    const row = page.locator(".roster-standalone");
    const makeRole = row.getByRole("button", {
      name: "Make a role",
      exact: true,
    });
    const changes: Partial<HandSession>[] = [
      { session_id: conversationId },
      { transcript_path: "/sessions/standalone.jsonl" },
      { client: "codex" },
    ];
    for (const patch of changes) {
      await makeRole.click();
      await expect(
        row.getByRole("button", { name: "Start a new role" }),
      ).toBeVisible();
      await page.evaluate(
        (update) =>
          (
            window as unknown as {
              ADE_ADD_ROLE_UPDATE_HAND_SESSION: (
                patch: Partial<HandSession>,
              ) => void;
            }
          ).ADE_ADD_ROLE_UPDATE_HAND_SESSION(update),
        patch,
      );
      await expect(makeRole).toBeVisible();
      await expect(row.getByRole("status")).toHaveCount(0);
    }
    expect(await requests(page)).toEqual([]);
  },
);

test(
  "resumes a conversation from the terminal header in team mode",
  { tag: "@nightly-webkit" },
  async ({ page }) => {
    await openProject(page, "en", { adoption: "resume" });
    await page.getByRole("tab", { name: "Terminals", exact: true }).click();
    const terminals = page.getByRole("tabpanel", { name: "Terminals" });
    await terminals.getByRole("tab", { name: /Claude Code/ }).click();
    const header = terminals.locator(".role-tab-header[data-standalone]");
    await header
      .getByRole("button", { name: "Make a role", exact: true })
      .click();
    const form = page
      .getByRole("tabpanel", { name: "Agents" })
      .getByRole("form", { name: "Make a role" });
    await form
      .getByRole("textbox", { name: "Role name" })
      .fill("Terminal role");
    expect(await requests(page)).toEqual([]);
    await form
      .getByRole("checkbox", {
        name: "Stop the terminal even if the agent is still working",
      })
      .check();
    await form.getByRole("button", { name: "Resume as a role" }).click();
    await expect(
      page.getByRole("button", { name: "Terminal role", exact: true }),
    ).toBeVisible();
    expect(await requests(page)).toEqual([
      {
        op: "agent.start",
        args: expect.objectContaining({
          client: "claude_code",
          resume_from_session: expect.objectContaining({
            terminal_id: plainId,
            session_id: conversationId,
            confirm_stop: true,
          }),
        }),
      },
    ]);
  },
);

test(
  "has no team switch in the standalone terminal header in single mode",
  { tag: "@nightly-webkit" },
  async ({ page }) => {
    await openProject(page, "en", { single: true, adoption: "resume" });
    const terminals = page.getByRole("tabpanel", { name: "Terminals" });
    await terminals.getByRole("tab", { name: /Claude Code/ }).click();
    const header = terminals.locator(".role-tab-header[data-standalone]");
    await expect(header).toBeVisible();
    await expect(
      header.getByRole("button", { name: /team mode/i }),
    ).toHaveCount(0);
    expect(await requests(page)).toEqual([]);
  },
);

for (const width of [390, 1024, 1200, 1440, 3400]) {
  for (const language of ["ru", "en"] as const) {
    test(`shows the primary agent start on Terminals at ${width}px in ${language}`, async ({
      page,
    }, info) => {
      const ru = language === "ru";
      const term = ru ? "Терминалы" : "Terminals";
      await page.setViewportSize({ width, height: width === 390 ? 844 : 950 });
      await openProject(page, language, {
        single: true,
        singleOverview: "default",
      });
      await page.getByRole("tab", { name: term, exact: true }).click();
      await expectWindow(page, width);
      const panel = page.getByRole("tabpanel", { name: term });
      const start = panel.getByRole("button", {
        name: ru ? "Запустить агента" : "Start the agent",
        exact: true,
      });
      await expect(start).toBeVisible();
      await expect(start).toHaveClass(/\bprimary\b/);
      await expect(
        panel.getByRole("button", {
          name: ru ? /командный режим/ : /team mode/i,
        }),
      ).toHaveCount(0);
      await capture(page, info, "single-mode-primary-start");
    });

    test(`keeps the standalone terminal header steady at ${width}px in ${language}`, async ({
      page,
    }, info) => {
      const ru = language === "ru";
      await page.setViewportSize({ width, height: width === 390 ? 844 : 950 });
      await openProject(page, language, { standaloneOnly: true });
      await expectWindow(page, width);
      const cardAgent = page.locator(".project-item .project-item-state");
      const agentLabel = ru
        ? "Claude Code вне роли"
        : "Claude Code outside a role";
      if (width > 390) {
        await expect(cardAgent).toHaveText(agentLabel);
        await expect(cardAgent).toBeVisible();
        const branch = page.locator(".project-item .project-item-branch");
        await expect(branch).toHaveText("main");
        expect(
          await branch.evaluate((item) => item.scrollWidth),
        ).toBeLessThanOrEqual(
          await branch.evaluate((item) => item.clientWidth),
        );
      }

      const terminalTabs = page.locator(".terminal-tabs-row:visible");
      await expect(
        terminalTabs.getByRole("button", {
          name: ru ? "Добавить роль" : "Add role",
          exact: true,
        }),
      ).toBeVisible();
      const header = page.locator(".role-tab-header[data-standalone]");
      const standaloneText = ru ? "Вне роли проекта" : "Outside a project role";
      const makeRole = header.getByRole("button", {
        name: ru ? "Сделать ролью" : "Make a role",
        exact: true,
      });
      if (width === 390) {
        await expect(header.locator(".role-tab-state")).toHaveAttribute(
          "title",
          standaloneText,
        );
        await expect(
          header.locator(".role-tab-title > span.visually-hidden"),
        ).toHaveText(standaloneText);
        await expect(makeRole).toBeHidden();
        const more = header.getByRole("button", {
          name: ru ? "Ещё действия" : "More actions",
          exact: true,
        });
        await more.click();
        await expect(makeRole).toBeVisible();
        await more.click();
        await expect(makeRole).toBeHidden();
      } else {
        await expect(header.locator(".terminal-standalone")).toHaveText(
          standaloneText,
        );
        await expect(makeRole).toBeVisible();
      }
      const close = header.getByRole("button", {
        name: ru ? "Завершить терминал" : "Close terminal",
      });
      await header
        .getByRole("button", { name: ru ? "Диалог" : "Dialogue", exact: true })
        .click();
      const pane = page.locator(".role-view-dialogue:visible");
      await expect(pane).toContainText(
        ru ? "Записи сессии пока нет." : "There is no session record yet.",
      );
      await capture(page, info, "standalone-empty-dialogue");
      const before = await close.boundingBox();
      expect(before).not.toBeNull();

      await page.evaluate(() =>
        (
          window as unknown as { ADE_ADD_ROLE_EXCHANGE: () => void }
        ).ADE_ADD_ROLE_EXCHANGE(),
      );
      await expect(pane.getByRole("log")).toContainText("Yes, I'm here.");
      expect((await close.boundingBox())?.x).toBe(before?.x);
      await capture(page, info, "standalone-first-exchange");

      if (width === 390) {
        await page
          .getByRole("button", { name: ru ? "Все проекты" : "All projects" })
          .click();
        await expect(cardAgent).toHaveText(agentLabel);
        await expect(cardAgent).toBeVisible();
        await capture(page, info, "standalone-project-card");
      }
    });

    test(`offers a fresh role for an observed agent at ${width}px in ${language}`, async ({
      page,
    }, info) => {
      const ru = language === "ru";
      const panel = await openAgentsAt(page, width, language);
      const row = panel.locator(".roster-standalone");
      await expect(
        row.getByText(ru ? "Вне роли проекта" : "Outside a project role"),
      ).toBeVisible();
      await expect(row.locator(".agent-row-model")).toHaveText(
        "Claude Opus 5.5",
      );
      await capture(page, info, `ade-308-${width}-${language}-standalone-row`);
      await row
        .getByRole("button", { name: ru ? "Сделать ролью" : "Make a role" })
        .click();
      await expect(row.getByRole("status")).toContainText(
        ru ? "обычном терминале" : "plain terminal",
      );
      await expect(row.getByRole("status")).toContainText(
        ru
          ? "Можно запустить новую роль в Claude Code."
          : "You can start a new role in Claude Code.",
      );
      await expect(row.locator(".agent-row-adopt button")).toHaveCount(1);
      await expect(
        row.getByRole("button", { name: ru ? "Сделать ролью" : "Make a role" }),
      ).toHaveCount(0);
      expect(await requests(page)).toEqual([]);
      await capture(page, info, `ade-308-${width}-${language}-make-role`);
      await row
        .getByRole("button", {
          name: ru ? "Запустить новую роль" : "Start a new role",
        })
        .click();
      const form = panel.getByRole("form", {
        name: ru ? "Добавить роль" : "Add role",
      });
      await form
        .getByRole("radio", {
          name: ru ? "Разработка" : "Development",
          exact: true,
        })
        .check();
      await form
        .getByRole("textbox", { name: ru ? "Название роли" : "Role name" })
        .fill(ru ? "Разработчик" : "Developer");
      await capture(page, info, `ade-308-${width}-${language}-add-role`);
      expect(
        await page.evaluate(() => document.documentElement.scrollWidth),
      ).toBeLessThanOrEqual(width);
      await form
        .getByRole("button", { name: ru ? "Запустить" : "Start", exact: true })
        .click();
      await expect(
        panel.getByRole("button", {
          name: ru ? "Разработчик" : "Developer",
          exact: true,
        }),
      ).toBeVisible();
      await expect(row).toBeVisible();
      expect(await requests(page)).toMatchObject([
        {
          args: { role: { key: expect.stringMatching(/^role-development-/) } },
        },
      ]);
      expect(await requests(page)).toEqual([
        {
          op: "agent.start",
          args: expect.objectContaining({
            client: "claude_code",
            model,
            account_id: mainAccount,
          }),
        },
      ]);
    });

    for (const adoption of ["resume", "fresh"] as const) {
      test(`adopts a ${adoption} session at ${width}px in ${language}`, async ({
        page,
      }, info) => {
        const ru = language === "ru";
        const panel = await openAgentsAt(page, width, language, adoption);
        const row = panel.locator(".roster-standalone");
        const action = ru ? "Сделать ролью" : "Make a role";
        const roleName = ru ? "Дизайнер" : "Designer";
        await row.getByRole("button", { name: action }).click();
        const form = panel.getByRole("form", { name: action });
        if (adoption === "fresh") {
          await expect(form).toContainText(
            ru
              ? "adehq не нашёл в этом терминале диалог, который можно продолжить."
              : "adehq found no conversation it can continue in this terminal.",
          );
        }
        await form
          .getByRole("radio", { name: ru ? "Дизайн" : "Design", exact: true })
          .check();
        await form
          .getByRole("textbox", { name: ru ? "Название роли" : "Role name" })
          .fill(roleName);
        const submit = form.getByRole("button", {
          name:
            adoption === "fresh"
              ? ru
                ? "Запустить новую роль"
                : "Start a new role"
              : ru
                ? "Продолжить в роли"
                : "Resume as a role",
          exact: true,
        });
        const confirm = form.getByRole("checkbox", {
          name: ru
            ? "Остановить терминал, даже если агент ещё работает"
            : "Stop the terminal even if the agent is still working",
        });
        await expect(confirm).not.toBeChecked();
        await expect(confirm).toHaveAccessibleDescription(
          ru
            ? /Без галочки терминал продолжит работу/
            : /keep the terminal running/,
        );
        await capture(
          page,
          info,
          `ade-308-${width}-${language}-${adoption}-role`,
        );
        expect(
          await page.evaluate(() => document.documentElement.scrollWidth),
        ).toBeLessThanOrEqual(width);
        await submit.click();
        expect(await requests(page)).toEqual([]);
        await confirm.check();
        await submit.click();
        await expect(
          panel.getByRole("button", { name: roleName, exact: true }),
        ).toBeVisible();
        await expect(row).toHaveCount(0);
        expect(await requests(page)).toEqual([
          {
            op: "agent.start",
            args: {
              project_id: teamProject.id,
              role: {
                key: expect.stringMatching(/^role-design-/),
                title: roleName,
              },
              client: "claude_code",
              resume_from_session: {
                terminal_id: plainId,
                expect_generation: terminals.find(
                  ({ id }) => id === workerTerminal,
                )!.generation,
                session_id: adoption === "resume" ? conversationId : null,
                confirm_stop: true,
              },
            },
          },
        ]);
      });
    }
  }
}

const catalogs = { en, ru: russian };

test(
  "ADE-938 single-agent limits keep the same SVG fills on a new reading",
  {
    tag: "@nightly-webkit",
  },
  async ({ page }) => {
    await page.setViewportSize({ width: 1200, height: 800 });
    await openProject(page, "en", { single: true, singleOverview: "default" });
    const limits = page.locator('[data-block="agent-limits"]');
    const fills = limits.locator(".ov-limit-fill");
    await expect(fills).toHaveCount(2);
    const original = await fills.elementHandles();
    await page.evaluate((accountId) => {
      (
        window as unknown as {
          ADE_ADD_ROLE_UPDATE_LIMIT: (id: string, percent: number) => void;
        }
      ).ADE_ADD_ROLE_UPDATE_LIMIT(accountId, 21);
    }, mainAccount);
    await expect(limits.locator(".ov-limit-value").first()).toHaveText("79%");
    expect(
      await fills.evaluateAll(
        (nodes, before) =>
          nodes.length === before.length &&
          nodes.every((node, index) => node === before[index]),
        original,
      ),
      "a new single-agent reading keeps the original fill elements",
    ).toBe(true);
  },
);

test(
  "the single-agent ring gets smaller and changes colour as quota runs out",
  {
    tag: "@nightly-webkit",
  },
  async ({ page }) => {
    await page.setViewportSize({ width: 390, height: 844 });
    await openProject(page, "en", { single: true, singleOverview: "default" });
    const window = page
      .locator('[data-block="agent-limits"] .ov-limit-window')
      .first();
    const fill = window.locator(".ov-limit-fill");
    const value = window.locator(".ov-limit-value");
    const colours = new Set<string>();

    for (const [used, left, level] of [
      [0, 100, "calm"],
      [75, 25, "warn"],
      [99, 1, "danger"],
    ] as const) {
      await page.evaluate(
        ({ accountId, used }) => {
          (
            globalThis as unknown as {
              ADE_ADD_ROLE_UPDATE_LIMIT: (id: string, percent: number) => void;
            }
          ).ADE_ADD_ROLE_UPDATE_LIMIT(accountId, used);
        },
        { accountId: mainAccount, used },
      );
      await expect(window).toHaveAttribute("data-level", level);
      await expect(window).toHaveAttribute(
        "title",
        new RegExp(`\\b${left}% left\\b`),
      );
      await expect(fill).toHaveAttribute("stroke-dasharray", `${left} 100`);
      await expect(value).toHaveText(`${left}%`);
      colours.add(
        await fill.evaluate((circle) => getComputedStyle(circle).stroke),
      );
    }

    expect(colours.size).toBe(3);
  },
);

// ADE-631 (accounts.md 3.1): the client has accounts and none is the default. The overview said that
// there is no account, and the person went to add one that is there.
for (const language of ["ru", "en"] as const)
  test(`single-agent overview without a default account says so, in ${language}`, async ({
    page,
  }, info) => {
    await page.setViewportSize({ width: 390, height: 844 });
    await openProject(page, language, {
      single: true,
      singleOverview: "no-default",
    });
    const { core, terminal } = catalogs[language];
    const limits = page.locator('[data-block="agent-limits"]');
    await expect(limits.getByText(core.noDefaultAccount)).toBeVisible();
    await expect(
      limits.getByRole("link", { name: terminal.single.limitsSettings }),
    ).toBeVisible();
    expect(
      await page.evaluate(() => document.documentElement.scrollWidth),
    ).toBeLessThanOrEqual(390);
    await capture(page, info, `ade-631-overview-${language}-390`);
  });

for (const width of [390, 1024, 1200, 1440, 2576]) {
  for (const language of ["ru", "en"] as const) {
    const ru = language === "ru";
    for (const scenario of ["default", "missing", "hand"] as const) {
      test(`single-agent overview, ${scenario}, at ${width}px in ${language}`, async ({
        page,
      }, info) => {
        await page.setViewportSize({
          width,
          height: width === 390 ? 844 : 950,
        });
        await openProject(page, language, {
          single: true,
          singleOverview: scenario,
          adoption: scenario === "hand" ? "resume" : undefined,
        });
        await expectWindow(page, width);
        const overview = page.getByRole("tabpanel", {
          name: ru ? "Обзор" : "Overview",
        });
        const limits = overview.locator('[data-block="agent-limits"]');
        const mode = overview.getByRole("link", {
          name: ru ? "Собрать команду" : "Build a team",
        });
        await expect(
          overview.getByText(ru ? "Режим: один агент" : "Mode: one agent"),
        ).toBeVisible();
        await expect(mode).toBeVisible();
        await expect(mode).toHaveClass("quiet role-tab-team");

        if (scenario === "missing") {
          await expect(
            limits.getByText(
              ru
                ? "Нет аккаунта для Claude Code."
                : "No account for Claude Code.",
            ),
          ).toBeVisible();
          await expect(
            limits.getByRole("link", {
              name: ru ? "Настройки аккаунтов" : "Account settings",
            }),
          ).toHaveAttribute("href", /[?&]settings=accounts/);
        } else {
          await expect(
            limits.getByText(accounts[0]!.label, { exact: true }),
          ).toBeVisible();
          await expect(limits.locator(".ov-limit-value")).toHaveText([
            /80\s*%/,
            /35\s*%/,
          ]);
        }

        if (width === 2576 && scenario === "default") {
          // The limits content stays at its intrinsic height when a tall CI
          // card expands the grid area next to it.
          const ci = overview.locator('[data-block="ci"]');
          await expect(ci).toBeVisible();
          await ci.evaluate((cell) => {
            cell.style.minBlockSize = "480px";
          });
          const limitsBottom = await limits.evaluate(
            (cell) => cell.getBoundingClientRect().bottom,
          );
          const ciBottom = await ci.evaluate((cell) => {
            const bottom = cell.getBoundingClientRect().bottom;
            cell.style.removeProperty("min-block-size");
            return bottom;
          });
          expect(limitsBottom).toBeLessThan(ciBottom);
        }

        if (scenario === "hand") {
          const agent = overview.locator(".single-agent-card");
          const adopt = agent.getByRole("button", {
            name: ru ? "Сделать агентом" : "Make it the project agent",
          });
          const terminal = agent.getByRole("button", {
            name: ru
              ? "Открыть терминал «Claude Code»"
              : "Open terminal “Claude Code”",
          });
          await expect(
            agent.getByText(
              ru
                ? "Claude Code запущен вручную"
                : "Claude Code started by hand",
              { exact: true },
            ),
          ).toBeVisible();
          await expect(adopt).toBeEnabled();
          await expect(terminal).toBeEnabled();
          await capture(page, info, `ade-315-${scenario}-${width}-${language}`);
          if (width > 390) {
            await expect(
              page.locator(".project-item .project-item-state"),
            ).toHaveText(
              ru
                ? "Claude Code запущен вручную"
                : "Claude Code started by hand",
            );
          }
          await terminal.click();
          await expect(
            page.getByRole("tab", { name: /Claude Code/, selected: true }),
          ).toBeVisible();
          const handText = ru ? "Запущен вручную" : "Started by hand";
          if (width === 390) {
            const standalone = page.locator(
              ".role-tab-header[data-standalone]",
            );
            await expect(standalone.locator(".role-tab-state")).toHaveAttribute(
              "title",
              handText,
            );
            await expect(
              standalone.locator(".role-tab-title > span.visually-hidden"),
            ).toHaveText(handText);
          } else {
            await expect(
              page.locator(
                ".role-tab-header[data-standalone] .terminal-standalone",
              ),
            ).toHaveText(handText);
          }
          await capture(page, info, `ade-318-terminal-${width}-${language}`);
          await page
            .getByRole("tab", {
              name: ru ? "Обзор" : "Overview",
              exact: true,
            })
            .click();
          await adopt.click();
          await expect(
            agent.getByText(
              ru
                ? "Терминал остановится, а агент проекта продолжит диалог."
                : "The terminal will stop, and the project agent will resume the conversation.",
              { exact: true },
            ),
          ).toBeVisible();
          await capture(page, info, `ade-318-adoption-${width}-${language}`);
          if (width === 1440) {
            await agent.getByRole("checkbox").check();
            await adopt.click();
            await expect(agent.locator(".role-tab-header")).toBeVisible();
            expect(await requests(page)).toEqual([
              {
                op: "agent.start",
                args: expect.objectContaining({
                  role: { key: "agent", title: expect.any(String) },
                  client: "claude_code",
                  resume_from_session: {
                    terminal_id: plainId,
                    expect_generation: plainGeneration,
                    session_id: conversationId,
                    confirm_stop: true,
                  },
                }),
              },
            ]);
            await expect(
              page.getByRole("tab", {
                name: ru ? "Агенты" : "Agents",
                exact: true,
              }),
            ).toHaveCount(0);
          }
        } else {
          await capture(page, info, `ade-315-${scenario}-${width}-${language}`);
          if (width === 1440 && scenario === "default") {
            await mode.click();
            const settings = page.getByRole("tabpanel", {
              name: ru ? "Настройки" : "Settings",
            });
            const modeSwitch = settings
              .locator(".control-project-mode")
              .getByRole("combobox");
            await expect(modeSwitch).toBeVisible();
            await modeSwitch.click();
            await expect(
              page.getByRole("option", { name: ru ? /^Команда/ : /^Team/ }),
            ).toBeVisible();
            expect(await requests(page)).toEqual([]);
          }
        }
      });
    }
  }
}

const missingConversation = {
  single: {
    ru: "Не нашли диалог этого агента в обычном терминале. Продолжить его не получится. Можно начать новую сессию в Claude Code.",
    en: "We couldn’t find a conversation to continue from this plain terminal. You can start a new session in Claude Code.",
  },
  team: {
    ru: "Не нашли диалог этого агента в обычном терминале. Продолжить его в роли не получится. Можно запустить новую роль в Claude Code.",
    en: "We couldn’t find a conversation to continue from this plain terminal. You can start a new role in Claude Code.",
  },
};

for (const mode of ["single", "team"] as const) {
  for (const language of ["ru", "en"] as const) {
    for (const width of [390, 1024, 1200, 1440]) {
      test(`says why the conversation cannot be continued in ${mode} mode at ${width}px in ${language}`, async ({
        page,
      }, info) => {
        const ru = language === "ru";
        await page.setViewportSize({
          width,
          height: width === 390 ? 844 : 950,
        });
        await openProject(
          page,
          language,
          mode === "single" ? { single: true, singleOverview: "hand" } : {},
        );
        await expectWindow(page, width);
        const agent = page.locator(
          mode === "single" ? ".single-agent-card" : ".roster-standalone",
        );
        await agent
          .getByRole("button", {
            name:
              mode === "single"
                ? ru
                  ? "Сделать агентом"
                  : "Make it the project agent"
                : ru
                  ? "Сделать ролью"
                  : "Make a role",
          })
          .click();
        const reason = agent.getByRole("status");
        await expect(reason).toHaveText(missingConversation[mode][language]);
        await reason.scrollIntoViewIfNeeded();
        await capture(page, info, `ade-412-${mode}-${language}-${width}`);
        expect(
          await page.evaluate(() => document.documentElement.scrollWidth),
        ).toBeLessThanOrEqual(width);
        expect(await requests(page)).toEqual([]);
      });
    }
  }
}

for (const language of ["ru", "en"] as const) {
  test(
    `offers a new session from the single-agent overview in ${language}`,
    { tag: "@nightly-webkit" },
    async ({ page }) => {
      const ru = language === "ru";
      await openProject(page, language, {
        single: true,
        singleOverview: "hand",
        accountKnown: false,
      });
      const agent = page.locator(".single-agent-card");
      await agent
        .getByRole("button", {
          name: ru ? "Сделать агентом" : "Make it the project agent",
        })
        .click();
      await expect(agent.getByRole("status")).toContainText(
        ru
          ? "Можно начать новую сессию в Claude Code."
          : "You can start a new session in Claude Code.",
      );
    },
  );

  test(
    `confirms a fresh adoption for the project agent in ${language}`,
    { tag: "@nightly-webkit" },
    async ({ page }) => {
      const ru = language === "ru";
      await openProject(page, language, {
        single: true,
        singleOverview: "hand",
        adoption: "fresh",
      });
      const agent = page.locator(".single-agent-card");
      await agent
        .getByRole("button", {
          name: ru ? "Сделать агентом" : "Make it the project agent",
        })
        .click();
      await expect(
        agent.getByText(
          ru
            ? "Терминал остановится, а агент проекта начнёт новую сессию в Claude Code с тем же аккаунтом и в той же папке."
            : "The terminal will stop and the project agent will start a new Claude Code session with the same account and folder.",
          { exact: true },
        ),
      ).toBeVisible();
    },
  );

  test(`the owner without role control confirms a team switch in ${language}`, async ({
    page,
  }, info) => {
    const ru = language === "ru";
    const overviewName = ru ? "Обзор" : "Overview";
    const settingsName = ru ? "Настройки" : "Settings";
    await page.setViewportSize({ width: 390, height: 844 });
    // This fixture has an owner connection and no negotiated role control.
    await openProject(page, language, { single: true });
    await page.getByRole("tab", { name: settingsName, exact: true }).click();
    const settings = page.getByRole("tabpanel", { name: settingsName });
    await expect(settings).toBeVisible();
    await expect(settings.locator(".control-project-mode")).toHaveCount(0);

    await page.getByRole("tab", { name: overviewName, exact: true }).click();
    const overview = page.getByRole("tabpanel", { name: overviewName });
    const team = overview.getByRole("button", {
      name: ru ? "Собрать команду" : "Build a team",
      exact: true,
    });
    const confirmation = overview.getByRole("group", {
      name: ru ? "Перейти в командный режим?" : "Switch to team mode?",
      exact: true,
    });
    const agents = page.getByRole("tab", {
      name: ru ? "Агенты" : "Agents",
      exact: true,
    });
    await expect(team).toHaveClass(/\bquiet\b/);
    const limitBlock = overview.locator('[data-block="agent-limits"]');
    await expect(overview.locator(".role-tab-account dd")).toHaveText(
      codexLabel,
    );
    await expect(limitBlock.locator(".ov-limit-name")).toHaveText(codexLabel);
    await expect(limitBlock.locator(".ov-limit-value")).toHaveText([
      /66\s*%/,
      /28\s*%/,
    ]);
    await team.click();
    await expect(confirmation).toBeVisible();
    await expect(agents).toHaveCount(0);
    expect(await requests(page)).toEqual([]);
    await confirmation
      .getByRole("button", { name: ru ? "Отмена" : "Cancel", exact: true })
      .click();
    await expect(confirmation).toHaveCount(0);
    await expect(team).toBeFocused();
    await expect(agents).toHaveCount(0);
    expect(await requests(page)).toEqual([]);

    await team.click();
    for (const width of [390, 1200, 1440, 1024]) {
      await page.setViewportSize({ width, height: width === 390 ? 844 : 950 });
      await expectWindow(page, width);
      await capture(page, info, `ade-315-owner-team-${width}-${language}`);
      if (width === 390) {
        await shot(limitBlock, {
          path: info.outputPath(`ade-318-owner-limits-390-${language}.png`),
          animations: "disabled",
        });
      }
    }
    await confirmation
      .getByRole("button", {
        name: ru ? "Перейти в командный режим" : "Switch to team mode",
        exact: true,
      })
      .click();
    await expect(agents).toBeVisible();
    expect(await requests(page)).toEqual([
      {
        op: "settings.set",
        args: { id: "agent_mode", value: "team", project_id: teamProject.id },
      },
    ]);
  });
}

test(
  "a managed account plan supplies the first-start limits",
  { tag: "@nightly-webkit" },
  async ({ page }) => {
    await openProject(page, "en", { single: true, singleOverview: "plan" });
    const limits = page.locator('[data-block="agent-limits"]');
    await expect(
      limits.getByText(accounts[1]!.label, { exact: true }),
    ).toBeVisible();
    await expect(
      limits.getByText(accounts[0]!.label, { exact: true }),
    ).toHaveCount(0);
    await expect(limits.locator(".ov-limit-value")).toHaveCount(2);
    await page
      .getByRole("button", { name: "Start the agent", exact: true })
      .click();
    await expect(
      page
        .locator(".single-agent-start")
        .getByRole("combobox", { name: "Account" }),
    ).toContainText(accounts[1]!.label);
  },
);

// ADE-620: the row above the form says what the plan starts, and the page around both keeps the
// client that the person picks.
test(
  "the project agent's start keeps the client picked beside the plan",
  { tag: "@nightly-webkit" },
  async ({ page }) => {
    await openProject(page, "en", { single: true, singleOverview: "plan" });
    await expect(page.locator(".single-agent-row-client")).toHaveText(
      "Claude Code · Claude Opus 5.5",
    );
    await page
      .getByRole("button", { name: "Start the agent", exact: true })
      .click();
    const form = page.locator(".single-agent-start");
    const client = form.getByRole("combobox", {
      name: "Agent program",
      exact: true,
    });
    await expect(client).toHaveText("Automatic");
    await client.click();
    await page
      .getByRole("option", { name: "Claude Code", exact: true })
      .click();
    await expect(client).toHaveText("Claude Code");
    await expect(
      form.getByText("adehq picks the model: Claude Opus 5.5.", {
        exact: true,
      }),
    ).toBeVisible();
    await form.locator('button[type="submit"]').click();
    await expect.poll(() => requests(page)).toHaveLength(1);
    expect(await requests(page)).toMatchObject([
      {
        op: "agent.start",
        args: {
          client: "claude_code",
          client_chosen: true,
          expect_account_id: accounts[1]!.id,
        },
      },
    ]);
  },
);

for (const width of [390, 1024, 1200, 1440]) {
  for (const language of ["ru", "en"] as const) {
    test(`single-agent terminal entry points at ${width}px in ${language}`, async ({
      page,
    }, info) => {
      const ru = language === "ru";
      const term = ru ? "Терминалы" : "Terminals";
      await page.setViewportSize({ width, height: width === 390 ? 844 : 950 });
      await openProject(page, language, {
        single: true,
        singleOverview: "default",
      });
      await page.getByRole("tab", { name: term, exact: true }).click();
      await expectWindow(page, width);

      const panel = page.getByRole("tabpanel", { name: term });
      const start = panel.getByRole("button", {
        name: ru ? "Запустить агента" : "Start the agent",
        exact: true,
      });
      await expect(start).toHaveClass(/\bprimary\b/);
      await expect(
        panel.getByRole("button", {
          name: ru ? /командный режим/ : /team mode/i,
        }),
      ).toHaveCount(0);
      await capture(page, info, `ade-315-terminals-${width}-${language}`);
      await start.click();
      const form = panel.locator(".single-agent-start");
      await expect(form).toBeVisible();
      await expect(
        form.getByRole("combobox", {
          name: ru ? "Программа агента" : "Agent program",
        }),
      ).toBeVisible();
      await expect(
        form.getByRole("combobox", { name: ru ? "Аккаунт" : "Account" }),
      ).toBeVisible();

      const separate = panel.getByRole("button", {
        name: ru ? "Терминал с агентом" : "Terminal with an agent",
      });
      await separate.click();
      await expect(
        page.getByRole("button", {
          name: ru
            ? "Запустить Claude Code отдельно от агента проекта"
            : "Start Claude Code as a separate agent",
        }),
      ).toBeVisible();
      await capture(page, info, `ade-315-terminals-menu-${width}-${language}`);
    });
  }
}

const sandboxReasons = {
  sandbox_launcher_pending: {
    ru: "Запуск в песочнице рабочей копии пока недоступен на Linux.",
    en: "The worktree sandbox launcher is not available on Linux yet.",
  },
  sandbox_windows_unavailable: {
    ru: "Песочница рабочей копии пока недоступна на Windows.",
    en: "Worktree sandboxing is not available on Windows yet.",
  },
  sandbox_macos_unavailable: {
    ru: "Песочница рабочей копии пока недоступна на macOS.",
    en: "Worktree sandboxing is not available on macOS yet.",
  },
  bubblewrap_missing: {
    ru: "Для запуска в песочнице нужен Bubblewrap (bwrap). Установите Bubblewrap или выключите песочницу.",
    en: "Worktree sandbox could not start because Bubblewrap (bwrap) is missing. Install Bubblewrap or choose Off.",
  },
  sandbox_setup_failed: {
    ru: "Песочница не запускается на этом компьютере. Чаще всего система не разрешает bwrap создавать «user namespaces». Найдите в справке системы, как это разрешить, или попросите администратора. Песочницу можно и выключить.",
    en: "The sandbox does not start on this computer. Most often the system does not let bwrap create “user namespaces”. Look up in the system's documentation how to allow it, or ask the administrator. You can also turn the sandbox off.",
  },
};
const linkedWorktreeHint = {
  ru: "Песочница работает только в отдельном worktree. Выберите его в поле «Рабочая папка агента».",
  en: "The sandbox works only in a separate worktree. Choose one in Agent working directory.",
};
const sandboxChoice = {
  ru: { off: "Выключено", on: "Включено" },
  en: { off: "Off", on: "On" },
};

/** Checks the sandbox field's items in its open list, then leaves the field. */
async function whileOpen(sandbox: Locator, check: () => Promise<void>) {
  await sandbox.click();
  await check();
  await sandbox.press("Escape");
  await expect(sandbox).toHaveAttribute("aria-expanded", "false");
  await sandbox.blur();
}

function agentStartCalls(page: Page) {
  return page.evaluate(
    () =>
      (window as Window & { ADE_ADD_ROLE_AGENT_START_CALLS?: unknown[] })
        .ADE_ADD_ROLE_AGENT_START_CALLS,
  );
}

async function openSingleAgentSandbox(
  page: Page,
  language: "ru" | "en",
  capability: WorktreeSandbox,
) {
  const ru = language === "ru";
  await openProject(page, language, {
    single: true,
    singleOverview: "default",
    worktreeSandbox: capability,
  });
  const terminals = ru ? "Терминалы" : "Terminals";
  await page.getByRole("tab", { name: terminals, exact: true }).click();
  const panel = page.getByRole("tabpanel", { name: terminals });
  await panel
    .getByRole("button", {
      name: ru ? "Запустить агента" : "Start the agent",
      exact: true,
    })
    .click();

  const form = panel.locator(".single-agent-start");
  const sandbox = form.getByRole("combobox", {
    name: ru ? "Песочница рабочей копии" : "Worktree sandbox",
    exact: true,
  });
  const checkout = form.getByRole("combobox", {
    name: ru ? "Рабочая папка агента" : "Agent working directory",
    exact: true,
  });
  const submit = form.getByRole("button", {
    name: ru ? "Запустить Claude Code" : "Start Claude Code",
    exact: true,
  });
  await expect(form).toBeVisible();
  await expect(sandbox).toBeVisible();
  await expect(sandbox).toBeEnabled();
  const choice = sandboxChoice[language];
  await expect(sandbox).toHaveText(choice.off);
  const items = form.locator(".worktree-sandbox-field").getByRole("option");
  const on = items.and(
    page.getByRole("option", { name: choice.on, exact: true }),
  );
  await whileOpen(sandbox, async () => {
    await expect(items).toHaveText([choice.off, choice.on]);
    await expect(
      items.and(page.getByRole("option", { selected: true })),
    ).toHaveText(choice.off);
  });
  await expect(checkout).toHaveText(
    ru ? "Основная папка проекта" : "Main project checkout",
  );
  await expect(submit).toBeEnabled();
  expect(await agentStartCalls(page)).toEqual([]);
  return { panel, form, sandbox, on, checkout, submit };
}

const singleAgentSandboxAccount = accounts.find(
  ({ id }) => id === mainAccount,
)!;
const singleAgentStart = {
  project_id: teamProject.id,
  role: { key: "agent", title: "Agent" },
  client: "claude_code",
  expect_account_id: singleAgentSandboxAccount.id,
} satisfies Partial<Args<"agent.start">>;

test(
  "single agent starts in the project checkout with the sandbox off by default",
  { tag: "@nightly-webkit" },
  async ({ page }) => {
    const { panel, form, sandbox, on, submit } = await openSingleAgentSandbox(
      page,
      "en",
      {
        available: true,
      },
    );
    await whileOpen(sandbox, () => expect(on).toBeEnabled());
    await expect(
      form.getByRole("combobox", { name: "Account", exact: true }),
    ).toHaveText(
      en.terminal.single.launchOrderAccount(singleAgentSandboxAccount.label),
    );
    await submit.click();
    await expect(panel.locator(".role-tab-header")).toBeVisible();
    await expect(panel.locator(".worktree-sandbox-mark")).toHaveCount(0);
    expect(await agentStartCalls(page)).toEqual([
      { ...singleAgentStart, cwd: { kind: "project" } },
    ]);
  },
);

test(
  "single agent waits for a linked checkout before sending a sandboxed start",
  { tag: "@nightly-webkit" },
  async ({ page }) => {
    const { panel, form, sandbox, on, checkout, submit } =
      await openSingleAgentSandbox(page, "en", { available: true });
    await sandbox.click();
    await expect(on).toBeEnabled();
    await on.click();
    await expect(sandbox).toHaveText(sandboxChoice.en.on);
    const hint = linkedWorktreeHint.en;
    await expect(sandbox).toHaveAccessibleDescription(hint);
    await expect(form.getByText(hint, { exact: true })).toBeVisible();
    await expect(submit).toBeDisabled();
    expect(await agentStartCalls(page)).toEqual([]);

    await checkout.click();
    await page
      .getByRole("option", { name: singleAgentWorktree.path, exact: true })
      .click();
    await expect(checkout).toHaveText(singleAgentWorktree.path);
    await expect(form.getByText(hint, { exact: true })).toHaveCount(0);
    await expect(submit).toBeEnabled();
    await expect(
      form.getByRole("combobox", { name: "Account", exact: true }),
    ).toHaveText(
      en.terminal.single.launchOrderAccount(singleAgentSandboxAccount.label),
    );
    await submit.click();
    await expect(panel.locator(".role-tab-header")).toBeVisible();
    await expect(panel.getByText("Sandboxed", { exact: true })).toBeVisible();
    expect(await agentStartCalls(page)).toEqual([
      {
        ...singleAgentStart,
        cwd: { kind: "worktree", worktree_id: singleAgentWorktree.id },
        sandbox: "worktree",
      },
    ]);
  },
);

for (const language of ["ru", "en"] as const) {
  for (const reason of [
    "sandbox_windows_unavailable",
    "sandbox_macos_unavailable",
    "bubblewrap_missing",
    "sandbox_setup_failed",
  ] as const) {
    test(`single-agent sandbox shows ${reason} in ${language}`, async ({
      page,
    }, info) => {
      const { form, sandbox, on } = await openSingleAgentSandbox(
        page,
        language,
        {
          available: false,
          reason,
        },
      );
      await whileOpen(sandbox, () => expect(on).toBeDisabled());
      const hint = sandboxReasons[reason][language];
      await expect(sandbox).toHaveAccessibleDescription(hint);
      await expect(form.getByText(hint, { exact: true })).toBeVisible();
      expect(await agentStartCalls(page)).toEqual([]);
      const frame =
        reason === "bubblewrap_missing"
          ? "bubblewrap-missing"
          : reason === "sandbox_setup_failed"
            ? "setup-failed"
            : undefined;
      if (!frame) return;
      for (const width of [390, 1024, 1200, 1440]) {
        await page.setViewportSize({
          width,
          height: width === 390 ? 844 : 950,
        });
        await form.locator(".worktree-sandbox-field").scrollIntoViewIfNeeded();
        await capture(page, info, `ade-422-${frame}-${language}-${width}`);
      }
    });
  }

  for (const width of [390, 1024, 1200, 1440]) {
    for (const available of [true, false]) {
      const state = available ? "needs-worktree" : "unavailable";
      test(`single-agent sandbox ${state} at ${width}px in ${language}`, async ({
        page,
      }, info) => {
        await page.setViewportSize({
          width,
          height: width === 390 ? 844 : 950,
        });
        const reason = "sandbox_launcher_pending";
        const { form, sandbox, on, submit } = await openSingleAgentSandbox(
          page,
          language,
          available ? { available } : { available, reason },
        );
        const hint = available
          ? linkedWorktreeHint[language]
          : sandboxReasons[reason][language];
        if (available) {
          await sandbox.click();
          await expect(on).toBeEnabled();
          await on.click();
          await expect(sandbox).toHaveText(sandboxChoice[language].on);
          await expect(submit).toBeDisabled();
        } else {
          await whileOpen(sandbox, () => expect(on).toBeDisabled());
        }
        await expect(sandbox).toHaveAccessibleDescription(hint);
        const message = form.getByText(hint, { exact: true });
        await expect(message).toBeVisible();
        expect(await agentStartCalls(page)).toEqual([]);

        if (width >= 1024) {
          const rail = page.locator(".shell > .rail");
          await expect(rail).toBeVisible();
          await expect(
            rail.locator(".project-item-counts .project-item-figure").first(),
          ).toHaveText("1");
          await expect(
            page.locator(
              width === 1024 ? ".topbar-menu" : ".workspace > .sections",
            ),
          ).toBeVisible();
        }
        await page.evaluate(() => document.fonts.ready);
        const field = form.locator(".worktree-sandbox-field");
        await field.scrollIntoViewIfNeeded();
        await expect(field).toBeInViewport({ ratio: 1 });
        await expect(sandbox).toBeInViewport({ ratio: 1 });
        await expect(message).toBeInViewport({ ratio: 1 });
        await expect(message).toHaveCSS("overflow-wrap", "normal");
        await expect(message).toHaveCSS("word-break", "normal");
        expect(
          await message.evaluate((node) => node.scrollWidth),
        ).toBeLessThanOrEqual(
          await message.evaluate((node) => node.clientWidth),
        );
        expect(
          await form.evaluate((node) => node.scrollWidth <= node.clientWidth),
        ).toBe(true);
        expect(
          await field.evaluate((node) => node.scrollWidth <= node.clientWidth),
        ).toBe(true);
        if (width >= 1024) {
          for (const selector of [".pane", ".pane .project-body"]) {
            expect(
              await page
                .locator(selector)
                .evaluate((node) => node.scrollWidth <= node.clientWidth),
              selector,
            ).toBe(true);
          }
        }
        expect(
          await page.evaluate(() => document.documentElement.scrollWidth),
        ).toBeLessThanOrEqual(width);
        await capture(
          page,
          info,
          `ade-409-single-sandbox-${state}-${width}-${language}`,
        );
      });
    }
  }
}

// An answer about extra charges does not make adehq take a token, so the form says the same after it.
for (const token of ["unknown", "none"] as const)
  test(`@chromium the PM form names the only account by its token, extra charges ${token}`, async ({
    page,
  }, info) => {
    await page.setViewportSize({ width: 1200, height: 900 });
    await openProject(page, "ru", { singleOverview: "hand", token });
    await page
      .getByRole("button", { name: "Добавить ПМ", exact: true })
      .click();
    const form = page.getByRole("form", { name: "Добавить роль", exact: true });
    const field = form.getByRole("combobox", { name: "Аккаунт", exact: true });
    await expect(field).toHaveText("Выберите аккаунт");
    await expect(
      form.getByText(
        "Аккаунт «Claude 1» подключён по токену, и adehq не видит, чья это подписка, поэтому не выбирает его сам.",
        { exact: true },
      ),
    ).toBeVisible();
    await expect(form).not.toContainText("нет аккаунта с запасом");
    await field.scrollIntoViewIfNeeded();
    await capture(page, info, `token-pm-form-${token}`);

    // Without a choice the press says what is missing, and starts nobody.
    const press = form.getByRole("button", { name: "Запустить", exact: true });
    await press.click();
    await expect(form.getByRole("alert")).toHaveText("Выберите аккаунт.");
    await field.click();
    await form.getByRole("option", { name: /Claude 1/ }).click();
    await press.click();
    const starts = async () =>
      ((await requests(page)) as { op: string; args: unknown }[]).filter(
        ({ op }) => op === "agent.start",
      );
    await expect.poll(async () => (await starts()).length).toBe(1);
    expect((await starts())[0]?.args).toMatchObject({
      role: { key: "pm" },
      account_id: mainAccount,
    });
  });

test(
  "the PM form opens with an editable English first task in the Russian interface",
  {
    annotation: {
      type: "why-engines",
      description:
        "The brief requires the editable first task in Chromium and in the WebKit engine used by the desktop shell.",
    },
  },
  async ({ page, context }, info) => {
    await page.setViewportSize({ width: 800, height: 600 });
    await openProject(page, "ru", { singleOverview: "hand" });
    await page
      .getByRole("button", { name: "Добавить ПМ", exact: true })
      .click();
    const form = page.getByRole("form", { name: "Добавить роль", exact: true });
    const task = form.getByLabel("Первое задание", { exact: true });
    await expect(task).toHaveValue(/^You are this project's PM in adehq/);
    await expect(task).not.toHaveValue(/\p{Script=Cyrillic}/u);
    await expect(
      form.getByRole("combobox", { name: "Язык общения с вами", exact: true }),
    ).toHaveText("Русский, как в интерфейсе");
    await capture(page, info, "ade-925-pm-ru-800");
    await page.setViewportSize({ width: 390, height: 844 });
    await expect(task).toBeVisible();
    await capture(page, info, "ade-925-pm-ru-390");
    await page.setViewportSize({ width: 800, height: 600 });
    await task.fill("  Проверьте эту форму.  ");
    await expect(task).toHaveValue("  Проверьте эту форму.  ");
    await form.getByRole("button", { name: "Запустить", exact: true }).click();
    await expect
      .poll(() => requests(page))
      .toEqual(
        expect.arrayContaining([
          expect.objectContaining({
            op: "agent.start",
            args: expect.objectContaining({ prompt: "Проверьте эту форму." }),
          }),
        ]),
      );
    const english = await context.newPage();
    await english.setViewportSize({ width: 800, height: 600 });
    await openProject(english, "en", { singleOverview: "hand" });
    await english
      .getByRole("button", { name: en.team.roster.addPm, exact: true })
      .click();
    await expect(
      english.getByLabel("First assignment", { exact: true }),
    ).toHaveValue(/^You are this project's PM in adehq/);
    await expect(
      english.getByRole("combobox", {
        name: "Language used with you",
        exact: true,
      }),
    ).toHaveText("English, as in the interface");
    await capture(english, info, "ade-925-pm-en-800");
  },
);
