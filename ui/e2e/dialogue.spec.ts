// ADE-83: the role tab shows the role's conversation beside its terminal, read from
// the agent CLI's own record. The core here is a bridge in the page that serves
// `dialogue.read` from a list of lines, with the offsets and paging of
// adapters.md 13.2; no real core, client or agent is involved.
//
// Screenshots go to the test's output folder, which CI keeps as an artifact. The
// 5,000-line measurement runs only with ADE_MEASURE=1 and prints its numbers.
import { readFileSync } from "node:fs";
import { fileURLToPath } from "node:url";
import {
  expect,
  test,
  type Locator,
  type Page,
  type TestInfo,
} from "@playwright/test";
import {
  addCoreBridge,
  shot as checkedShot,
  type FixtureBuild,
} from "./support/core-build";
import { expectColumns } from "./support/columns";
import {
  accounts,
  ago,
  leadRole,
  roles,
  workerRole,
} from "./support/control-core";
import { everythingWaits } from "./support/waiting-core";
import type {
  Common_Account,
  Common_AdapterRole,
  Common_CodexDialogueSetup,
  Common_DialogueItem,
  Common_Error,
  Common_Project,
  Common_TaskDetail,
  Common_Terminal,
} from "../src/ipc/wire.generated";

const projectId = "01a254bc-f780-7001-8001-83000000001a";
const terminalId = "01a254bc-f780-7002-8002-83000000002a";
const roleId = "01a254bc-f780-7003-8003-83000000003a";
const accountId = "01a254bc-f780-7004-8004-83000000004a";
const epoch = "01a254bc-f780-7000-8000-830000000000";
const at = "2026-12-11T04:00:00.000Z";
const sessionId = "7d1908e8-0f34-4ec7-9435-f6c3e4ccb37a";
const handAccountLabel =
  "ClaudeCodeInternationalAccessibilityVerificationAccount";

interface Line {
  offset: number;
  end: number;
  items: Common_DialogueItem[];
}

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

function roleTab(
  verification: "verified" | "unverified" | "pending",
  client: "claude_code" | "codex" = "claude_code",
): Common_Terminal {
  return {
    id: terminalId,
    project_id: projectId,
    worktree_id: null,
    cwd: project.path,
    shell: {
      program: client === "codex" ? "/usr/bin/codex" : "/usr/bin/claude",
      args: [],
    },
    title: client === "codex" ? "Codex" : "Агент",
    title_user: client === "codex" ? "Codex" : "Агент",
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
    survivors: "none",
    output_epoch: epoch,
    seq_head: 0,
    attached: 0,
    position: 0,
    created_at: at,
    accounts: [{ client, account_id: accountId, resolved_by: "role" }],
    agent: {
      role_id: roleId,
      client,
      session_mode: "new",
      model: client === "codex" ? "gpt-5.5" : "opus",
      effort: "high",
      state: "ended",
      state_since: at,
      session: {
        client,
        id: verification === "pending" ? null : sessionId,
        bound_by: verification === "pending" ? null : "launch",
        verification,
        resumable: false,
      },
      last_error: null,
      idle_confirmed_at: null,
      limit: null,
      usage: null,
      notes: verification === "unverified" ? ["session_unverified"] : [],
    },
  };
}

/** A conversation of `turns` turns: a request, a call with its result, an answer. */
function conversation(turns: number, from = 0): Line[] {
  const lines: Line[] = [];
  let offset = from;
  const push = (items: Common_DialogueItem[]) => {
    const end = offset + 400;
    lines.push({ offset, end, items });
    offset = end;
  };
  const item = {
    message: (role: "user" | "assistant", text: string) =>
      ({
        kind: "message",
        offset,
        n: 0,
        at,
        role,
        text,
        truncated: false,
      }) satisfies Common_DialogueItem,
    call: (id: string, name: string, summary: string) =>
      ({
        kind: "tool_call",
        offset,
        n: 0,
        at,
        call_id: id,
        name,
        summary,
      }) satisfies Common_DialogueItem,
    result: (id: string, text: string, failed = false) =>
      ({
        kind: "tool_result",
        offset,
        n: 0,
        at,
        call_id: id,
        text,
        truncated: false,
        is_error: failed,
      }) satisfies Common_DialogueItem,
    error: (text: string) =>
      ({ kind: "error", offset, n: 0, at, text }) satisfies Common_DialogueItem,
  };
  for (let turn = 0; turn < turns; turn += 1) {
    const id = `toolu_${turn}`;
    push([
      item.message(
        "user",
        `Запрос ${turn}: прогони тесты и поправь первый сбой.`,
      ),
    ]);
    push([item.message("assistant", `Запускаю набор тестов (${turn}).`)]);
    push([item.call(id, "Bash", "npm test -- --run")]);
    const failed = turn % 7 === 3;
    push([
      item.result(
        id,
        failed ? "1 failed, 41 passed\nFAIL src/date.test.ts" : "42 passed",
        failed,
      ),
    ]);
    if (turn % 11 === 5) push([item.error("API Error: 529 overloaded_error")]);
    push([
      item.message(
        "assistant",
        `Готово (${turn}): ${failed ? "один тест падает, правлю разбор даты." : "всё зелёное."}`,
      ),
    ]);
  }
  return lines;
}

/**
 * What the core's readers made of a session recorded from the installed CLI (the
 * fixtures of crates/ade-core/tests/fixtures; the core's own test holds the decoders
 * to the same files), as the lines the bridge serves.
 */
function recorded(client: "claude" | "codex"): Line[] {
  const file = JSON.parse(
    readFileSync(
      fileURLToPath(
        new URL(
          `../../crates/ade-core/tests/fixtures/${client}/recorded-dialogue.items.json`,
          import.meta.url,
        ),
      ),
      "utf8",
    ),
  ) as { size: number; items: Common_DialogueItem[] };
  const lines: Line[] = [];
  for (const item of file.items) {
    const last = lines.at(-1);
    if (last && last.offset === item.offset) last.items.push(item);
    else lines.push({ offset: item.offset, end: file.size, items: [item] });
  }
  lines.forEach((line, index) => {
    line.end = lines[index + 1]?.offset ?? file.size;
  });
  return lines;
}

type PtyGrid = { cols: number; rows: number };

type PtyGridTrace = {
  operation: "attach" | "resize";
  at: number;
  stream: number;
  requested?: PtyGrid;
  applied: PtyGrid;
};

type PtyProbeWindow = Window & {
  ADE_1186_PTY_GRID?: PtyGridTrace[];
  ADE_1186_FIRST_ATTACHED?: PtyGrid & { at: number };
};

function coreBridge({
  project,
  terminal,
  account,
  epoch,
  at,
  lines,
  sessionId,
  reason,
  codexSetup,
  readError,
  output,
  sizeOwner = false,
  acceptInput,
  role,
  projectRun,
  task,
  phone,
  build,
  desktop,
}: FixtureBuild & {
  project: Common_Project;
  terminal: Common_Terminal;
  account?: Common_Account;
  epoch: string;
  at: string;
  lines: Line[];
  sessionId: string;
  reason: string | null;
  codexSetup?: Common_CodexDialogueSetup;
  readError?: Common_Error;
  output?: string;
  sizeOwner?: boolean;
  acceptInput?: boolean;
  role?: Common_AdapterRole;
  projectRun?: boolean;
  task?: Common_TaskDetail;
  phone?: boolean;
}) {
  const core = {
    version: "0.1.0",
    instance_id: epoch,
    boot: "fixture",
    state: "ready",
    started_at: at,
    // The window's own build is `desktop.own`: the same build, so no banner.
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
    ...(role ? { control: { available: true } } : {}),
  };
  const callbacks = new Map<number, (message: unknown) => void>();
  let channel: ((message: unknown) => void) | undefined;
  let index = 0;
  let ev = 1;
  const requests: unknown[] = [];
  const codexChanges: unknown[] = [];
  const inputs: unknown[] = [];
  const opened: unknown[] = [];
  const editors: unknown[] = [];
  let stream = 0;
  let sequence = 0;
  let grid = { cols: 32, rows: 14 };
  const ptyGridTrace: PtyGridTrace[] = [];
  if (sizeOwner) terminal.size = grid;
  const encoder = new TextEncoder();
  const decoder = new TextDecoder();
  let phoneSend: ((message: string | ArrayBuffer) => void) | undefined;
  const send = (frame: object) => {
    if (phoneSend) return phoneSend(JSON.stringify(frame));
    const payload = encoder.encode(JSON.stringify(frame));
    const message = new Uint8Array(payload.length + 1);
    message.set(payload, 1);
    channel?.({ index: index++, message });
  };
  function terminalFrame(kind: "snapshot" | "output", text: string) {
    const bytes = encoder.encode(text);
    const message = new Uint8Array(1 + 16 + bytes.length);
    message[0] = 1;
    const header = new DataView(message.buffer, 1);
    header.setUint8(0, kind === "snapshot" ? 2 : 1);
    header.setUint8(1, kind === "snapshot" ? 1 : 0);
    header.setUint32(4, stream);
    header.setBigUint64(8, BigInt(sequence));
    message.set(bytes, 17);
    if (phoneSend) phoneSend(message.slice(1).buffer);
    else channel?.({ index: index++, message });
    if (kind === "output") sequence += bytes.length;
  }

  function snapshot(text: string) {
    send({
      t: "evt",
      stream,
      name: "stream.snapshot",
      data: {
        snap: 1,
        seq: sequence,
        generation: 1,
        ...grid,
        encoding: "vt-replay-1",
        bytes: encoder.encode(text).length,
      },
    });
    if (text) terminalFrame("snapshot", text);
  }

  const reply = (id: number, result: object) =>
    send({ t: "res", id, ev, ok: true, result });
  const publishTerminal = () =>
    send({
      t: "evt",
      sub: 1,
      ev: ++ev,
      name: "terminal.updated",
      data: { terminal },
    });
  const size = () => (lines.length ? (lines[lines.length - 1]?.end ?? 0) : 0);
  type Args = { before?: number; after?: number; limit?: number };
  function read(args: Args) {
    const client = terminal.agent?.client ?? "claude_code";
    if (reason)
      return { state: "unavailable", client, reason, codex_setup: codexSetup };
    const limit = args.limit ?? 50;
    let taken: Line[] = [];
    let more = false;
    if (args.after !== undefined) {
      const from = args.after;
      const first = lines.findIndex((line) => line.offset >= from);
      let count = 0;
      let at = first < 0 ? lines.length : first;
      while (at < lines.length && count < limit) {
        const line = lines[at];
        if (!line) break;
        taken.push(line);
        count += line.items.length;
        at += 1;
      }
      more = at < lines.length;
      const end = taken.length ? (taken[taken.length - 1]?.end ?? from) : from;
      return {
        state: "available",
        client,
        session_id: sessionId,
        generation: terminal.generation,
        items: taken.flatMap((line) => line.items),
        start: from,
        end,
        size: size(),
        older: from > 0,
        more,
      };
    }
    const bound =
      args.before === undefined
        ? lines.length
        : lines.findIndex((line) => line.offset >= (args.before ?? 0));
    let high = bound < 0 ? lines.length : bound;
    const hiOffset = high < lines.length ? (lines[high]?.offset ?? 0) : size();
    let count = 0;
    taken = [];
    while (high > 0 && count < limit) {
      high -= 1;
      const line = lines[high];
      if (!line) break;
      taken.unshift(line);
      count += line.items.length;
    }
    const start = taken.length ? (taken[0]?.offset ?? 0) : hiOffset;
    return {
      state: "available",
      client,
      session_id: sessionId,
      generation: terminal.generation,
      items: taken.flatMap((line) => line.items),
      start,
      end: hiOffset,
      size: size(),
      older: start > 0,
      more: false,
    };
  }
  function receive(payload: string) {
    const frame = JSON.parse(payload) as {
      t: string;
      id: number;
      op: string;
      args: Args & Record<string, unknown>;
    };
    if (frame.t === "hello") {
      send({
        t: "welcome",
        protocol: 1,
        core,
        features: [
          "agents",
          "accounts",
          ...(sizeOwner ? ["size-owner"] : []),
          ...(role ? ["control"] : []),
          ...(projectRun ? ["project_run"] : []),
          ...(task ? ["tasks"] : []),
        ],
        limits,
        principal: phone
          ? { kind: "phone", via: "phone-session" }
          : { kind: "owner", via: "peer" },
        grants: [{ ops: ["*"], scope: { kind: "all" } }],
      });
    }
    if (frame.t !== "req") return null;
    const unsupported = () =>
      send({
        t: "res",
        id: frame.id,
        ev,
        ok: false,
        error: {
          code: "unsupported",
          message: frame.op,
          retryable: false,
          admitted: false,
          details: {},
        },
      });
    switch (frame.op) {
      case "core.status":
        reply(frame.id, { ...status, limits });
        break;
      case "events.subscribe":
        if (
          task &&
          Array.isArray(frame.args.topics) &&
          frame.args.topics.includes("tasks")
        ) {
          reply(frame.id, { sub: 2, cursor: { epoch, ev } });
          break;
        }
        reply(frame.id, {
          sub: 1,
          cursor: { epoch, ev },
          snapshot: {
            core: status,
            projects: [project],
            terminals: [terminal],
            operations: [],
            worktrees: [],
            accounts: account ? [account] : [],
          },
        });
        break;
      case "terminal.list":
        reply(frame.id, {
          terminals: [terminal],
          ...(account && frame.args.adoption
            ? {
                adoption: {
                  client: account.client,
                  account_id: account.id,
                  session_id: sessionId,
                },
              }
            : {}),
        });
        break;
      case "project.run.show":
        if (!projectRun) return unsupported();
        reply(frame.id, { binding: null, run: null });
        break;
      case "task.list":
        if (!task) return unsupported();
        reply(frame.id, { tasks: [task], next: null });
        break;
      case "task.get":
        if (!task) return unsupported();
        reply(frame.id, { task });
        break;
      case "mail.list":
        if (!task) return unsupported();
        reply(frame.id, { messages: [], next: null });
        break;
      case "role.list":
        if (!role && !account) return unsupported();
        reply(frame.id, { roles: role ? [role] : [] });
        break;
      case "control.approval.list":
        if (!role) return unsupported();
        reply(frame.id, { approvals: [] });
        break;
      case "control.session.list":
        if (!role) return unsupported();
        reply(frame.id, { sessions: [] });
        break;
      case "worktree.list":
        reply(frame.id, { worktrees: [] });
        break;
      case "account.list":
        reply(frame.id, { accounts: account ? [account] : [] });
        break;
      case "terminal.attach": {
        if (output === undefined) return unsupported();
        const first = ++stream === 1;
        if (sizeOwner) {
          ptyGridTrace.push({
            operation: "attach",
            at: performance.now(),
            stream,
            applied: grid,
          });
        }
        reply(frame.id, {
          stream,
          mode: "control",
          mode_used: "snapshot",
          output_epoch: epoch,
          size: grid,
          state: terminal.state,
          generation: 1,
          seq_head: sequence,
          size_owner: sizeOwner,
        });
        snapshot(first ? output : "./fresh.md:8");
        break;
      }
      case "terminal.detach":
        reply(frame.id, { stream });
        break;
      case "terminal.resize": {
        const { cols, rows } = frame.args;
        if (
          sizeOwner &&
          typeof cols === "number" &&
          typeof rows === "number" &&
          (cols !== grid.cols || rows !== grid.rows)
        ) {
          grid = { cols, rows };
          terminal.size = grid;
          // The PTY applies a changed size at the current output sequence.
          send({
            t: "evt",
            stream,
            name: "stream.resized",
            data: { seq: sequence, ...grid },
          });
          publishTerminal();
        }
        if (sizeOwner && typeof cols === "number" && typeof rows === "number") {
          ptyGridTrace.push({
            operation: "resize",
            at: performance.now(),
            stream,
            requested: { cols, rows },
            applied: grid,
          });
        }
        reply(frame.id, { size: grid });
        break;
      }
      case "terminal.input":
        inputs.push(frame.args);
        reply(frame.id, {
          written: acceptInput ? atob(String(frame.args.data)).length : 0,
        });
        break;
      case "dialogue.read": {
        requests.push(frame.args);
        if (readError) {
          send({
            t: "res",
            id: frame.id,
            ev,
            ok: false,
            error: readError,
          });
          break;
        }
        const started = performance.now();
        const stamped = window as unknown as {
          ADE_FIRST_READ?: number;
        };
        stamped.ADE_FIRST_READ ??= started;
        const result = read(frame.args);
        (window as unknown as { ADE_READ_MS?: number }).ADE_READ_MS =
          performance.now() - started;
        reply(frame.id, result);
        break;
      }
      case "dialogue.configure_codex": {
        codexChanges.push(frame.args.change);
        const change = frame.args.change as { kind: string };
        if (codexSetup && change.kind === "add_hooks") {
          codexSetup = {
            ...codexSetup,
            state: "approval_needed",
            hook_revision: undefined,
          };
        } else if (codexSetup && change.kind === "use_launcher") {
          codexSetup = {
            ...codexSetup,
            launcher: undefined,
            launcher_selected: true,
          };
        }
        reply(frame.id, codexSetup ?? {});
        break;
      }
      default:
        unsupported();
    }
  }

  Object.assign(window, {
    ADE_OUTPUT_INPUTS: inputs,
    ADE_OUTPUT_OPENED: opened,
    ADE_OUTPUT_PAINT: (text: string) => terminalFrame("output", text),
    ADE_RENDERER: output === undefined ? window.ADE_RENDERER : "dom",
  });
  if (phone) {
    localStorage.setItem("ade.lan.device.v1", "test-device");
    // The paired browser still uses the production WebSocket carrier. This
    // replaces the network peer so both carriers use the same core fixture.
    class FixtureSocket {
      static OPEN = 1;
      readyState = 1;
      protocol = "ade-core.1";
      onopen?: () => void;
      onmessage?: (message: { data: string | ArrayBuffer }) => void;
      constructor() {
        phoneSend = (data) => this.onmessage?.({ data });
        queueMicrotask(() => this.onopen?.());
      }
      send(payload: string) {
        receive(payload);
      }
      close() {
        this.readyState = 3;
        phoneSend = undefined;
      }
    }
    Object.assign(window, { WebSocket: FixtureSocket });
  } else
    Object.assign(window, {
      isTauri: true,
      ADE_DIALOGUE_REQUESTS: requests,
      ADE_1186_PTY_GRID: ptyGridTrace,
      ADE_DIALOGUE_EDITORS: editors,
      ADE_DIALOGUE_CODEX_CHANGES: codexChanges,
      ADE_DIALOGUE_APPROVE_HOOKS() {
        if (codexSetup) {
          codexSetup = {
            ...codexSetup,
            state: "approval_recorded",
            hook_revision: undefined,
          };
        }
      },
      ADE_DIALOGUE_HOOKS_OFF(off: boolean) {
        if (!terminal.agent) throw new Error("Missing agent");
        terminal.agent.notes = off ? ["hooks_disabled"] : [];
        publishTerminal();
      },
      ADE_DIALOGUE_NEXT_GENERATION(next: Common_Terminal) {
        reason =
          next.agent?.session.verification === "pending"
            ? "session_pending"
            : null;
        if (codexSetup) {
          codexSetup = { ...codexSetup, launch_shape: false };
        }
        terminal = next;
        publishTerminal();
      },
      /** Writes more lines to the "file" and tells the core's subscribers. */
      ADE_DIALOGUE_APPEND(added: Line[]) {
        lines.push(...added);
        send({
          t: "evt",
          sub: 1,
          ev: ++ev,
          name: "terminal.dialogue_updated",
          data: { terminal_id: terminal.id, generation: 1, size: size() },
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
            case "open_output_url":
              opened.push(args);
              return null;
            case "desktop_build":
              return desktop;
            case "editor_options":
              if (!role) return null;
              return [{ id: "code", label: "Visual Studio Code" }];
            case "open_editor":
              editors.push(args);
              return null;
            case "list_repositories":
              return [];
            case "core_send": {
              const body = args as Uint8Array;
              receive(decoder.decode(body.subarray(1)));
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
  options: {
    width: number;
    height?: number;
    lines: Line[];
    verification?: "verified" | "unverified" | "pending";
    reason?: string;
    codexSetup?: Common_CodexDialogueSetup;
    readError?: Common_Error;
    output?: string;
    sizeOwner?: boolean;
    shell?: true | "hand-started" | "hand-account" | "long-folder";
    acceptInput?: boolean;
    role?: Common_AdapterRole;
    projectRun?: boolean;
    task?: Common_TaskDetail;
    agent?: Partial<NonNullable<Common_Terminal["agent"]>>;
    phone?: boolean;
  },
) {
  await page.setViewportSize({
    width: options.width,
    height: options.height ?? (options.width < 700 ? 844 : 1400),
  });
  const terminal = roleTab(
    options.verification ?? "verified",
    options.codexSetup ? "codex" : "claude_code",
  );
  if (options.output !== undefined && terminal.agent) {
    terminal.state = "running";
    terminal.exit = null;
    terminal.agent.state = "running";
    Object.assign(terminal.agent, options.agent);
  }
  if (options.role) {
    terminal.title = options.role.title;
    terminal.title_user = options.role.title;
  }
  let account: Common_Account | undefined;
  if (options.shell) {
    terminal.agent = undefined;
    terminal.accounts = undefined;
    terminal.shell = { program: "/bin/bash", args: [] };
    terminal.title = terminal.title_user = "Рабочий проект";
    if (options.shell === "hand-started")
      terminal.hand_session = { client: "claude_code" };
    if (options.shell === "hand-account") {
      account = {
        ...accounts.find(
          (item) => item.client === "claude_code" && item.is_default,
        )!,
        id: accountId,
        label: handAccountLabel,
        limits: {
          source: "claude_usage_control",
          read_at: ago(1),
          verdict: "room",
          windows: [
            {
              name: "five hour",
              used_percent: 65,
              reached: false,
              resets_at: null,
              window_minutes: 300,
            },
          ],
        },
      };
      terminal.accounts = [
        {
          client: "claude_code",
          account_id: account.id,
          resolved_by: "project",
        },
      ];
      terminal.hand_session = {
        client: "claude_code",
        account_id: account.id,
        session_id: sessionId,
      };
    }
    if (options.shell === "long-folder") {
      terminal.cwd =
        "/projects/" + "AccessibilityRegressionVerification".repeat(3);
      terminal.title = terminal.title_user = terminal.cwd.split("/").at(-1)!;
    }
  }
  if (options.phone) {
    await page.route("**/*", async (route) => {
      if (route.request().resourceType() !== "document")
        return route.fallback();
      const response = await route.fetch();
      const html = (await response.text()).replace(
        "<head>",
        '<head><meta name="ade-core" content="lan">',
      );
      await route.fulfill({ response, body: html });
    });
  }
  await addCoreBridge(page, coreBridge, {
    project:
      options.role || account ? { ...project, agent_mode: "team" } : project,
    account,
    role: options.role,
    projectRun: options.projectRun,
    task: options.task,
    terminal,
    epoch,
    at,
    lines: options.lines,
    sessionId,
    reason: options.reason ?? null,
    codexSetup: options.codexSetup,
    readError: options.readError,
    output: options.output,
    sizeOwner: options.sizeOwner,
    acceptInput: options.acceptInput,
    phone: options.phone,
  });
  await page.goto(
    `/?project=${projectId}&tab=terminals&terminal=${terminalId}`,
  );
}

async function shot(target: Locator | Page, info: TestInfo, name: string) {
  await checkedShot(target, {
    path: info.outputPath(`${info.project.name}-${name}.png`),
    animations: "disabled",
  });
}

async function clippedSetupText(target: Locator): Promise<string[]> {
  return target.evaluate((element) => {
    const panel = element.closest(".dialogue-setup");
    if (!panel) throw new Error("Missing Codex setup panel");
    const bounds = panel.getBoundingClientRect();
    const clip = {
      left: Math.max(0, bounds.left),
      right: Math.min(window.innerWidth, bounds.right),
      top: Math.max(0, bounds.top),
      bottom: Math.min(window.innerHeight, bounds.bottom),
    };
    const walker = document.createTreeWalker(element, NodeFilter.SHOW_TEXT);
    const range = document.createRange();
    const clipped: string[] = [];
    for (let text = walker.nextNode(); text; text = walker.nextNode()) {
      const value = text.textContent?.trim();
      if (!value) continue;
      range.selectNodeContents(text);
      for (const rect of range.getClientRects()) {
        if (
          rect.width > 0 &&
          rect.height > 0 &&
          (rect.left < clip.left ||
            rect.right > clip.right ||
            rect.top < clip.top ||
            rect.bottom > clip.bottom)
        ) {
          clipped.push(value);
          break;
        }
      }
    }
    return clipped;
  });
}

for (const width of [390, 1440]) {
  test(`the role tab shows its conversation at ${width}px`, async ({
    page,
  }, info) => {
    const exceptions: string[] = [];
    page.on("pageerror", (error) => exceptions.push(error.message));
    await open(page, { width, lines: conversation(14) });
    const dialogue = page.getByRole("region", { name: "Диалог" });
    if (width < 1120) {
      await expect(dialogue).toBeHidden();
      await page
        .getByRole("group", { name: "Что показать у роли" })
        .getByRole("button", { name: "Диалог" })
        .click();
    }
    await expect(dialogue).toBeVisible();
    await expect(dialogue.getByText("Запрос 13:")).toBeVisible();
    await expect(dialogue.getByText("Готово (13): всё зелёное.")).toBeVisible();
    await shot(
      width < 700 ? page.locator(".project-terminals") : page,
      info,
      `dialogue-${width}`,
    );
    // A call is one collapsed line; the call that failed is open with its result.
    const calls = dialogue.locator("details.dialogue-tool");
    await expect(calls.first()).not.toHaveAttribute("open", "");
    const failed = dialogue.locator("details.dialogue-tool[data-failed]");
    await expect(failed.first()).toHaveAttribute("open", "");
    await expect(failed.first()).toContainText("FAIL src/date.test.ts");
    await failed.first().scrollIntoViewIfNeeded();
    await shot(dialogue, info, `dialogue-${width}-failed-call`);
    await calls.first().locator("summary").click();
    await expect(calls.first()).toContainText("42 passed");
    await calls.first().locator("summary").click();
    await expect(dialogue.getByRole("note").first()).toContainText(
      "API Error: 529",
    );
    // Read-only: the dialogue has no field to type in.
    await expect(dialogue.getByRole("textbox")).toHaveCount(0);
    await expect(dialogue.getByText("Только чтение")).toBeVisible();
    expect(exceptions).toEqual([]);
  });
}

for (const width of [390, 1024, 1200, 1440]) {
  test(`a compaction shows as one line that opens the summary at ${width}px`, async ({
    page,
  }, info) => {
    const lines = conversation(3);
    const from = lines.at(-1)?.end ?? 0;
    const items: Common_DialogueItem[] = [
      {
        kind: "compaction",
        offset: from,
        n: 0,
        at,
        text: "Сводка разговора:\n1. Задача: поправить разбор даты.\n2. Дальше: прогнать тесты.",
        truncated: false,
      },
      {
        kind: "message",
        offset: from + 400,
        n: 0,
        at,
        role: "user",
        text: "/compact сохрани план",
        truncated: false,
      },
      {
        kind: "message",
        offset: from + 800,
        n: 0,
        at,
        role: "assistant",
        text: "Продолжаю: прогоняю тесты разбора даты.",
        truncated: false,
      },
    ];
    for (const item of items) {
      lines.push({
        offset: item.offset,
        end: item.offset + 400,
        items: [item],
      });
    }
    await open(page, { width, lines });
    const dialogue = page.getByRole("region", { name: "Диалог" });
    if (width < 1120) {
      await page
        .getByRole("group", { name: "Что показать у роли" })
        .getByRole("button", { name: "Диалог" })
        .click();
    }
    const line = dialogue
      .locator("details")
      .filter({ hasText: "Контекст сжат" });
    await expect(line).toBeVisible();
    await expect(line).not.toHaveAttribute("open", "");
    const typed = dialogue.getByText("/compact сохрани план");
    const above = await typed.boundingBox();
    const below = await line.boundingBox();
    expect(above?.y ?? 0).toBeLessThan(below?.y ?? 0);
    const target = width < 700 ? page.locator(".project-terminals") : page;
    await shot(target, info, `compaction-ru-${width}`);
    await line.locator("summary").click();
    await expect(line).toContainText("Задача: поправить разбор даты.");
    await shot(target, info, `compaction-ru-${width}-open`);
    expect(
      await page.evaluate(() => document.documentElement.scrollWidth),
    ).toBeLessThanOrEqual(width);
  });
}

test("the client's own notes are quiet lines, and a row of the same is counted @webkit", async ({
  page,
}, info) => {
  const line = (offset: number, item: Common_DialogueItem): Line => ({
    offset,
    end: offset + 400,
    items: [item],
  });
  const said = (offset: number, role: "user" | "assistant", text: string) =>
    line(offset, {
      kind: "message",
      offset,
      n: 0,
      at,
      role,
      text,
      truncated: false,
    });
  const note = (offset: number, notice: "command_ended" | "task_update") =>
    line(offset, { kind: "notice", offset, n: 0, at, notice });
  await open(page, {
    width: 390,
    lines: [
      said(0, "user", "Собери проект и дождись конца."),
      said(400, "assistant", "Сборка идёт в фоне."),
      note(800, "command_ended"),
      said(1200, "assistant", "Сборка прошла."),
      note(1600, "task_update"),
      note(2000, "task_update"),
    ],
  });
  await page
    .getByRole("group", { name: "Что показать у роли" })
    .getByRole("button", { name: "Диалог" })
    .click();
  const dialogue = page.getByRole("region", { name: "Диалог" });
  await expect(dialogue.getByText("Фоновая команда закончилась")).toBeVisible();
  // Three messages were said. The notes are lines of their own, not messages.
  await expect(dialogue.getByRole("article")).toHaveCount(3);
  await expect(dialogue.getByRole("listitem")).toHaveCount(5);
  const counted = dialogue.getByText("Сообщения от фоновых задач: 2");
  await expect(counted).toBeVisible();
  await counted.evaluate((node) => {
    (node as unknown as { kept: boolean }).kept = true;
  });
  await page.evaluate(
    (lines) =>
      (
        window as unknown as { ADE_DIALOGUE_APPEND(lines: unknown[]): void }
      ).ADE_DIALOGUE_APPEND(lines),
    [note(2400, "task_update")],
  );
  // The number grows in the line that stands, in a log that announces nothing.
  const raised = dialogue.getByText("Сообщения от фоновых задач: 3");
  await expect(raised).toBeVisible();
  expect(
    await raised.evaluate(
      (node) => (node as unknown as { kept?: boolean }).kept,
    ),
  ).toBe(true);
  await expect(dialogue.getByRole("listitem")).toHaveCount(5);
  await expect(dialogue.getByRole("log")).toHaveAttribute("aria-live", "off");
  await shot(page.locator(".project-terminals"), info, "notices-390");
});

/** One message of the person at 390, with the places of what they pasted. */
async function openPaste(page: Page, text: string, paste: string) {
  const start = text.indexOf(paste);
  await open(page, {
    width: 390,
    lines: [
      {
        offset: 0,
        end: 400,
        items: [
          {
            kind: "message",
            offset: 0,
            n: 0,
            at,
            role: "user",
            text,
            truncated: false,
            pastes: [{ start, end: start + paste.length }],
          },
        ],
      },
    ],
  });
  await page
    .getByRole("group", { name: "Что показать у роли" })
    .getByRole("button", { name: "Диалог" })
    .click();
  return page.getByRole("region", { name: "Диалог" });
}

test("a paste is a block of its own and copies with its lines @webkit", async ({
  page,
}, info) => {
  const paste = [
    "Отчёт о сборке:",
    "  шаг 2 упал",
    "<warning>путь</warning>",
  ].join("\n");
  const dialogue = await openPaste(
    page,
    `Вот что выдала сборка:\n${paste}\nПочему?`,
    paste,
  );
  const block = dialogue.locator("blockquote");
  await expect(block).toBeVisible();
  expect(await block.textContent()).toBe(paste);
  // The typed words stand outside the block, in the same message.
  await expect(dialogue.locator(".dialogue-message p")).toHaveText([
    "Вот что выдала сборка:",
    "Почему?",
  ]);
  // What a selection of the block takes is the paste, line breaks and all.
  const copied = await block.evaluate((node) => {
    const selection = getSelection();
    selection?.selectAllChildren(node);
    return selection?.toString();
  });
  expect(copied).toBe(paste);
  await shot(page.locator(".project-terminals"), info, "paste-390");
});

test("a pasted line without spaces wraps inside its block and keeps the page's width @webkit", async ({
  page,
}) => {
  const paste = `/var/log/${"segment0123456789".repeat(18)}`;
  const dialogue = await openPaste(page, paste, paste);
  const block = dialogue.locator("blockquote");
  await expect(block).toBeVisible();
  expect(
    await block.evaluate((node) => node.scrollWidth - node.clientWidth),
  ).toBeLessThanOrEqual(0);
  expect(
    await dialogue
      .getByRole("log")
      .evaluate((node) => node.scrollWidth - node.clientWidth),
  ).toBeLessThanOrEqual(0);
  expect(
    await page.evaluate(() => document.documentElement.scrollWidth),
  ).toBeLessThanOrEqual(390);
});

test("a paste of thousands of lines is one text and the dialogue answers @webkit", async ({
  page,
}) => {
  // The longest text that can arrive is 8,000 characters: here 4,000 lines.
  const paste = "x\n".repeat(4000).slice(0, -1);
  const dialogue = await openPaste(page, paste, paste);
  const block = dialogue.locator("blockquote");
  await expect(block).toBeVisible();
  // One text node, not an element for each line.
  expect(
    await block.evaluate((node) => [
      node.childElementCount,
      node.textContent?.split("\n").length,
    ]),
  ).toEqual([0, 4000]);
  // To the top and back, painted both ways, within a generous bound.
  const took = await dialogue.getByRole("log").evaluate(async (log) => {
    const painted = () =>
      new Promise((resolve) =>
        requestAnimationFrame(() => requestAnimationFrame(resolve)),
      );
    const from = performance.now();
    log.scrollTop = 0;
    await painted();
    log.scrollTop = log.scrollHeight;
    await painted();
    return performance.now() - from;
  });
  expect(took).toBeLessThan(2000);
});

test("«Диалог» in the role tab's header brings the dialogue to the keyboard", async ({
  page,
}) => {
  await open(page, { width: 390, lines: conversation(4) });
  await page
    .getByRole("region", { name: "Агент", exact: true })
    .getByRole("button", { name: "Диалог" })
    .click();
  const dialogue = page.getByRole("region", { name: "Диалог" });
  await expect(dialogue).toBeVisible();
  await expect(dialogue.getByRole("log")).toBeFocused();
});

test("a line added to the record shows and the rest is not drawn again", async ({
  page,
}) => {
  await open(page, { width: 1440, lines: conversation(6) });
  const dialogue = page.getByRole("region", { name: "Диалог" });
  const first = dialogue.getByText("Готово (5): всё зелёное.");
  await expect(first).toBeVisible();
  await first.evaluate((node) => {
    (node as unknown as { kept: boolean }).kept = true;
  });
  const last = (await page.evaluate(
    () =>
      (window as unknown as { ADE_DIALOGUE_REQUESTS: unknown[] })
        .ADE_DIALOGUE_REQUESTS.length,
  )) as number;
  const base = 400 * 1000;
  await page.evaluate(
    ({ base, at }) => {
      (
        window as unknown as { ADE_DIALOGUE_APPEND(lines: unknown[]): void }
      ).ADE_DIALOGUE_APPEND([
        {
          offset: base,
          end: base + 400,
          items: [
            {
              kind: "message",
              offset: base,
              n: 0,
              at,
              role: "user",
              text: "Новая реплика из записи",
              truncated: false,
            },
          ],
        },
      ]);
    },
    { base, at },
  );
  // The bridge's file ends where the last line does; the new line follows it.
  await expect(dialogue.getByText("Новая реплика из записи")).toBeVisible();
  expect(
    await first.evaluate(
      (node) => (node as unknown as { kept?: boolean }).kept,
    ),
  ).toBe(true);
  const requests = (await page.evaluate(
    () =>
      (window as unknown as { ADE_DIALOGUE_REQUESTS: { after?: number }[] })
        .ADE_DIALOGUE_REQUESTS,
  )) as { after?: number }[];
  expect(requests.length).toBeGreaterThan(last);
  expect(requests.at(-1)?.after).toBeGreaterThan(0);
});

// ADE-823. An update of the tab is not another tab: the Dialogue is not read
// anew, so a reader stays where they are.
test(
  "a reader above the end keeps the place through an update of the tab (ADE-823)",
  { tag: "@webkit" },
  async ({ page }) => {
    await open(page, { width: 1440, height: 700, lines: conversation(60) });
    const dialogue = page.getByRole("region", { name: "Диалог" });
    await expect(
      dialogue.getByText("Готово (59): один тест падает, правлю разбор даты."),
    ).toBeInViewport();
    const log = dialogue.getByRole("log");
    const drawn = () =>
      page.evaluate(
        () =>
          new Promise((resolve) =>
            requestAnimationFrame(() => requestAnimationFrame(resolve)),
          ),
      );
    const reads = () =>
      page.evaluate(
        () =>
          (window as unknown as { ADE_DIALOGUE_REQUESTS: unknown[] })
            .ADE_DIALOGUE_REQUESTS.length,
      );
    const update = async (state: "running" | "waiting_input") => {
      const before = await reads();
      const next = roleTab("verified");
      next.agent!.state = state;
      await page.evaluate(
        (value) =>
          (
            window as unknown as {
              ADE_DIALOGUE_NEXT_GENERATION(next: unknown): void;
            }
          ).ADE_DIALOGUE_NEXT_GENERATION(value),
        next,
      );
      // The overview has a header of the same tab too.
      await expect(
        page
          .getByRole("tabpanel", { name: "Терминалы" })
          .locator(".role-tab-state"),
      ).toHaveAttribute("data-state", state);
      // The update asks the core; give its answer a bounded time to be drawn.
      await expect.poll(reads).toBeGreaterThan(before);
      await page.waitForTimeout(300);
      await drawn();
    };

    const place = await log.evaluate((node) => {
      node.scrollTop = Math.round((node.scrollHeight - node.clientHeight) / 2);
      return node.scrollTop;
    });
    await drawn();
    await update("running");
    expect(await log.evaluate((node) => node.scrollTop)).toBe(place);

    // At the end it goes on following.
    await log.evaluate((node) => {
      node.scrollTop = node.scrollHeight;
    });
    await drawn();
    await update("waiting_input");
    await page.evaluate(
      ({ at }) =>
        (
          window as unknown as { ADE_DIALOGUE_APPEND(lines: unknown[]): void }
        ).ADE_DIALOGUE_APPEND([
          {
            offset: 400 * 1000,
            end: 400 * 1001,
            items: [
              {
                kind: "message",
                offset: 400 * 1000,
                n: 0,
                at,
                role: "assistant",
                text: "Новая реплика из записи",
                truncated: false,
              },
            ],
          },
        ]),
      { at },
    );
    await expect(
      dialogue.getByText("Новая реплика из записи"),
    ).toBeInViewport();
  },
);

test("older messages load as the owner reaches the top", async ({ page }) => {
  await open(page, { width: 1440, lines: conversation(60) });
  const dialogue = page.getByRole("region", { name: "Диалог" });
  await expect(dialogue.getByText("Запрос 59:")).toBeVisible();
  await expect(dialogue.getByText("Запрос 0:")).toHaveCount(0);
  const log = dialogue.getByRole("log");
  for (let step = 0; step < 12; step += 1) {
    await log.evaluate((node) => {
      node.scrollTop = 0;
    });
    if ((await dialogue.getByText("Запрос 0:").count()) > 0) break;
    await page.waitForTimeout(150);
  }
  await expect(dialogue.getByText("Запрос 0:")).toHaveCount(1);
});

for (const client of ["claude", "codex"] as const) {
  test(`a session recorded from ${client} shows its turns, calls, failed call and error`, async ({
    page,
  }, info) => {
    const exceptions: string[] = [];
    page.on("pageerror", (error) => exceptions.push(error.message));
    await open(page, { width: 1440, lines: recorded(client) });
    const dialogue = page.getByRole("region", { name: "Диалог" });
    await expect(dialogue).toBeVisible();
    await expect(dialogue.getByText("TOOL_OK run a command")).toBeVisible();
    await expect(dialogue.getByText("Running the command now.")).toHaveCount(2);
    const calls = dialogue.locator("details.dialogue-tool");
    await expect(calls).toHaveCount(2);
    await expect(calls.first()).not.toHaveAttribute("open", "");
    await expect(calls.first()).toContainText("echo hello from the tool");
    await calls.first().locator("summary").click();
    await expect(calls.first()).toContainText("hello from the tool");
    const failed = dialogue.locator("details.dialogue-tool[data-failed]");
    await expect(failed).toHaveCount(1);
    await expect(failed).toHaveAttribute("open", "");
    await expect(failed).toContainText("ls /nonexistent-dir-for-the-recording");
    await expect(failed).toContainText("No such file or directory");
    await expect(dialogue.getByRole("note")).toContainText(
      "The recorded request was refused by the fake server",
    );
    await expect(dialogue.getByText("API_ERROR ask something")).toBeVisible();
    const frame = page.locator(".project-terminals .role-view");
    const stopped = frame.locator(".role-view-terminal .stopped-role");
    await expect(stopped).toBeVisible();
    const terminalBox = (await frame
      .locator(".role-view-terminal")
      .boundingBox())!;
    const dialogueBox = (await dialogue.boundingBox())!;
    const frameBox = (await frame.boundingBox())!;
    expect(dialogueBox.x).toBeGreaterThan(terminalBox.x + terminalBox.width);
    expect(dialogueBox.y).toBeCloseTo(terminalBox.y, 0);
    expect(dialogueBox.x + dialogueBox.width).toBeCloseTo(
      frameBox.x + frameBox.width,
      0,
    );
    // The window and its core are one build: no mismatch banner on this screen.
    await expect(page.getByText("осталось от другой сборки")).toHaveCount(0);
    // An unknown account or usage is a dash, not a sentence.
    const header = page.getByRole("region", { name: "Агент", exact: true });
    await expect(header).not.toContainText("Нет данных");
    await shot(page, info, `recorded-${client}-1440`);
    expect(exceptions).toEqual([]);
  });
}

test("following a record that grows past the cap holds the newest blocks and offers the rest as older", async ({
  page,
}) => {
  await open(page, { width: 1440, lines: conversation(6) });
  const dialogue = page.getByRole("region", { name: "Диалог" });
  await expect(dialogue.getByText("Готово (5): всё зелёное.")).toBeVisible();
  const base = 400 * 1000;
  await page.evaluate(
    ({ base, at }) => {
      const lines = Array.from({ length: 700 }, (_, index) => {
        const offset = base + index * 400;
        return {
          offset,
          end: offset + 400,
          items: [
            {
              kind: "message",
              offset,
              n: 0,
              at,
              role: "assistant",
              text: `Строка ${index}`,
              truncated: false,
            },
          ],
        };
      });
      (
        window as unknown as { ADE_DIALOGUE_APPEND(lines: unknown[]): void }
      ).ADE_DIALOGUE_APPEND(lines);
    },
    { base, at },
  );
  await expect(dialogue.getByText("Строка 699")).toBeVisible();
  const held = await dialogue.locator(".dialogue-list > li").count();
  expect(held).toBeLessThanOrEqual(600);
  expect(held).toBeGreaterThan(500);
  // The oldest blocks went: the first request of the conversation is not drawn,
  // and the way to older ones is offered.
  await expect(dialogue.getByText("Запрос 0:")).toHaveCount(0);
  await expect(
    dialogue.getByRole("button", { name: "Более ранние сообщения" }),
  ).toBeVisible();
});

for (const width of [390, 1440]) {
  test(`an unverified binding says why there is no dialogue at ${width}px`, async ({
    page,
  }, info) => {
    await open(page, {
      width,
      lines: [],
      verification: "unverified",
      reason: "session_unverified",
    });
    if (width < 1120) {
      await page
        .getByRole("group", { name: "Что показать у роли" })
        .getByRole("button", { name: "Диалог" })
        .click();
    }
    const dialogue = page.getByRole("region", { name: "Диалог" });
    await expect(dialogue).toContainText("не может подтвердить");
    await expect(dialogue.getByRole("log")).toHaveCount(0);
    await shot(
      width < 700 ? page.locator(".project-terminals") : page,
      info,
      `unverified-${width}`,
    );
  });
}

for (const width of [390, 1440]) {
  for (const state of ["no-record", "read-error"] as const) {
    test(`dialogue shows ${state} at ${width}px`, async ({ page }, info) => {
      const noRecord = state === "no-record";
      await open(page, {
        width,
        height: width === 390 ? 844 : 900,
        lines: [],
        verification: noRecord ? "pending" : "verified",
        readError: {
          code: noRecord ? "not_found" : "internal",
          message: noRecord
            ? "No such entity"
            : "The operation could not be completed",
          retryable: false,
          admitted: false,
          details: noRecord
            ? { kind: "role_tab", id: terminalId }
            : { incident: epoch },
        },
      });
      if (width === 390) {
        await page
          .getByRole("group", { name: "Что показать у роли" })
          .getByRole("button", { name: "Диалог" })
          .click();
      }
      const dialogue = page.getByRole("region", { name: "Диалог" });
      const error = dialogue.locator(".core-error");
      const retry = dialogue.getByRole("button", { name: "Повторить" });
      if (noRecord) {
        const status = dialogue.getByRole("status");
        await expect(status).toHaveText("Записи сессии пока нет.");
        await expect(status).toHaveClass(/\bmuted\b/);
        await expect(status).toBeInViewport();
        await expect(error).toHaveCount(0);
        await expect(retry).toHaveCount(0);
      } else {
        await expect(
          error.getByText("Не удалось прочитать диалог."),
        ).toBeInViewport();
        await expect(retry).toBeInViewport();
      }
      await shot(page, info, `dialogue-${state}-${width}`);
    });
  }
}

for (const locale of ["ru", "en"] as const) {
  for (const width of [390, 1024, 1200, 1440]) {
    test(`kept Codex dialogue setup and verified rollout at ${width}px (${locale})`, async ({
      page,
    }, info) => {
      const ru = locale === "ru";
      await page.addInitScript((value) => {
        localStorage.setItem("ade.ui.language.v1", value);
      }, locale);
      await open(page, {
        width,
        lines: recorded("codex"),
        verification: "pending",
        reason: "session_pending",
        codexSetup: {
          hooks_path: "/accounts/codex/hooks.json",
          state: "missing",
          launch_shape: true,
          hook_revision: "a".repeat(64),
          launcher: "/home/owner/.npm-global/bin/codex",
        },
      });
      const title = ru ? "Диалог" : "Dialogue";
      const header = page.locator(".terminal-head[data-role]");
      const facts = header.locator(".role-tab-facts");
      await expect(facts.locator("dd")).toHaveText([
        "GPT-5.5",
        ru ? "Высокое" : "High",
      ]);
      const layout = await facts.locator("dd").evaluateAll((values) => {
        const range = document.createRange();
        return values.map((value) => {
          range.selectNodeContents(value);
          return {
            separator: getComputedStyle(
              value.parentElement!,
              "::before",
            ).content.includes("·"),
            lines: range.getClientRects().length,
          };
        });
      });
      expect(layout).toEqual([
        { separator: false, lines: 1 },
        { separator: false, lines: 1 },
      ]);

      for (const name of [
        title,
        ru ? "Ещё действия" : "More actions",
        ru ? "Новый терминал" : "New terminal",
        ru ? "Терминал с агентом" : "Terminal with an agent",
      ]) {
        const button = header.getByRole("button", { name, exact: true });
        await expect(button).toBeVisible();
        if (name === title) {
          await expect(button).toHaveText(name);
          await expect(button).toHaveAttribute(
            "aria-pressed",
            width >= 1120 ? "true" : "false",
          );
        } else {
          await expect(button).toHaveAttribute("aria-label", name);
          await expect(button).toHaveAttribute("title", name);
        }
      }
      if (width >= 1200) {
        await expect(
          page.getByRole("navigation", { name: ru ? "Разделы" : "Sections" }),
        ).toBeVisible();
      }
      if (width > 390) {
        await expect(
          page.getByRole("navigation", { name: ru ? "Проекты" : "Projects" }),
        ).toBeVisible();
      }
      await shot(page, info, `ade-287-agent-header-${width}-${locale}`);

      if (width < 1120) {
        await page
          .getByRole("group", {
            name: ru ? "Что показать у роли" : "What to show for the role",
          })
          .getByRole("button", { name: title })
          .click();
      }
      const dialogue = page.getByRole("region", { name: title });
      const status = dialogue.getByRole("status");
      await expect(status).toContainText(
        ru ? "нет нужных хуков" : "hooks are missing",
      );
      await expect(status).toContainText(
        ru ? "Роль остановлена." : "The role is stopped.",
      );
      const terminalFallback = ru
        ? "Говорите с агентом в терминале."
        : "Talk to the agent in the terminal.";
      await expect(status).not.toContainText(terminalFallback);
      await expect(dialogue.getByRole("log")).toHaveCount(0);
      const setup = dialogue.getByRole("button", {
        name: ru
          ? "Добавить хуки adehq в профиль Codex"
          : "Add adehq hooks to the Codex profile",
      });
      const launcher = dialogue.getByRole("button", {
        name: ru
          ? "Использовать официальный Codex в adehq"
          : "Use official Codex in adehq",
      });
      const details = dialogue.getByText(ru ? "Подробнее" : "Details", {
        exact: true,
      });
      const recheck = dialogue.getByRole("button", {
        name: ru ? "Проверить ещё раз" : "Check again",
      });
      if (width === 390) {
        await recheck.evaluate((button) =>
          button.scrollIntoView({ block: "center", behavior: "instant" }),
        );
      }
      await expect(status).toBeVisible();
      await expect(setup).toBeVisible();
      await expect(launcher).toBeVisible();
      await expect(details).toBeVisible();
      await expect(recheck).toBeVisible();
      // Inspect the rendered text, including every action label. Container intersection
      // ratios can vary at subpixel boundaries without clipping any text.
      await expect
        .poll(async () =>
          (
            await Promise.all(
              [status, setup, launcher, details, recheck].map(clippedSetupText),
            )
          ).flat(),
        )
        .toEqual([]);
      await shot(page, info, `codex-pending-${width}-${locale}`);
      await details.click();
      await expect(
        dialogue.getByText("/home/owner/.npm-global/bin/codex"),
      ).toBeVisible();
      await expect(dialogue.getByText(/PATH/)).toBeVisible();
      await details.click();
      const changes = () =>
        page.evaluate(
          () =>
            (window as unknown as { ADE_DIALOGUE_CODEX_CHANGES: unknown[] })
              .ADE_DIALOGUE_CODEX_CHANGES,
        );
      await recheck.click();
      expect(await changes()).toEqual([]);
      await setup.click();
      await expect(status).toContainText("/hooks");
      await expect(setup).toHaveCount(0);
      await shot(page, info, `codex-approval-needed-${width}-${locale}`);
      await launcher.click();
      await expect(status).toContainText(
        ru
          ? "будет использовать выбранную установку Codex"
          : "will use the selected Codex installation",
      );
      expect(await changes()).toEqual([
        { kind: "add_hooks", revision: "a".repeat(64) },
        { kind: "use_launcher", path: "/home/owner/.npm-global/bin/codex" },
      ]);

      await page.evaluate(() => {
        (
          window as unknown as { ADE_DIALOGUE_APPROVE_HOOKS: () => void }
        ).ADE_DIALOGUE_APPROVE_HOOKS();
      });
      await recheck.click();
      await expect(status).toContainText(
        ru ? "Codex сохранил подтверждение" : "Codex has saved an approval",
      );
      await expect(status).not.toContainText(terminalFallback);
      await expect(status).not.toContainText("/hooks");
      await expect(dialogue.getByRole("log")).toHaveCount(0);
      await shot(page, info, `codex-approved-stopped-${width}-${locale}`);

      const showRunning = (verification: "pending" | "verified") => {
        const next = roleTab(verification, "codex");
        next.generation = 2;
        next.state = "running";
        next.exit = null;
        if (next.agent) {
          next.agent.state =
            verification === "pending" ? "unknown" : "waiting_input";
        }
        return page.evaluate((terminal) => {
          (
            window as unknown as {
              ADE_DIALOGUE_NEXT_GENERATION: (next: Common_Terminal) => void;
            }
          ).ADE_DIALOGUE_NEXT_GENERATION(terminal);
        }, next);
      };
      await showRunning("pending");
      await expect(status).toContainText(
        ru
          ? "Сессия Codex подключится после первого сообщения в терминале."
          : "The Codex session links after your first message in the terminal.",
      );
      await expect(status).not.toContainText("/hooks");
      await expect(dialogue.getByRole("log")).toHaveCount(0);
      await expect.poll(() => clippedSetupText(status)).toEqual([]);
      await shot(page, info, `codex-first-message-${width}-${locale}`);

      await showRunning("verified");
      await expect(dialogue.getByRole("log")).toBeVisible();
      await expect(dialogue.locator(".dialogue-message").first()).toBeVisible();
      await expect(setup).toHaveCount(0);
      await shot(page, info, `codex-verified-${width}-${locale}`);
    });
  }
}

test("measure: 5,000 lines, first render and one append", async ({
  page,
}, info) => {
  test.skip(!process.env.ADE_MEASURE, "run with ADE_MEASURE=1");
  const lines = conversation(1000);
  await page.addInitScript(() => {
    new MutationObserver((_, observer) => {
      const list = document.querySelector(".dialogue-list");
      if (list?.textContent?.includes("Запрос 999:")) {
        (window as unknown as { ADE_FIRST_BLOCKS?: number }).ADE_FIRST_BLOCKS =
          performance.now();
        observer.disconnect();
      }
    }).observe(document, { childList: true, subtree: true });
  });
  await open(page, { width: 1440, lines });
  const dialogue = page.getByRole("region", { name: "Диалог" });
  await expect(dialogue.getByText("Запрос 999:")).toBeVisible();
  const first = await page.evaluate(() => {
    const w = window as unknown as {
      ADE_FIRST_BLOCKS?: number;
      ADE_FIRST_READ?: number;
    };
    return (w.ADE_FIRST_BLOCKS ?? 0) - (w.ADE_FIRST_READ ?? 0);
  });
  const timings = await page.evaluate(
    async (base) => {
      const w = window as unknown as {
        ADE_DIALOGUE_APPEND(lines: unknown[]): void;
      };
      const root = document.querySelector(".dialogue-list");
      const waits: number[] = [];
      for (let run = 0; run < 20; run += 1) {
        const text = `Append ${run}`;
        const offset = base + run * 400;
        const before = performance.now();
        const seen = new Promise<void>((resolve) => {
          const watch = new MutationObserver(() => {
            if (root?.textContent?.includes(text)) {
              watch.disconnect();
              resolve();
            }
          });
          if (root) watch.observe(root, { childList: true, subtree: true });
        });
        w.ADE_DIALOGUE_APPEND([
          {
            offset,
            end: offset + 400,
            items: [
              {
                kind: "message",
                offset,
                n: 0,
                role: "assistant",
                text,
                truncated: false,
              },
            ],
          },
        ]);
        await seen;
        waits.push(performance.now() - before);
        await new Promise((resolve) => setTimeout(resolve, 50));
      }
      return waits;
    },
    lines.at(-1)?.end ?? 0,
  );
  const sorted = [...timings].sort((a, b) => a - b);
  const held = await page.locator(".dialogue-list > li").count();
  console.log(
    `ADE-83 measure: lines=${lines.length} items=${lines.reduce((sum, line) => sum + line.items.length, 0)} first_render_ms=${first.toFixed(0)} held_blocks=${held} append_ms_median=${sorted[10]?.toFixed(1)} append_ms_max=${sorted.at(-1)?.toFixed(1)}`,
  );
  await shot(dialogue, info, "measure-5000");
});

type OutputFixture = {
  ADE_OUTPUT_INPUTS: unknown[];
  ADE_OUTPUT_OPENED: unknown[];
  ADE_OUTPUT_COPIES: string[];
  ADE_OUTPUT_PAINT(text: string): void;
};

const outputLabels = {
  en: {
    actions: "Output actions",
    close: "Close",
    dialogue: "Dialogue",
    open: "Open in browser",
    onPhone: "Open on phone",
    copy: "Copy",
    path: "Copy path",
    link: "Copy link",
    partial: "Copy visible text",
    attached: "Detach",
    detached: "Attach",
  },
  ru: {
    actions: "Действия с выводом",
    close: "Закрыть",
    dialogue: "Диалог",
    open: "Открыть в браузере",
    onPhone: "Открыть на телефоне",
    copy: "Копировать",
    path: "Копировать путь",
    link: "Копировать ссылку",
    partial: "Копировать видимый текст",
    attached: "Отключить",
    detached: "Подключить",
  },
};

const linkTarget = "https://destination.example/guide";
const setupTarget = "https://destination.example/setup";
const bareTarget = "https://destination.example/run";
const inlineExample = "[Example](https://destination.example/example)";
const hostTarget = "http://127.0.0.1:8800/guide";
const literalHtml = "<strong data-fixture-html>Raw HTML</strong>";
const unsafeLink = "[Unsafe](javascript:void(0))";
const request = `See [Guide](${linkTarget}) and ~/scratch/request.md:2`;
const shellLine =
  "$ printf '%s' 'this command spans more than one terminal row'";
const command = "printf '%s' 'with spaces'\ncat <<'END'\n\tline  \nEND";
const partialCommand = "printf '%s' 'visible";
const initialOutput = [
  shellLine,
  "./docs/build.md:3:2",
  hostTarget,
  `\x1b]8;;${linkTarget}\x07Guide\x1b]8;;\x07`,
].join("\r\n");

function outputDialogue(): Line[] {
  return [
    {
      offset: 0,
      end: 400,
      items: [
        {
          kind: "message",
          offset: 0,
          n: 0,
          at,
          role: "user",
          truncated: false,
          text: request,
        },
      ],
    },
    {
      offset: 400,
      end: 800,
      items: [
        {
          kind: "message",
          offset: 400,
          n: 0,
          at,
          role: "assistant",
          truncated: true,
          text: [
            "Run this from the project:",
            "```bash",
            command,
            "```",
            `Here's the [Guide](${linkTarget}) when it's ready.`,
            `Open "[Setup](${setupTarget})" or «${bareTarget}».`,
            `Local preview: \`${hostTarget}\`. Example: \`${inlineExample}\``,
            `${literalHtml} ${unsafeLink}`,
            "```sh",
            partialCommand,
          ].join("\n"),
        },
      ],
    },
  ];
}

for (const locale of ["ru", "en"] as const) {
  for (const width of [390, 1024, 1200, 1440]) {
    test(`output actions in the role shell at ${width}px (${locale})`, async ({
      page,
    }, info) => {
      const labels = outputLabels[locale];
      const phone = width === 390;
      const mode = phone ? (locale === "en" ? "lan" : "denied") : "clipboard";
      await page.addInitScript(
        ({ locale, mode }) => {
          localStorage.setItem("ade.ui.language.v1", locale);
          const copies: string[] = [];
          Object.assign(window, { ADE_OUTPUT_COPIES: copies });
          Object.defineProperty(navigator, "clipboard", {
            value:
              mode === "lan"
                ? undefined
                : {
                    async writeText(value: string) {
                      if (mode === "denied")
                        throw new DOMException(
                          "Denied for this test",
                          "NotAllowedError",
                        );
                      copies.push(value);
                    },
                  },
          });
          if (mode === "lan") {
            document.execCommand = (operation) => {
              const field = document.activeElement;
              if (operation === "copy" && field instanceof HTMLTextAreaElement)
                copies.push(
                  field.value.slice(field.selectionStart, field.selectionEnd),
                );
              return false;
            };
          }
        },
        { locale, mode },
      );
      await open(page, {
        width,
        lines: outputDialogue(),
        output: phone
          ? "Earlier output\r\n".repeat(240) + initialOutput
          : initialOutput,
        phone,
      });
      if (!phone) {
        await expectColumns(page);
        await expect(page.locator("nav.rail .project-list")).toBeVisible();
      }
      const terminal = page.locator(".role-view-terminal");
      await expect(terminal.locator(".terminal-screen")).toHaveAttribute(
        "data-attachment",
        "attached",
      );
      await terminal.getByRole("button", { name: labels.actions }).click();
      const actions = terminal.getByRole("region", { name: labels.actions });
      const guide = actions
        .locator(".output-row")
        .filter({ hasText: linkTarget });
      await expect(
        actions.locator(".output-value").filter({ hasText: shellLine }),
      ).toHaveCount(1);
      await expect(
        actions.getByText("./docs/build.md:3:2", { exact: true }),
      ).toBeVisible();
      await expect(guide.getByText("Guide", { exact: true })).toBeVisible();
      await expect(
        guide.getByText("destination.example", { exact: true }),
      ).toBeVisible();
      await actions.scrollIntoViewIfNeeded();
      if (phone) await guide.scrollIntoViewIfNeeded();
      await expectColumns(page);
      await shot(page, info, `ade-249-${locale}-${width}-terminal`);

      const copyLink = guide.getByRole("button", {
        name: labels.link,
        exact: true,
      });
      if (mode === "denied") {
        const preview = guide.locator(".output-value");
        await preview.dispatchEvent("pointerdown", {
          pointerType: "touch",
          clientX: 10,
          clientY: 10,
        });
        await expect(copyLink).toBeFocused();
        await preview.dispatchEvent("pointerup", { pointerType: "touch" });
        expect(
          await page.evaluate(
            () => (window as unknown as OutputFixture).ADE_OUTPUT_COPIES,
          ),
        ).toEqual([]);
      }
      await copyLink.click();
      if (phone) {
        const field = guide.getByRole("textbox");
        await expect(field).toHaveValue(linkTarget);
        await expect(field).toBeFocused();
        // The scan's start has already moved past row zero. Wait for the
        // new item so these assertions see the refreshed panel.
        await page.evaluate(() =>
          (window as unknown as OutputFixture).ADE_OUTPUT_PAINT(
            "\r\n" + "New output\r\n".repeat(12) + "./scan-stable.md",
          ),
        );
        await expect(
          actions.getByText("./scan-stable.md", { exact: true }),
        ).toBeAttached();
        await expect(field).toHaveValue(linkTarget);
        await expect(field).toBeFocused();
        expect(
          await field.evaluate((element: HTMLTextAreaElement) => [
            element.selectionStart,
            element.selectionEnd,
          ]),
        ).toEqual([0, linkTarget.length]);
        if (mode === "lan") {
          expect(
            await page.evaluate(
              () => (window as unknown as OutputFixture).ADE_OUTPUT_COPIES,
            ),
          ).toEqual([linkTarget]);
        }
        const openLink = guide.getByRole("button", { name: labels.onPhone });
        await page
          .context()
          .route(linkTarget, (route) =>
            route.fulfill({ body: "Test destination" }),
          );
        const popupPromise = page.context().waitForEvent("page");
        await openLink.click();
        const popup = await popupPromise;
        await expect(popup).toHaveURL(linkTarget);
        expect(await popup.evaluate(() => window.opener === null)).toBe(true);
        expect(await popup.evaluate(() => document.referrer)).toBe("");
        await popup.close();
        await expect(
          actions
            .locator(".output-row")
            .filter({ hasText: "127.0.0.1" })
            .getByRole("button", { name: labels.onPhone }),
        ).toHaveCount(0);
      } else {
        await guide
          .getByRole("button", { name: labels.open, exact: true })
          .click();
        expect(
          await page.evaluate(
            () => (window as unknown as OutputFixture).ADE_OUTPUT_OPENED,
          ),
        ).toEqual([{ target: linkTarget }]);
        expect(
          await page.evaluate(
            () => (window as unknown as OutputFixture).ADE_OUTPUT_COPIES,
          ),
        ).toEqual([linkTarget]);
      }

      await expect(
        actions
          .locator(".output-row")
          .filter({ hasText: shellLine })
          .getByRole("button", { name: labels.copy, exact: true }),
      ).toBeVisible();
      if (phone) {
        await page.evaluate(() =>
          (window as unknown as OutputFixture).ADE_OUTPUT_PAINT(
            "\r\n" + "More output\r\n".repeat(210) + "./after-scroll.md",
          ),
        );
        await expect(
          actions.getByText("./after-scroll.md", { exact: true }),
        ).toBeVisible();
        await expect(guide).toHaveCount(0);
      }

      if (width === 1024 && locale === "en") {
        await actions
          .getByRole("button", { name: labels.path, exact: true })
          .click();
        expect(
          await page.evaluate(() =>
            (window as unknown as OutputFixture).ADE_OUTPUT_COPIES.at(-1),
          ),
        ).toBe("./docs/build.md:3:2");
        await page.evaluate(() =>
          (window as unknown as OutputFixture).ADE_OUTPUT_PAINT(
            "\r\x1b[2Khttps://replacement.example/",
          ),
        );
        await expect(guide).toHaveCount(0);
        await expect(
          actions.getByText("https://replacement.example/", { exact: true }),
        ).toBeVisible();
        await terminal
          .getByRole("button", { name: labels.attached, exact: true })
          .click();
        await terminal
          .getByRole("button", { name: labels.detached, exact: true })
          .click();
        await expect(
          actions.getByText("./fresh.md:8", { exact: true }),
        ).toBeVisible();
        await expect(
          actions.getByText("https://replacement.example/", { exact: true }),
        ).toHaveCount(0);
      }

      if (width < 1120) {
        await page
          .locator(".role-views")
          .getByRole("button", { name: labels.dialogue, exact: true })
          .click();
      } else {
        await actions
          .getByRole("button", { name: labels.close, exact: true })
          .click();
      }
      const dialogue = page.locator(".role-view-dialogue");
      const reply = dialogue.locator('[data-role="assistant"]');
      const complete = reply.locator('[data-kind="command"]');
      const partial = reply.locator('[data-kind="partial"]');
      const copy = complete.getByRole("button", {
        name: labels.copy,
        exact: true,
      });
      await expect(copy).toBeVisible();
      await expect
        .poll(() => complete.locator("pre code").textContent())
        .toBe(command);
      await expect(partial.locator("pre code")).toHaveText(partialCommand);
      const copyPartial = partial.getByRole("button", {
        name: labels.partial,
        exact: true,
      });
      await expect(copyPartial).toBeVisible();
      for (const [block, button, language, label] of [
        [complete, copy, "bash", labels.copy],
        [partial, copyPartial, "sh", labels.partial],
      ] as const) {
        await expect(button).toHaveAttribute("title", label);
        await expect(button).toHaveAttribute("aria-label", label);
        await expect(button.locator('svg[aria-hidden="true"]')).toBeVisible();
        const header = block.locator(".output-code-header");
        await expect(header.getByText(language, { exact: true })).toBeVisible();
        await expect(header.getByRole("button", { name: label })).toBeVisible();
        expect(
          await block.evaluate((element) => {
            const copy = element.querySelector(".output-code-copy")!;
            const language = element.querySelector(
              ".output-code-header .output-label",
            )!;
            const code = element.querySelector("pre")!;
            const buttonBounds = copy.getBoundingClientRect();
            const languageBounds = language.getBoundingClientRect();
            const codeBounds = code.getBoundingClientRect();
            return (
              buttonBounds.width <= 32 &&
              buttonBounds.right >= codeBounds.right - 1 &&
              buttonBounds.left >= languageBounds.right &&
              buttonBounds.bottom <= codeBounds.top
            );
          }),
        ).toBe(true);
      }
      await expect(dialogue.locator(".output-actions")).toHaveCount(0);
      const userMessage = dialogue.locator('[data-role="user"]');
      await expect(userMessage).toContainText(request);
      await expect(userMessage.getByRole("link")).toHaveCount(0);
      await expect(reply).not.toContainText("```");
      await expect(reply).toContainText(literalHtml);
      await expect(reply.locator("[data-fixture-html]")).toHaveCount(0);
      await expect(reply).toContainText(unsafeLink);
      await expect(reply.locator("code.markdown-code")).toHaveText(
        inlineExample,
      );
      const inline = reply.getByRole("link", { name: "Guide", exact: true });
      await expect(reply.getByRole("link")).toHaveCount(phone ? 3 : 4);
      const setup = reply.getByRole("link", { name: "Setup", exact: true });
      await expect(setup).toHaveAttribute("href", setupTarget);
      await expect(
        reply.getByRole("link", { name: bareTarget, exact: true }),
      ).toHaveAttribute("href", bareTarget);
      const hostLink = reply.getByRole("link", {
        name: hostTarget,
        exact: true,
      });
      if (phone) {
        await expect(hostLink).toHaveCount(0);
        await expect(
          reply.getByText(hostTarget, { exact: true }),
        ).toBeVisible();
      } else {
        await expect(hostLink).toHaveAttribute("href", hostTarget);
      }
      await expect(inline).toHaveAttribute("href", linkTarget);
      await expect(inline).toHaveAttribute("rel", "noopener noreferrer");
      for (const [label, target] of [
        ["Guide", linkTarget],
        ["Setup", setupTarget],
      ] as const) {
        const link = page.getByRole("link", { name: label, exact: true });
        const preview = reply
          .locator(".dialogue-link-preview")
          .filter({ has: link });
        await expect(preview).toHaveText(`${label} (destination.example)`, {
          useInnerText: true,
        });
        await expect(preview.locator(".dialogue-link-url")).toBeHidden();
        await expect(preview.getByRole("link")).toHaveAccessibleDescription(
          target,
        );
      }
      await inline.scrollIntoViewIfNeeded();
      await shot(page, info, `ade-291-${locale}-${width}-dialogue`);
      const urlPreview = reply
        .getByRole("tooltip")
        .filter({ hasText: linkTarget });
      if (!phone) {
        await inline.hover();
        await expect(urlPreview).toBeVisible();
        await page.mouse.move(0, 0);
        await expect(urlPreview).toBeHidden();
      }
      await inline.focus();
      await expect(urlPreview).toHaveText(linkTarget);
      await inline.evaluate((element) => element.blur());
      await expect(urlPreview).toBeHidden();
      if (phone) {
        await inline.dispatchEvent("pointerdown", { pointerType: "touch" });
        await expect(inline).toBeFocused();
        await expect(urlPreview).toBeVisible();
        await inline.dispatchEvent("pointerup", { pointerType: "touch" });
        const navigated = await inline.evaluate((element) =>
          element.dispatchEvent(
            new MouseEvent("click", {
              bubbles: true,
              cancelable: true,
              detail: 1,
            }),
          ),
        );
        expect(navigated).toBe(false);
        await inline.evaluate((element) => element.blur());
        const popupPromise = page.context().waitForEvent("page");
        await inline.click();
        const popup = await popupPromise;
        await expect(popup).toHaveURL(linkTarget);
        await popup.close();
      } else {
        await inline.click();
        expect(
          await page.evaluate(
            () => (window as unknown as OutputFixture).ADE_OUTPUT_OPENED,
          ),
        ).toEqual([{ target: linkTarget }, { target: linkTarget }]);
      }
      await copy.click();
      await copyPartial.click();
      if (phone) {
        await expect(complete.getByRole("textbox")).toHaveValue(command);
        await expect(partial.getByRole("textbox")).toHaveValue(partialCommand);
      } else {
        expect(
          await page.evaluate(
            () => (window as unknown as OutputFixture).ADE_OUTPUT_COPIES,
          ),
        ).toEqual(
          width === 1024 && locale === "en"
            ? [linkTarget, "./docs/build.md:3:2", command, partialCommand]
            : [linkTarget, command, partialCommand],
        );
      }

      expect(
        await page.evaluate(
          () => (window as unknown as OutputFixture).ADE_OUTPUT_INPUTS,
        ),
      ).toEqual([]);
    });
  }
}

// WebKit: the focus decides who gets the key, in the engine of the window on
// Linux and Mac. 1440, where the dialogue stands beside the terminal.
test(
  "Esc in the terminal closes an address under the mouse and still reaches the agent (ADE-726)",
  { tag: "@webkit" },
  async ({ page }) => {
    await open(page, {
      width: 1440,
      lines: [
        {
          offset: 0,
          end: 400,
          items: [
            {
              kind: "message",
              offset: 0,
              n: 0,
              at,
              role: "assistant",
              truncated: false,
              text: `The steps are in the [guide](${linkTarget}).`,
            },
          ],
        },
      ],
      output: "$ ready",
    });
    const terminal = page.locator(".role-view-terminal");
    await expect(terminal.locator(".terminal-screen")).toHaveAttribute(
      "data-attachment",
      "attached",
    );
    const dialogue = page.getByRole("region", { name: "Диалог", exact: true });
    const address = dialogue.getByRole("tooltip");
    const field = terminal.locator(".xterm-helper-textarea");
    const sent = () =>
      page.evaluate(() =>
        (window as unknown as OutputFixture).ADE_OUTPUT_INPUTS.map((input) =>
          atob((input as { data: string }).data),
        ),
      );

    await field.focus();
    await dialogue.getByRole("link", { name: "guide", exact: true }).hover();
    await expect(address).toHaveText(linkTarget);
    await expect(field).toBeFocused();
    expect(await sent()).toEqual([]);

    await page.keyboard.press("Escape");
    await expect(address).toBeHidden();
    await expect.poll(sent).toEqual(["\x1b"]);
    await expect(field).toBeFocused();
  },
);
// ADE-800. Use the same running role and record for the PM's frames.
const lowWindowOutput = Array.from({ length: 14 }, (_, row) =>
  row === 13 ? "$ " : `Проверка ${row + 1}: готово`,
).join("\r\n");

function stalledTask(): Common_TaskDetail {
  const task = everythingWaits().waiting.tasks[0]!;
  const holder = { kind: "role", role_id: roleId } as const;
  const assignment = task.holder!.assignment_id;
  return {
    ...task,
    project_id: projectId,
    step: "worker",
    ci: "none",
    head: null,
    report_id: null,
    holder: { holder, purpose: "work", assignment_id: assignment },
    assignments: [
      {
        id: assignment,
        task_id: task.id,
        parent_id: null,
        holder,
        purpose: "work",
        attempt: 1,
        by: { kind: "role", role_id: leadRole },
        note: null,
        subject: null,
        continues: null,
        same_maker_id: null,
        state: "open",
        end: null,
        worker_ended: null,
        worker_warning: {
          kind: "repeating",
          count: 20,
          since: ago(9),
          at: ago(4),
        },
        generations: [],
        started_at: ago(60),
      },
    ],
  };
}

async function openRunningRole(
  page: Page,
  width: number,
  height: number,
  setup: {
    projectRun?: boolean;
    editor?: boolean;
    warning?: "hooks" | "ceiling" | "task";
    /** The role runs on a person's own server, which has stopped answering. */
    ownServer?: boolean;
  } = {},
) {
  const own = {
    client: "open_code2" as const,
    model: "ade-local/work",
    effort: null,
  };
  const local = {
    address: "http://nas:11434/v1",
    model: "work",
    context: 24000,
  };
  const worker = roles.find((role) => role.id === workerRole);
  if (!worker?.control) throw new Error("Missing role fixture");
  if (setup.editor) {
    await page.addInitScript(() => {
      Object.assign(window, {
        __ADE_DESKTOP__: { locale: "ru-RU", editorSupported: true },
      });
    });
  }
  const { warning } = setup;
  await open(page, {
    width,
    height,
    lines: conversation(2),
    output: lowWindowOutput,
    acceptInput: true,
    projectRun: setup.projectRun,
    task: warning === "task" ? stalledTask() : undefined,
    agent: {
      ...(warning === "hooks" || warning === "task"
        ? { notes: ["hooks_disabled"] }
        : {}),
      ...(warning === "ceiling"
        ? {
            gate_stop: {
              gate: "ceiling",
              limit_percent: 90,
              percent: 92,
              window: "five_hour",
              resets_at: null,
            },
          }
        : {}),
      ...(setup.ownServer
        ? { ...own, last_error: "local_server_retry" as const }
        : {}),
    },
    role:
      width === 800
        ? {
            ...worker,
            ...(setup.ownServer ? { ...own, local } : {}),
            id: roleId,
            project_id: projectId,
            terminal_id: terminalId,
            state: "running",
            control: {
              ...worker.control,
              started_by: { kind: "owner" },
              // An agent that lost its server has worked, so its launch was
              // seen to work.
              launch: warning || setup.ownServer ? null : worker.control.launch,
            },
          }
        : undefined,
  });
  const screen = page.locator(".terminal-screen");
  await expect(screen).toHaveAttribute("data-attachment", "attached");
  await expect(screen).toHaveAttribute("data-rows", "14");
  await expect(screen.locator(".xterm-screen")).toBeVisible();
  await expect(screen.locator(".terminal-empty")).toBeHidden();
  if (width === 800 && !warning && !setup.ownServer) {
    await expect(page.locator(".role-summary > .role-tab-state")).toHaveText(
      "Запуск не подтверждён",
    );
  }
}

async function expectFullGrid(page: Page) {
  const grid = await page.locator(".xterm-screen").evaluate((element) => {
    const box = element.getBoundingClientRect();
    const screen = element.closest<HTMLElement>(".terminal-screen")!;
    const mount = element.closest(".terminal-mount")!.getBoundingClientRect();
    const pane = element.closest(".pane")!.getBoundingClientRect();
    const scrollable = [".project-body", ".pane"].filter((selector) => {
      const container = element.closest(selector)!;
      return container.scrollHeight > container.clientHeight;
    });
    const top = Math.max(0, mount.top, pane.top);
    const bottom = Math.min(innerHeight, mount.bottom, pane.bottom);
    const rows = Number(screen.dataset.rows);
    const pitch = box.height / rows;
    const first = Math.max(0, Math.ceil((top - box.top) / pitch));
    const last = Math.min(rows, Math.floor((bottom - box.top) / pitch));
    return {
      visible: Math.max(0, last - first),
      rows,
      fits:
        box.left >= Math.max(0, mount.left, pane.left) &&
        box.right <= Math.min(innerWidth, mount.right, pane.right) &&
        box.top >= top &&
        box.bottom <= bottom,
      scroll: screen.closest(".pane")!.scrollTop,
      scrollable,
    };
  });
  console.log("ADE-800 grid", grid);
  expect(grid.visible).toBeGreaterThanOrEqual(12);
  expect(grid.visible).toBe(grid.rows);
  expect(grid.fits).toBe(true);
  expect(grid.scroll).toBe(0);
  expect(grid.scrollable.length).toBeLessThanOrEqual(1);
}

test("ADE-800 shows twelve complete terminal rows at 800×600 @webkit", async ({
  page,
}, info) => {
  await openRunningRole(page, 800, 600);
  await expect(page.locator(".role-warning")).toHaveCount(0);
  const chip = page.locator(".role-summary > .role-tab-state");
  expect(
    await chip.evaluate((item) => item.scrollWidth <= item.clientWidth),
  ).toBe(true);
  await shot(page, info, "ade-800-ru-terminal-800");
  await expectFullGrid(page);
});

test("ADE-791 keeps twelve terminal rows under the words of a person's own server at 800×600 @webkit", async ({
  page,
}, info) => {
  await openRunningRole(page, 800, 600, { ownServer: true });
  const line = page.locator(".role-warning");
  await expect(line).toContainText(
    "Сервер моделей не ответил. Агент пробует снова.",
  );
  await expect(line).toContainText("+1");
  await expect(page.locator(".role-summary > .role-tab-state")).toHaveText(
    "Работает",
  );
  await expect(page.locator(".role-tab-local:visible")).toHaveCount(0);
  await shot(page, info, "ade-791-ru-own-server-800");
  // The letters are no smaller than without a warning.
  await expect(page.locator(".xterm-rows")).toHaveCSS("font-size", "13.5px");
  await expectFullGrid(page);
  await line.click();
  await expect(page.locator(".role-details .role-tab-local")).toBeVisible();
  await shot(page, info, "ade-791-ru-own-server-details-800");
});

test("ADE-800 keeps the full headers and side-by-side views at 1440×900 @webkit", async ({
  page,
}, info) => {
  await openRunningRole(page, 1440, 900);
  await expect(
    page.locator(".project-head-extra .project-head-kind"),
  ).toBeVisible();
  await expect(page.locator(".terminal-head .role-tab-facts")).toBeVisible();
  await expect(page.locator(".project-details, .role-details")).toHaveCount(0);
  await expect(page.getByText("Готово (1): всё зелёное.")).toBeVisible();
  const panes = await page.locator(".role-view").evaluate((view) => {
    const terminal = view
      .querySelector(".terminal-screen")!
      .getBoundingClientRect();
    const dialogue = view.querySelector(".dialogue")!.getBoundingClientRect();
    return {
      beside: terminal.right < dialogue.left,
      sameBottom: terminal.bottom === dialogue.bottom,
      fits: dialogue.right <= innerWidth && dialogue.bottom <= innerHeight,
    };
  });
  expect(panes).toEqual({ beside: true, sameBottom: true, fits: true });
  await shot(page, info, "ade-800-ru-terminal-1440");
});

test("ADE-800 opens both headers from the keyboard without resizing the grid @webkit", async ({
  page,
}, info) => {
  await openRunningRole(page, 800, 600);
  const mount = page.locator(".terminal-mount");
  const field = mount.locator("textarea");
  await field.focus();
  const before = await mount.boundingBox();
  await field.press("a");
  await expect
    .poll(() =>
      page.evaluate(
        () => (window as unknown as OutputFixture).ADE_OUTPUT_INPUTS.length,
      ),
    )
    .toBe(1);
  await expect(field).toBeFocused();
  await expect(page.locator(".terminal-error")).toHaveCount(0);
  expect(await mount.boundingBox()).toEqual(before);
  const selected = page.locator(".terminal-tab.is-active");
  await expect(selected).toContainText("Разработчик 2");
  await expect(selected).toHaveCSS("outline-width", "2px");
  await shot(page, info, "ade-800-ru-terminal-800-focus");
  // Count intermediate changes too. The observer's first delivery is the baseline.
  const changes = await mount.evaluateHandle((element) => {
    const sizes: number[] = [];
    const observer = new ResizeObserver(([entry]) => {
      if (entry) sizes.push(entry.contentRect.height);
    });
    observer.observe(element);
    return sizes;
  });
  await expect.poll(() => changes.evaluate((sizes) => sizes.length)).toBe(1);
  for (const [name, content, frame] of [
    ["О проекте", ".project-head-kind", "project"],
    ["Об агенте", ".terminal-head .role-tab-facts", "agent"],
  ] as const) {
    const button = page.getByRole("button", { name, exact: true });
    await expect(button).toHaveAttribute("title", name);
    await button.focus();
    await button.press("Enter");
    await expect(button).toHaveAttribute("aria-expanded", "true");
    const details = page.locator(content);
    await expect(details).toBeInViewport({ ratio: 1 });
    await shot(page, info, `ade-800-ru-terminal-800-${frame}`);
    expect(await mount.boundingBox()).toEqual(before);
    await button.press("Escape");
    await expect(button).toBeFocused();
    await expect(details).toBeHidden();
    expect(await mount.boundingBox()).toEqual(before);
  }
  expect(await changes.evaluate((sizes) => sizes.length)).toBe(1);
  const views = page.locator(".terminal-head .role-views");
  const terminal = views.getByRole("button", { name: "Терминал", exact: true });
  const dialogue = views.getByRole("button", { name: "Диалог", exact: true });
  await expect(dialogue).toHaveAccessibleName("Диалог");
  await expect(dialogue).toHaveAttribute("aria-pressed", "false");
  await expect(terminal).toHaveAttribute("aria-pressed", "true");
  await dialogue.click();
  await expect(page.getByText("Готово (1): всё зелёное.")).toBeInViewport({
    ratio: 1,
  });
  await expect(terminal).toHaveAccessibleName("Терминал");
  await expect(terminal).toHaveAttribute("aria-pressed", "false");
  await expect(dialogue).toHaveAttribute("aria-pressed", "true");
  await expect(page.locator(".role-summary > .role-tab-state")).toHaveText(
    "Запуск не подтверждён",
  );
  await shot(page, info, "ade-800-ru-dialogue-800");
  await terminal.click();
  await expect(field).toBeFocused();
  await expect(dialogue).toHaveAccessibleName("Диалог");
  await expect(terminal).toHaveAttribute("aria-pressed", "true");
  await expect(dialogue).toHaveAttribute("aria-pressed", "false");
});

test("ADE-800 opens the editor chooser from the palette with details folded @chromium", async ({
  page,
}) => {
  await openRunningRole(page, 800, 600, { editor: true });
  await expect(page.locator(".project-head-ide")).toBeHidden();
  const palette = page.locator(".command-palette");
  const panel = page.locator(".project-details .more-menu-list");
  const invoke = async () => {
    await page.keyboard.press("Control+K");
    await palette.getByRole("combobox").fill("IDE");
    await palette
      .getByRole("option", { name: "Открыть в IDE", exact: true })
      .first()
      .click();
    await expect(palette).toBeHidden();
    await expect(panel).toBeHidden();
  };
  await invoke();
  const picker = page.getByRole("dialog", { name: "Выберите редактор" });
  await expect(picker).toBeVisible();
  await expect(
    picker.getByRole("combobox", { name: "Редактор" }),
  ).toBeVisible();
  await page.keyboard.press("Escape");
  await expect(picker).toBeHidden();
  await expect(panel).toBeHidden();
  await invoke();
  await picker.getByRole("combobox", { name: "Редактор" }).click();
  await picker.getByRole("option", { name: "Visual Studio Code" }).click();
  await picker.getByRole("button", { name: "Открыть в IDE" }).click();
  await expect(picker).toBeHidden();
  await expect(panel).toBeHidden();
  await invoke();
  const opened = () =>
    page.evaluate(
      () =>
        (window as unknown as { ADE_DIALOGUE_EDITORS: unknown[] })
          .ADE_DIALOGUE_EDITORS,
    );
  await expect.poll(opened).toEqual([
    { id: "code", folder: project.path },
    { id: "code", folder: project.path },
  ]);
  await expect(picker).toBeHidden();
  await expect(panel).toBeHidden();
});

for (const editor of [false, true]) {
  test(`ADE-800 keeps Run and project details on one row at 800×600 ${editor ? "with" : "without"} an editor @webkit`, async ({
    page,
  }, info) => {
    await openRunningRole(page, 800, 600, { projectRun: true, editor });
    const head = page.locator(".project-head[data-compact]");
    await expect(
      head.getByRole("button", { name: "Запустить", exact: true }),
    ).toBeVisible();
    expect(
      await head.evaluate((element) => element.hasAttribute("data-editor")),
    ).toBe(editor);
    const infoButton = head.getByRole("button", {
      name: "О проекте",
      exact: true,
    });
    await expect(infoButton).toBeInViewport({ ratio: 1 });
    const row = await head.evaluate((element) => {
      const rect = element.getBoundingClientRect();
      const items = [
        ...element.querySelectorAll(
          ".project-head-title, .run-control, .project-details",
        ),
      ].map((item) => item.getBoundingClientRect());
      return {
        areas: getComputedStyle(element).gridTemplateAreas,
        oneRow:
          items.every(
            (item) => item.top >= rect.top && item.bottom <= rect.bottom,
          ) &&
          Math.max(...items.map((item) => item.top)) <
            Math.min(...items.map((item) => item.bottom)),
      };
    });
    expect(row).toEqual({ areas: '"title run details"', oneRow: true });
    if (!editor) await shot(page, info, "ade-800-ru-project-run-800");
    await infoButton.click();
    const panel = head.locator(".project-details .more-menu-list");
    await expect(panel).toBeInViewport({ ratio: 1 });
    const extra = panel.locator(".project-head-extra");
    await expect(extra).toHaveCSS(
      "grid-template-areas",
      '"icon badge" "icon kind" "ide ide" "actions actions"',
    );
    await expect(panel.locator(".project-head-ide")).toHaveCount(
      editor ? 1 : 0,
    );
    const outside = await panel.evaluate((element) => {
      const box = element.getBoundingClientRect();
      return [...element.querySelectorAll("button")]
        .filter((button) => {
          const item = button.getBoundingClientRect();
          return (
            item.left < box.left ||
            item.top < box.top ||
            item.right > box.right ||
            item.bottom > box.bottom
          );
        })
        .map((button) => button.textContent);
    });
    expect(outside).toEqual([]);
    if (editor) {
      await shot(page, info, "ade-800-ru-project-editor-800");
      await panel.getByRole("button", { name: "Открыть в IDE" }).click();
      await expect(
        page.getByRole("dialog", { name: "Выберите редактор" }),
      ).toBeVisible();
    }
  });
}

for (const [warning, words, detail] of [
  ["hooks", "в настройках Claude Code выключены хуки", ".hook-status p"],
  ["ceiling", "Потолок", ".role-tab-gate"],
  ["task", "повторяет одно и то же действие", ".stop-words"],
] as const) {
  test(`ADE-800 keeps the ${warning} warning and twelve rows visible at 800×600 @webkit`, async ({
    page,
  }, info) => {
    await openRunningRole(page, 800, 600, { warning });
    const line = page.locator(".terminal-head .role-warning");
    await expect(line).toHaveCount(1);
    await expect(line).toBeInViewport({ ratio: 1 });
    await expect(line).toContainText(words);
    const message = line.locator("span");
    await expect(message).toHaveCSS("text-overflow", "ellipsis");
    await expect(message).toHaveCSS("white-space", "nowrap");
    await expect(line).toHaveAttribute("title", await message.innerText());
    await expect(line.locator("bdi")).toHaveCount(warning === "task" ? 1 : 0);
    if (warning === "task") await expect(line.locator("bdi")).toHaveText("+1");
    await expect(page.locator(".role-details .more-menu-list")).toBeHidden();
    await expectFullGrid(page);
    await shot(page, info, `ade-800-ru-${warning}-800`);
    await line.click();
    const panel = page.locator(".role-details .more-menu-list");
    await expect(panel.locator(detail)).toBeVisible();
    const fullText = await panel.locator(detail).innerText();
    await expect(message).toContainText(fullText);
    if (warning === "task")
      await expect(panel.locator(".hook-status")).toBeVisible();
  });
}

test("ADE-800 keeps a recovering agent's status on one line at 800×600 @webkit", async ({
  page,
}) => {
  const worker = roles.find((role) => role.id === workerRole);
  if (!worker?.control) throw new Error("Missing role fixture");
  await open(page, {
    width: 800,
    height: 600,
    lines: conversation(2),
    output: lowWindowOutput,
    agent: { state: "starting" },
    role: {
      ...worker,
      id: roleId,
      project_id: projectId,
      terminal_id: terminalId,
      state: "running",
      control: { ...worker.control, launch: null },
      recovery: {
        on_reboot: false,
        on_reset: false,
        on_crash: true,
        pm_role_id: null,
        authority: "ade",
        revision: 1,
        duty_role_id: null,
        state: "starting",
        cause: "crash",
        attempts: 1,
        waiting: null,
        next_check_at: null,
        deadline_at: null,
        last: null,
      },
    },
  });
  const chip = page.locator(".role-summary > .role-tab-state");
  await expect(chip).toHaveAttribute("data-comes-back", "starting");
  await expect(chip).toHaveText("adehq запускает агента снова");
  await expect(chip).toHaveCSS("white-space", "nowrap");
  expect(
    await chip.evaluate((element) => {
      const text = document.createRange();
      text.selectNodeContents(element);
      return text.getClientRects().length;
    }),
  ).toBe(1);
});

test("ADE-800 shows the model and limit notices in details order at 800×600 @webkit", async ({
  page,
}) => {
  await open(page, {
    width: 800,
    height: 600,
    lines: conversation(2),
    output: lowWindowOutput,
    agent: {
      model_change: { model: "opus", before: "sonnet", picked: false },
      notes: ["statusline_unavailable"],
    },
  });
  const line = page.locator(".role-warning");
  await expect(line).toContainText("Агент продолжил на модели");
  await expect(line.locator("bdi")).toHaveText("+1");
  await line.click();
  const panel = page.locator(".role-details .more-menu-list");
  await expect(panel).toContainText("Агент продолжил на модели");
  await expect(panel).toContainText("Лимит неизвестен");
});

test("ADE-800 fits the owner's rows at a fixed font size as a warning comes and goes at 800×600 @webkit", async ({
  page,
}, info) => {
  await open(page, {
    width: 800,
    height: 600,
    lines: conversation(2),
    output: lowWindowOutput,
    sizeOwner: true,
  });
  const screen = page.locator(".terminal-screen");
  const warning = page.locator(".terminal-head .role-warning");
  await expect(screen).toHaveAttribute("data-attachment", "attached");
  await expect(screen).toHaveAttribute("data-size-owner", "true");
  await expect(screen).toHaveAttribute("data-renderer", "dom");
  await expect(screen).not.toHaveAttribute("data-cols", "32");
  await expect(warning).toHaveCount(0);
  await page.evaluate(() => document.fonts.ready);
  const measure = () =>
    screen.evaluate((element) => {
      const lines = element.querySelector(".xterm-rows")!;
      const mount = element
        .querySelector(".terminal-mount")!
        .getBoundingClientRect();
      return {
        fontSize: parseFloat(getComputedStyle(lines).fontSize),
        rows: Number(element.getAttribute("data-rows")),
        pitch: lines.firstElementChild!.getBoundingClientRect().height,
        mountHeight: mount.height,
        mountBottom: mount.bottom,
        lastRowBottom: lines.lastElementChild!.getBoundingClientRect().bottom,
        paneBottom: element.closest(".pane")!.getBoundingClientRect().bottom,
      };
    });
  const hooksOff = (off: boolean) =>
    page.evaluate((value) => {
      const fixture = window as unknown as {
        ADE_DIALOGUE_HOOKS_OFF: (off: boolean) => void;
      };
      fixture.ADE_DIALOGUE_HOOKS_OFF(value);
    }, off);

  const before = await measure();
  console.log("ADE-800 size owner before", before);
  expect(before.fontSize).toBe(13.5);
  expect(before.pitch).toBe(18);
  await expectFullGrid(page);
  await hooksOff(true);
  await expect(warning).toContainText("выключены хуки");
  try {
    await expect
      .poll(async () => (await measure()).rows)
      .toBeLessThan(before.rows);
  } finally {
    console.log("ADE-800 size owner during", await measure());
    await shot(page, info, "ade-800-ru-owner-hooks-800");
  }
  await expect(screen).toHaveAttribute("data-size-owner", "true");
  const during = await measure();
  expect(during.fontSize).toBe(before.fontSize);
  expect(during.pitch).toBe(before.pitch);
  expect(during.rows).toBeGreaterThanOrEqual(12);
  expect(during.mountHeight).toBeLessThan(before.mountHeight);
  expect(during.lastRowBottom).toBeLessThanOrEqual(during.mountBottom);
  expect(during.lastRowBottom).toBeLessThanOrEqual(during.paneBottom);
  await expectFullGrid(page);

  await hooksOff(false);
  await expect(warning).toHaveCount(0);
  await expect.poll(measure).toEqual(before);
  await expect(screen).toHaveAttribute("data-size-owner", "true");
  await expectFullGrid(page);
});

test("ADE-800 fits the plain shell owner's grid at 800×600 @webkit", async ({
  page,
}) => {
  await open(page, {
    width: 800,
    height: 600,
    lines: [],
    output: lowWindowOutput,
    sizeOwner: true,
    shell: true,
  });
  const screen = page.locator(".terminal-screen");
  await expect(screen).toHaveAttribute("data-size-owner", "true");
  await expect(screen).not.toHaveAttribute("data-cols", "32");
  await expect(screen.locator(".xterm-rows")).toHaveCSS("font-size", "13.5px");
  await expect(screen.locator(".xterm-rows > div").first()).toHaveCSS(
    "height",
    "18px",
  );
  await expect(page.locator(".terminal-head .terminal-attach")).toBeInViewport({
    ratio: 1,
  });
  await expectFullGrid(page);
});

for (const shell of ["hand-started", "hand-account", "long-folder"] as const) {
  test(`ADE-800 fits the ${shell} header and the whole terminal at 800×600 @webkit`, async ({
    page,
  }, info) => {
    await open(page, {
      width: 800,
      height: 600,
      lines: [],
      output: lowWindowOutput,
      sizeOwner: true,
      shell,
    });
    const head = page.locator(".terminal-head[data-compact]");
    const title = head.locator(".role-tab-title");
    const name = title.locator(
      shell === "long-folder" ? ".terminal-folder" : ".client-name",
    );
    const state = title.locator(".role-tab-state");
    await expect(name).toBeVisible();
    await expect(state).toHaveText("Работает");
    const screen = page.locator(".terminal-screen");
    await expect(screen).toHaveAttribute("data-size-owner", "true");
    await expect(screen).not.toHaveAttribute("data-cols", "32");
    await expect(head.locator(".terminal-attach")).toBeVisible();
    await page.evaluate(() => document.fonts.ready);
    const bounds = await head.evaluate((header) => {
      const box = (selector: string) =>
        header.querySelector(selector)!.getBoundingClientRect();
      const tabs = box(".terminal-tabs-row");
      const card = header.getBoundingClientRect();
      const row = box(".role-tab-row");
      const title = box(".role-tab-title");
      const items = [
        ...header.querySelectorAll(
          ".role-tab-title > :not(.visually-hidden), .role-tab-who > .role-tab-facts, .role-tab-who > .terminal-adopt, .role-tab-actions, .terminals-bar",
        ),
      ].map((item) => item.getBoundingClientRect());
      return {
        tabsBottom: tabs.bottom,
        titleTop: title.top,
        titleBottom: title.bottom,
        headerBottom: card.bottom,
        oneLine:
          Math.max(...items.map((item) => item.top)) <
          Math.min(...items.map((item) => item.bottom)),
        inside: items.every(
          (item) =>
            item.top >= tabs.bottom &&
            item.bottom <= card.bottom &&
            item.left >= card.left &&
            item.right <= card.right,
        ),
        titleFits: title.top >= row.top && title.bottom <= row.bottom,
      };
    });
    console.log("ADE-800 standalone", shell, bounds);
    expect(bounds).toMatchObject({
      oneLine: true,
      inside: true,
      titleFits: true,
    });
    await expect(screen).toBeInViewport({ ratio: 1 });
    await expectFullGrid(page);
    if (shell !== "long-folder") {
      await expect(state).toHaveAttribute(
        "title",
        shell === "hand-started" ? "Запущен вручную" : "Вне роли проекта",
      );
      expect(
        await name.evaluate((item) => item.scrollWidth <= item.clientWidth),
      ).toBe(true);
    } else {
      await expect(name).toHaveAttribute(
        "title",
        /AccessibilityRegressionVerification/,
      );
    }
    if (shell !== "hand-account") return;
    const menu = head.locator(".terminal-standalone-menu");
    const toggle = menu.getByRole("button", {
      name: "Ещё действия",
      exact: true,
    });
    const panel = menu.locator(".more-menu-list");
    const adopt = panel.getByRole("button", {
      name: "Сделать ролью",
      exact: true,
    });
    await expect(panel).toBeHidden();
    await expect(toggle).toBeInViewport({ ratio: 1 });
    await shot(page, info, "ade-800-ru-hand-account-closed-800");
    await toggle.click();
    await expect(panel).toBeInViewport({ ratio: 1 });
    const account = panel.getByText(handAccountLabel, { exact: true });
    await expect(account).toBeVisible();
    expect(
      await account.evaluate((item) => item.scrollWidth <= item.clientWidth),
    ).toBe(true);
    await expect(panel.getByText("Лимит", { exact: true })).toBeVisible();
    await expect(panel.getByText(/осталось 35\s*%/)).toBeVisible();
    await expect(adopt).toBeEnabled();
    await expect(adopt).toBeInViewport({ ratio: 1 });
    await expectFullGrid(page);
    await shot(page, info, "ade-800-ru-hand-account-open-800");
    await toggle.click();
    await expect(panel).toBeHidden();
    await toggle.focus();
    await page.keyboard.press("Enter");
    await page.keyboard.press("Tab");
    await expect(adopt).toBeFocused();
    await page.keyboard.press("Enter");
    await expect(
      page.getByRole("checkbox", {
        name: "Остановить терминал, даже если агент ещё работает",
      }),
    ).toBeVisible();
  });
}

test("ADE-800 keeps keyboard focus on Attach after detaching at 800×600 @webkit", async ({
  page,
}) => {
  await openRunningRole(page, 800, 600);
  const detach = page.getByRole("button", { name: "Отключить", exact: true });
  await expect(page.locator(".terminal-head .terminal-attach")).toBeVisible();
  await detach.focus();
  await expect(detach).toBeFocused();
  await page.keyboard.press("Enter");
  const attach = page.getByRole("button", { name: "Подключить", exact: true });
  await expect(attach).toBeFocused();
  await expect(page.locator(".terminal-screen")).toHaveAttribute(
    "data-attachment",
    "detached",
  );
});

test("ADE-800 closes agent details before focusing the terminal from Dialogue at 800×600 @webkit", async ({
  page,
}) => {
  await openRunningRole(page, 800, 600);
  const views = page.locator(".terminal-head .role-views");
  await views.getByRole("button", { name: "Диалог", exact: true }).click();
  await expect(page.locator(".role-view-dialogue")).toBeVisible();
  const infoButton = page.getByRole("button", {
    name: "Об агенте",
    exact: true,
  });
  await infoButton.click();
  await expect(
    page.locator(".role-details .role-launch-actions button"),
  ).toHaveCount(0);
  await views.getByRole("button", { name: "Терминал", exact: true }).click();
  await expect(infoButton).toHaveAttribute("aria-expanded", "false");
  await expect(page.locator(".role-details .more-menu-list")).toBeHidden();
  await expect(page.locator(".terminal-mount textarea")).toBeFocused();
});

// Disposable comparison of the default desktop split at the review frame height.
for (const width of [1200, 1440]) {
  test(
    `ADE-1186 default Dialogue PTY rows at ${width}x950`,
    { tag: "@webkit" },
    async ({ page }) => {
      await page.addInitScript(() => {
        localStorage.setItem("ade.ui.language.v1", "ru");
        const observer = new MutationObserver(() => {
          const screen = document.querySelector(
            '.role-view-terminal .terminal-screen[data-attachment="attached"]',
          );
          const cols = Number(screen?.getAttribute("data-cols"));
          const rows = Number(screen?.getAttribute("data-rows"));
          if (cols > 0 && rows > 0) {
            (window as PtyProbeWindow).ADE_1186_FIRST_ATTACHED = {
              at: performance.now(),
              cols,
              rows,
            };
            observer.disconnect();
          }
        });
        observer.observe(document, {
          attributes: true,
          attributeFilter: ["data-attachment", "data-cols", "data-rows"],
          childList: true,
          subtree: true,
        });
      });
      const worker = roles.find((role) => role.id === workerRole);
      if (!worker?.control) throw new Error("Missing role fixture");
      const read = () =>
        page.evaluate(() => {
          const fixture = window as PtyProbeWindow;
          const trace = fixture.ADE_1186_PTY_GRID ?? [];
          const screen = document.querySelector(
            ".role-view-terminal .terminal-screen",
          );
          const terminal = screen?.getBoundingClientRect();
          const dialogue = document
            .querySelector(".role-view-dialogue")
            ?.getBoundingClientRect();
          const mount = screen
            ?.querySelector(".terminal-mount")
            ?.getBoundingClientRect();
          const header = document
            .querySelector(".terminal-head")
            ?.getBoundingClientRect();
          const facts = document
            .querySelector(".terminal-head .role-tab-facts")
            ?.getBoundingClientRect();
          const bounds = (root: ParentNode | null, selector: string) => {
            const element = root?.querySelector(selector);
            if (!element) return null;
            const { top, bottom, left, right, height, width } =
              element.getBoundingClientRect();
            return { top, bottom, left, right, height, width };
          };
          const firstResize = trace.find(
            (entry, index) =>
              entry.operation === "resize" &&
              (entry.applied.cols !== trace[index - 1]?.applied.cols ||
                entry.applied.rows !== trace[index - 1]?.applied.rows),
          );
          return {
            viewport: { width: innerWidth, height: innerHeight },
            firstAttached: fixture.ADE_1186_FIRST_ATTACHED,
            firstResize,
            trace,
            at: performance.now(),
            attachment: screen?.getAttribute("data-attachment"),
            owner: screen?.getAttribute("data-size-owner"),
            renderer: screen?.getAttribute("data-renderer"),
            cols: Number(screen?.getAttribute("data-cols")),
            rows: Number(screen?.getAttribute("data-rows")),
            renderedRows: screen?.querySelectorAll(".xterm-rows > div").length,
            mountHeight: mount?.height,
            headerHeight: header?.height,
            factsHeight: facts?.height,
            layout: {
              tabs: bounds(document, ".terminal-head .terminal-tabs-row"),
              header: bounds(document, ".terminal-head"),
              roleHeader: bounds(document, ".terminal-head .role-tab-header"),
              title: bounds(document, ".terminal-head .role-tab-title"),
              more: bounds(document, ".terminal-head .role-tab-more"),
              switch: bounds(document, ".terminal-head .role-views"),
              metadata: bounds(document, ".terminal-head .role-tab-metadata"),
              facts: bounds(document, ".terminal-head .role-tab-facts"),
              control: bounds(document, ".terminal-head .role-control"),
              panel: bounds(document, ".terminal-panel"),
              toolbar: bounds(
                screen?.parentElement ?? null,
                ".terminal-toolbar",
              ),
              mount: bounds(screen ?? null, ".terminal-mount"),
              firstRow: bounds(screen ?? null, ".xterm-rows > div"),
            },
            beside: !!(
              terminal?.height &&
              dialogue?.height &&
              terminal.right < dialogue.left
            ),
          };
        });
      let sample: Awaited<ReturnType<typeof read>> | undefined;
      let settled = false;
      try {
        await open(page, {
          width,
          height: 950,
          lines: conversation(2),
          output: lowWindowOutput,
          sizeOwner: true,
          role: {
            ...worker,
            id: roleId,
            project_id: projectId,
            terminal_id: terminalId,
            state: "running",
            control: {
              ...worker.control,
              started_by: { kind: "owner" },
              launch: null,
            },
          },
        });
        await expect(page.getByText("Готово (1): всё зелёное.")).toBeVisible();
        await expect(
          page.locator(".terminal-head .role-tab-facts"),
        ).toBeVisible();
        await expect(
          page.locator(".role-view-terminal .terminal-screen"),
        ).toHaveAttribute("data-attachment", "attached");
        await page.evaluate(() => document.fonts.ready);
        await expect
          .poll(
            async () => {
              sample = await read();
              const last = sample.trace.at(-1);
              const resized = [...sample.trace]
                .reverse()
                .find((entry) => entry.operation === "resize");
              return !!(
                sample.viewport.width === width &&
                sample.viewport.height === 950 &&
                sample.beside &&
                sample.firstAttached &&
                sample.firstResize &&
                sample.attachment === "attached" &&
                sample.owner === "true" &&
                sample.renderer === "dom" &&
                last &&
                resized &&
                last.applied.cols === resized.applied.cols &&
                last.applied.rows === resized.applied.rows &&
                sample.at - last.at >= 400 &&
                sample.cols === last.applied.cols &&
                sample.rows === last.applied.rows &&
                sample.renderedRows === sample.rows
              );
            },
            {
              timeout: 5000,
              message: "attached grid matches the settled PTY size",
            },
          )
          .toBe(true);
        settled = true;
      } finally {
        sample ??= await read().catch(() => undefined);
        console.log(
          "ADE-1186 PTY rows " + JSON.stringify({ width, settled, sample }),
        );
      }
    },
  );
}
