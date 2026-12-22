// ADE-438, a probe that is not meant for main. In full runs WebKit pictures the
// project's tab bar at 1024px with empty labels, in the case «worktree sandbox
// start option and role mark» of role-tab.spec.ts. This repeats that case's
// start, with its fake core as it is, and takes more pictures after it: do the
// labels stay away, come back by themselves or need the pointer? It records
// and asserts nothing about the labels.
import { writeFile } from "node:fs/promises";
import { expect, test, type Page, type TestInfo } from "@playwright/test";
import { addCoreBridge, shot, type FixtureBuild } from "./support/core-build";
import type {
  Common_Account,
  Common_AccountProjectSettings,
  Common_AccountProjectShare,
  Common_AdapterRole,
  Common_dialogue_read_result,
  Common_Project,
  Common_Terminal,
} from "../src/ipc/wire.generated";

const projectId = "01a254bc-f780-7001-8001-5eed00000001";
const terminalId = "01a254bc-f780-7002-8002-5eed00000002";
const roleId = "01a254bc-f780-7003-8003-5eed00000003";
const accountId = "01a254bc-f780-7004-8004-5eed00000004";
const epoch = "01a254bc-f780-7000-8000-5eed00000000";
const at = "2026-12-10T04:00:00.000Z";
const project: Common_Project = {
  id: projectId,
  key: "fixture",
  name: "Рабочий проект",
  path: "/projects/fixture",
  canonical_path: "/projects/fixture",
  common_dir: "/projects/fixture/.git",
  default_branch: "main",
  state: "ok",
  summary: {
    worktrees: {
      total: 0,
      sibling: 0,
      external: 0,
      missing: 0,
      possible_survivors: 0,
    },
    terminals: { running: 0 },
  },
  added_at: at,
};
const terminal: Common_Terminal = {
  id: terminalId,
  project_id: projectId,
  worktree_id: null,
  cwd: project.path,
  shell: { program: "/usr/bin/claude", args: [] },
  title: "Агент",
  title_user: "Агент",
  title_program: null,
  size: { cols: 80, rows: 24 },
  state: "exited",
  generation: 1,
  process: null,
  exit: {
    reason: "closed",
    status: { kind: "unix_code", code: 0 },
    forced: false,
    at,
  },
  survivors: "possible",
  output_epoch: epoch,
  seq_head: 0,
  attached: 0,
  position: 0,
  created_at: at,
  accounts: [
    { client: "claude_code", account_id: accountId, resolved_by: "role" },
  ],
  agent: {
    role_id: roleId,
    client: "claude_code",
    session_mode: "new",
    model: "opus",
    effort: "high",
    state: "ended",
    state_since: at,
    session: {
      client: "claude_code",
      id: "7d1908e8-0f34-4ec7-9435-f6c3e4ccb37a",
      bound_by: "launch",
      verification: "verified",
      resumable: false,
    },
    last_error: null,
    idle_confirmed_at: null,
    limit: null,
    usage: {
      input_tokens: 11200,
      output_tokens: 1300,
      cache_read_tokens: 0,
      cache_write_tokens: 0,
      reasoning_tokens: null,
    },
    notes: ["lease_held"],
  },
};

function coreBridge({
  project,
  terminal,
  roles = [],
  epoch,
  at,
  accounts,
  projectSettings,
  shares,
  moveRefusal,
  failedMoveReads,
  extraTerminal,
  extraTerminals,
  createdShell,
  standaloneDialogue,
  savedEffort,
  refuseRestart,
  relaunchRefusal,
  modelWithoutEffort,
  catalogState,
  terminalSnapshot,
  worktreeSandbox,
  build,
  desktop,
}: FixtureBuild & {
  project: Common_Project;
  terminal: Common_Terminal;
  roles?: Common_AdapterRole[];
  epoch: string;
  at: string;
  accounts?: Common_Account[];
  projectSettings?: Common_AccountProjectSettings;
  shares?: Common_AccountProjectShare[];
  /** The details of the `no_move_target` refusal `account.move` answers with. */
  moveRefusal?: object;
  /** How many reads of the move fail before one is answered. */
  failedMoveReads?: number;
  extraTerminal?: Common_Terminal;
  extraTerminals?: Common_Terminal[];
  createdShell?: Common_Terminal;
  standaloneDialogue?: string;
  savedEffort?: string;
  refuseRestart?: boolean;
  /** The details of the `account_unusable` refusal `agent.relaunch` answers with. */
  relaunchRefusal?: object;
  modelWithoutEffort?: boolean;
  catalogState?: "current" | "refreshing" | "offline" | "built-in";
  terminalSnapshot?: string;
  worktreeSandbox?: boolean;
}) {
  const core = {
    version: "0.1.0",
    instance_id: epoch,
    boot: "fixture",
    state: "ready",
    started_at: at,
    build,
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
  const callbacks = new Map<number, (message: unknown) => void>();
  let channel: ((message: unknown) => void) | undefined;
  let index = 0;
  let ev = 1;
  const requests: unknown[] = [];
  // ADE-167: what the page saved as the project's accounts.
  const projectSets: unknown[] = [];
  let modelOptionsReads = 0;
  const terminals = [
    terminal,
    ...(extraTerminal ? [extraTerminal] : []),
    ...(extraTerminals ?? []),
  ];
  let rejectRestart = refuseRestart;
  // The account move the page asked for last (accounts.md 5.4).
  let asked: { terminal_id: string; to_account_id: string } | undefined;
  let failedReads = failedMoveReads ?? 0;
  let moveReads = 0;
  const moveRecord = (state: string, outcome: string | null) => ({
    move_id: "01a254bc-f780-7006-8006-5eed00000006",
    terminal_id: asked?.terminal_id,
    role_id: terminal.agent?.role_id ?? null,
    client: "claude_code",
    from_account_id: terminal.accounts?.[0]?.account_id,
    to_account_id: asked?.to_account_id,
    trigger: "manual",
    evidence: null,
    vendor_session_id: terminal.agent?.session.id,
    state,
    outcome,
    lost: [],
    failure: null,
    created_at: at,
    updated_at: at,
  });
  const encoder = new TextEncoder();
  const decoder = new TextDecoder();
  const send = (frame: object) => {
    const payload = encoder.encode(JSON.stringify(frame));
    const message = new Uint8Array(payload.length + 1);
    message.set(payload, 1);
    channel?.({ index: index++, message });
  };
  const reply = (id: number, result: object) =>
    send({ t: "res", id, ev, ok: true, result });
  const unsupported = (id: number, op: string) =>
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
  let stream = 0;
  const updateTerminal = (next: Common_Terminal) => {
    terminal = next;
    send({
      t: "evt",
      sub: 1,
      ev: ++ev,
      name: "terminal.updated",
      data: { terminal },
    });
  };
  Object.assign(window, {
    isTauri: true,
    ADE_ROLE_REQUESTS: requests,
    ADE_PROJECT_SETS: projectSets,
    ADE_UPDATE_ROLE_TERMINAL: updateTerminal,
    ADE_MOVE_READS: () => moveReads,
    ADE_MODEL_OPTIONS_READS: () => modelOptionsReads,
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
          case "desktop_build":
            return desktop;
          case "list_repositories":
            return [];
          case "core_send": {
            const body = args as Uint8Array;
            const frame = JSON.parse(decoder.decode(body.subarray(1))) as {
              t: string;
              id: number;
              op: string;
              args: object;
            };
            if (frame.t === "hello") {
              send({
                t: "welcome",
                protocol: 1,
                core,
                features: [
                  "agents",
                  "accounts",
                  "account_model_catalog",
                  ...(roles.length ? ["control"] : []),
                ],
                limits,
                principal: { kind: "owner", via: "peer" },
                grants: [{ ops: ["*"], scope: { kind: "all" } }],
              });
            }
            if (frame.t !== "req") return null;
            switch (frame.op) {
              case "core.status":
                reply(frame.id, {
                  ...status,
                  limits,
                  ...(roles.length ? { control: { available: true } } : {}),
                  ...(worktreeSandbox === undefined
                    ? {}
                    : {
                        sandbox: {
                          worktree: worktreeSandbox
                            ? { available: true }
                            : {
                                available: false,
                                reason: "sandbox_launcher_pending",
                              },
                        },
                      }),
                });
                break;
              case "events.subscribe":
                reply(frame.id, {
                  sub: 1,
                  cursor: { epoch, ev },
                  snapshot: {
                    core: status,
                    projects: [project],
                    terminals,
                    operations: [],
                    worktrees: [],
                    ...(accounts ? { accounts } : {}),
                  },
                });
                break;
              case "terminal.list":
                reply(frame.id, { terminals });
                break;
              case "terminal.create": {
                if (!createdShell) {
                  unsupported(frame.id, frame.op);
                  break;
                }
                const position = terminals.length;
                const added: Common_Terminal = {
                  ...createdShell,
                  id: `01a254bc-f780-700a-800a-${String(position).padStart(12, "0")}`,
                  position,
                };
                terminals.push(added);
                send({
                  t: "evt",
                  sub: 1,
                  ev: ++ev,
                  name: "terminal.added",
                  data: { terminal: added },
                });
                reply(frame.id, { terminal: added });
                break;
              }
              case "terminal.attach": {
                if (terminalSnapshot === undefined) {
                  unsupported(frame.id, frame.op);
                  break;
                }
                stream++;
                const mode =
                  (frame.args as { mode?: string }).mode ?? "control";
                const bytes = encoder.encode(terminalSnapshot);
                reply(frame.id, {
                  stream,
                  mode,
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
                break;
              }
              case "terminal.detach":
                reply(frame.id, {});
                break;
              case "role.list":
                reply(frame.id, { roles });
                break;
              case "control.approval.list":
                reply(frame.id, { approvals: [] });
                break;
              case "control.session.list":
                reply(frame.id, { sessions: [] });
                break;
              case "worktree.list":
                reply(frame.id, { worktrees: [] });
                break;
              case "account.model_options":
              case "account.model_options_refresh": {
                const refreshing = frame.op === "account.model_options_refresh";
                if (refreshing && catalogState === "refreshing") break;
                if (!refreshing) modelOptionsReads++;
                const builtIn =
                  catalogState === undefined || catalogState === "built-in";
                const accountId =
                  (frame.args as { account_id?: string }).account_id ??
                  accounts?.[0]?.id ??
                  terminal.accounts?.[0]?.account_id ??
                  null;
                reply(frame.id, {
                  default_model: "claude-opus-5-5",
                  models: [
                    {
                      id: "claude-opus-5-5",
                      output_micros_per_mtok: 25_000_000,
                      efforts: null,
                    },
                    {
                      id: "claude-sonnet-5-5",
                      output_micros_per_mtok: 15_000_000,
                      efforts: modelWithoutEffort ? [] : null,
                    },
                    ...(catalogState
                      ? [
                          {
                            id: "unpriced-fixture",
                            display_name: "Unpriced model",
                            output_micros_per_mtok: null,
                            efforts: null,
                          },
                        ]
                      : []),
                  ],
                  efforts: ["low", "medium", "high", "xhigh", "max"],
                  catalog: {
                    account_id: accountId,
                    account_kind: builtIn ? "subscription" : "api_key",
                    source: builtIn ? "ade_builtin" : "vendor_api",
                    fetched_at: builtIn ? null : "2026-12-17T15:37:00.000Z",
                    stale_at: builtIn ? null : "2026-12-17T15:42:00.000Z",
                    published_on: builtIn ? "2026-12-17" : null,
                    refreshable: !builtIn,
                    status:
                      catalogState === "offline"
                        ? "offline"
                        : catalogState === "refreshing"
                          ? "stale"
                          : "ready",
                    error: catalogState === "offline" ? "offline" : null,
                  },
                });
                break;
              }
              case "account.list":
                reply(frame.id, {
                  accounts: accounts ?? [
                    {
                      id: terminal.accounts?.[0]?.account_id,
                      label: "Рабочий аккаунт",
                    },
                  ],
                });
                break;
              case "dialogue.read": {
                const { terminal_id } = frame.args as { terminal_id: string };
                if (
                  terminal_id !== terminal.id &&
                  terminal_id !== standaloneDialogue
                ) {
                  reply(frame.id, {
                    state: "unavailable",
                    client: "claude_code",
                    reason: "session_pending",
                  } satisfies Common_dialogue_read_result);
                  break;
                }
                reply(frame.id, {
                  state: "available",
                  client:
                    terminal_id === standaloneDialogue
                      ? "claude_code"
                      : (terminal.agent?.client ?? "claude_code"),
                  session_id:
                    terminal_id === standaloneDialogue
                      ? "3fd1071a-625e-4952-adaa-31bedfa2bbc2"
                      : (terminal.agent?.session?.id ?? undefined),
                  generation: terminal.generation,
                  items: [],
                  start: 0,
                  end: 0,
                  size: 0,
                  older: false,
                  more: false,
                } satisfies Common_dialogue_read_result);
                break;
              }
              case "account.project.get":
                reply(frame.id, {
                  settings: projectSettings,
                  ...(shares ? { shares } : {}),
                });
                break;
              case "account.project.set": {
                const draft = frame.args as Common_AccountProjectSettings;
                projectSets.push(draft);
                projectSettings = draft;
                send({
                  t: "evt",
                  sub: 1,
                  ev: ++ev,
                  name: "account.project.updated",
                  data: { settings: projectSettings },
                });
                reply(frame.id, { settings: projectSettings });
                break;
              }
              // S3-H5: the core's estimate for «Заменить агента» (handover.md
              // 4.2). The panel sends nothing without it. The session goes on
              // in the same client when it is resumable, moving to another
              // account of that client when one is chosen.
              case "agent.handover_pack": {
                const target = (
                  frame.args as {
                    target: { client?: string; account_id?: string };
                  }
                ).target;
                const agent = terminal.agent!;
                const own = terminal.accounts?.find(
                  (binding) => binding.client === agent.client,
                )?.account_id;
                const same = !target.client || target.client === agent.client;
                const moves = Boolean(
                  target.account_id && own && target.account_id !== own,
                );
                const turn = agent.state === "running";
                reply(frame.id, {
                  estimate: true,
                  resume:
                    same && agent.session.resumable
                      ? {
                          available: true,
                          via: moves ? "move" : "relaunch",
                          reasons: [],
                          checked: [],
                          deferred: [],
                        }
                      : {
                          available: false,
                          via: null,
                          reasons: [same ? "unverified" : "other_client"],
                          checked: [],
                          deferred: [],
                        },
                  note:
                    terminal.state === "running"
                      ? {
                          possible_after_wait: true,
                          eligible_now: !turn,
                          ...(turn ? { reason_now: "not_idle" } : {}),
                        }
                      : {
                          possible_after_wait: false,
                          eligible_now: false,
                          reason: "not_running",
                        },
                  confirm_default: !same,
                  parts: [],
                });
                break;
              }
              case "agent.relaunch": {
                requests.push(frame.args);
                // ADE-183: a start that a gate holds (accounts.md 4.4).
                if (relaunchRefusal) {
                  send({
                    t: "res",
                    id: frame.id,
                    ev,
                    ok: false,
                    error: {
                      code: "account_unusable",
                      message: "The account reached its subscription ceiling",
                      retryable: false,
                      admitted: false,
                      details: relaunchRefusal,
                    },
                  });
                  break;
                }
                if (rejectRestart) {
                  rejectRestart = false;
                  send({
                    t: "res",
                    id: frame.id,
                    ev,
                    ok: false,
                    error: {
                      code: "internal",
                      message: "Restart refused by fixture",
                      retryable: false,
                      admitted: false,
                      details: {},
                    },
                  });
                  break;
                }
                const args = frame.args as { effort?: string | null };
                terminal.generation++;
                terminal.state = "running";
                if (terminal.agent) {
                  terminal.agent.state = "running";
                  if (savedEffort !== undefined)
                    terminal.agent.effort =
                      "effort" in args ? (args.effort ?? null) : savedEffort;
                }
                updateTerminal(terminal);
                reply(frame.id, { terminal });
                break;
              }
              case "account.move":
                requests.push(frame.args);
                if (moveRefusal) {
                  send({
                    t: "res",
                    id: frame.id,
                    ev,
                    ok: false,
                    error: {
                      code: "no_move_target",
                      message: "the target fails the admission rule",
                      retryable: true,
                      admitted: false,
                      details: moveRefusal,
                    },
                  });
                  break;
                }
                asked = frame.args as typeof asked;
                reply(frame.id, { move: moveRecord("waiting_turn_end", null) });
                break;
              case "account.move.preview":
                reply(frame.id, { billing_route_verified: false });
                break;
              case "account.move.get":
                moveReads++;
                if (failedReads > 0) {
                  failedReads--;
                  send({
                    t: "res",
                    id: frame.id,
                    ev,
                    ok: false,
                    error: {
                      code: "internal",
                      message: "the read failed",
                      retryable: false,
                      admitted: false,
                      details: {},
                    },
                  });
                  break;
                }
                reply(frame.id, { move: moveRecord("done", "moved") });
                break;
              default:
                unsupported(frame.id, frame.op);
            }
            return null;
          }
          default:
            return null;
        }
      },
    },
  });
}

/** The original case up to its change to 1024px, step by step. */
async function widenAsTheOriginal(page: Page, language: "ru" | "en") {
  const active: Common_Terminal = {
    ...terminal,
    state: "running",
    exit: null,
    agent: { ...terminal.agent!, state: "running", sandbox: "worktree" },
  };
  await page.addInitScript((locale) => {
    localStorage.setItem("ade.ui.language.v1", locale);
  }, language);
  await page.setViewportSize({ width: 390, height: 844 });
  await addCoreBridge(page, coreBridge, {
    project: { ...project, agent_mode: "team" },
    terminal: active,
    epoch,
    at,
    worktreeSandbox: true,
  });
  await page.goto(`/?project=${projectId}&tab=agents`);
  await expect(page.locator(".agent-row .worktree-sandbox-mark")).toHaveText(
    language === "ru" ? "В песочнице" : "Sandboxed",
  );
  await page.setViewportSize({ width: 1024, height: 900 });
}

function twoFrames(page: Page) {
  return page.evaluate(
    () =>
      new Promise<void>((done) =>
        requestAnimationFrame(() => requestAnimationFrame(() => done())),
      ),
  );
}

function picture(page: Page, info: TestInfo, language: string, n: number) {
  return shot(page, {
    path: info.outputPath(`ade-438-probe-${language}-${n}.png`),
    animations: "disabled",
  });
}

/** Writes down the bar as the page holds it after the last picture. */
async function record(page: Page, info: TestInfo, name: string) {
  const state = await page.evaluate(() => {
    const bar = document.querySelector(".project-page > .project-tabs-frame")!;
    const row = bar.querySelector('[role="tablist"]')!;
    const arrow = getComputedStyle(
      bar.querySelector(".project-tabs-scroll-end")!,
    );
    return {
      window: innerWidth,
      bar: bar.clientWidth,
      row: { width: row.clientWidth, content: row.scrollWidth },
      overflow: bar.hasAttribute("data-overflow"),
      moreEnd: row.hasAttribute("data-more-end"),
      arrow: { display: arrow.display, visibility: arrow.visibility },
      labels: Array.from(row.querySelectorAll('[role="tab"]'), (tab) => {
        const label = tab.querySelector("span")!;
        const { left, right } = tab.getBoundingClientRect();
        return {
          name: label.textContent,
          clipped: label.hasAttribute("data-clipped"),
          visibility: getComputedStyle(label).visibility,
          hovered: tab.matches(":hover"),
          left,
          right,
        };
      }),
    };
  });
  await writeFile(info.outputPath(name), JSON.stringify(state, null, 2));
}

for (const language of ["ru", "en"] as const) {
  test(`probe: the original's picture and three after it, ${language}`, async ({
    page,
  }, info) => {
    await widenAsTheOriginal(page, language);
    await page.evaluate(() => document.fonts.ready);
    await picture(page, info, language, 1);
    await picture(page, info, language, 2);
    await twoFrames(page);
    await picture(page, info, language, 3);
    // On the last tab in both languages; the record says whether it was.
    await page.mouse.move(790, 151);
    await picture(page, info, language, 4);
    await record(page, info, `ade-438-probe-${language}-4.json`);
  });

  test(`probe: two frames before the first picture, ${language}`, async ({
    page,
  }, info) => {
    await widenAsTheOriginal(page, language);
    await twoFrames(page);
    await page.evaluate(() => document.fonts.ready);
    await picture(page, info, language, 5);
    await record(page, info, `ade-438-probe-${language}-5.json`);
  });
}
