// ADE-1264 disposable frame-capture carrier (real/ ref only, never merged).
// Captures RU & EN 390x844 phone terminal frames on product head 7a6593d44 and
// compares baseline e70954b85 vs product 7a6593d44 desktop renders (1440x900
// and 800x600) pixel by pixel under identical deterministic settings.
import { createHash } from "node:crypto";
import { mkdirSync, readFileSync, writeFileSync } from "node:fs";
import { join } from "node:path";
import { expect, test, type Locator, type Page } from "@playwright/test";
import { fixtureBuild, type FixtureBuild } from "../e2e/support/core-build";
import type {
  Common_Account,
  Common_AdapterRole,
  Common_DialogueItem,
  Common_Project,
  Common_Terminal,
} from "../src/ipc/wire.generated";

type Language = "ru" | "en";
type CapturePhase = "product" | "baseline";
type SceneMode = "rest" | "warning" | "stopped";

type CaptureConfig = {
  phase: CapturePhase;
  outDir: string;
  treeSha: string;
  distManifestSha256: string;
  specSha256: string;
};

type DialogueLine = {
  offset: number;
  end: number;
  items: Common_DialogueItem[];
};

type GridSize = {
  cols: number;
  rows: number;
};

type BridgePayload = FixtureBuild & {
  lang: Language;
  phone: boolean;
  phoneDeviceId: string;
  epoch: string;
  at: string;
  sessionId: string;
  project: Common_Project;
  account: Common_Account;
  terminals: Common_Terminal[];
  roles: Common_AdapterRole[];
  lines: DialogueLine[];
  output: string;
  grid: GridSize;
};

type RowMetrics = {
  scrollY: number;
  viewportWidth: number;
  viewportHeight: number;
  documentScrollWidth: number;
  horizontalOverflowPx: number;
  terminalScreenTop: number;
  terminalScreenBottom: number;
  xtermScreenTop: number;
  xtermScreenBottom: number;
  clipTop: number;
  clipBottom: number;
  totalRows: number;
  totalCols: number;
  rowPitchPx: number;
  firstFullRowIndex: number;
  lastFullRowExclusive: number;
  gridFullyVisibleRows: number;
  domRowCount: number;
  domFullyVisibleRows: number;
  domFirstVisibleRowIndex: number | null;
  domLastVisibleRowIndex: number | null;
  renderer: string | null;
  attachment: string | null;
};

type ControlBox = {
  selector: string;
  label: string;
  width: number;
  height: number;
  inViewport: boolean;
};

type PhoneSceneReport = {
  scene: string;
  lang: Language;
  engine: string;
  treeSha: string;
  pngFile: string;
  pngSha256: string;
  scrollY: number;
  horizontalOverflowPx: number;
  minTouchTargetPx: number | null;
  controls: ControlBox[];
  rows?: RowMetrics;
  midWordBreakWords?: string[];
};

type DesktopParityRecord = {
  scene: string;
  engine: string;
  phase: CapturePhase;
  treeSha: string;
  distManifestSha256: string;
  specSha256: string;
  origin: string;
  url: string;
  fixedNowIso: string;
  locale: string;
  language: Language;
  colorScheme: "dark";
  viewport: { width: number; height: number };
  deviceScaleFactor: number;
  userAgent: string;
  renderer: string | null;
  cols: string | null;
  rows: string | null;
  attachment: string | null;
  projectCompact: boolean;
  terminalCompact: boolean;
  fixtureSha256: string;
  pngFile: string;
  pngSha256: string;
};

const FIXED_NOW_ISO = "2027-01-02T12:00:00.000Z";
const CREATED_AT = "2027-01-01T12:00:00.000Z";
const UPDATED_AT = "2027-01-02T11:58:00.000Z";
const FAILED_AT = "2027-01-02T11:59:00.000Z";

const EPOCH = "01a254bc-f780-7000-8000-5eed12640000";
const PROJECT_ID = "01a254bc-f780-7001-8001-5eed12640001";
const WORKER_TERMINAL_ID = "01a254bc-f780-7002-8002-5eed12640002";
const SHELL_TERMINAL_ID = "01a254bc-f780-7002-8002-5eed12640003";
const LEAD_ROLE_ID = "01a254bc-f780-7003-8003-5eed12640004";
const WORKER_ROLE_ID = "01a254bc-f780-7003-8003-5eed12640005";
const ACCOUNT_ID = "01a254bc-f780-7004-8004-5eed12640006";
const SESSION_ID = "7d1908e8-0f34-4ec7-9435-f6c3e4ccb37a";
const PHONE_DEVICE_ID = "01a254bc-f780-7005-8005-5eed12640007";

const LOCALE_COPY: Record<
  Language,
  {
    locale: string;
    projectName: string;
    workerTitle: string;
    leadTitle: string;
    shellTitle: string;
    accountLabel: string;
    hookWarningSnippet: string;
    attachMenuButtons: readonly [string, string, string];
    startFreshLabel: string;
    detachLabel: string;
    attachTerminalLabel: string;
    detachedStatus: string;
    linePrefix: string;
  }
> = {
  ru: {
    locale: "ru-RU",
    projectName: "Платёжный шлюз",
    workerTitle: "Разработчик 2",
    leadTitle: "Лид",
    shellTitle: "Терминал",
    accountLabel: "Claude, основной",
    hookWarningSnippet: "в настройках Claude Code выключены хуки",
    attachMenuButtons: ["Фото", "Камера", "Файлы"],
    startFreshLabel: "Запустить с новой сессией",
    detachLabel: "Отключить",
    attachTerminalLabel: "Подключить",
    detachedStatus: "Отключён",
    linePrefix: "Строка",
  },
  en: {
    locale: "en-US",
    projectName: "Payments",
    workerTitle: "Developer 2",
    leadTitle: "Lead",
    shellTitle: "Terminal",
    accountLabel: "Claude, main",
    hookWarningSnippet: "hooks are off in Claude Code's settings",
    attachMenuButtons: ["Photos", "Camera", "Files"],
    startFreshLabel: "Start with a new session",
    detachLabel: "Detach",
    attachTerminalLabel: "Attach",
    detachedStatus: "Detached",
    linePrefix: "Row",
  },
};

function readCaptureConfig(): CaptureConfig {
  try {
    return JSON.parse(
      readFileSync(".tmp/compact-capture.json", "utf8"),
    ) as CaptureConfig;
  } catch {
    return {
      phase: "product",
      outDir: "artifacts/ade-1264",
      treeSha: "local",
      distManifestSha256: "local",
      specSha256: "local",
    };
  }
}

function readOrigin(): string {
  try {
    const phone = JSON.parse(readFileSync(".tmp/phone-e2e.json", "utf8")) as {
      origin?: string;
    };
    return phone.origin ?? "http://127.0.0.1:47120";
  } catch {
    return "http://127.0.0.1:47120";
  }
}

const CAPTURE = readCaptureConfig();
const ORIGIN = readOrigin();

function sha256(data: Buffer | string): string {
  return createHash("sha256").update(data).digest("hex");
}

function writeJsonRecord<T extends { scene: string }>(
  filePath: string,
  entry: T,
) {
  let records: T[] = [];
  try {
    records = JSON.parse(readFileSync(filePath, "utf8")) as T[];
  } catch {
    records = [];
  }
  const index = records.findIndex((item) => item.scene === entry.scene);
  if (index >= 0) records[index] = entry;
  else records.push(entry);
  writeFileSync(filePath, `${JSON.stringify(records, null, 2)}\n`, "utf8");
}

function makeTerminalOutput(lang: Language, rows: number): string {
  const prefix = LOCALE_COPY[lang].linePrefix;
  return Array.from({ length: rows }, (_, index) => {
    if (index === rows - 1) return "$ ";
    const num = String(index + 1).padStart(2, "0");
    return `${num} ${prefix} ${num}: ok`;
  }).join("\r\n");
}

function makeDialogueLines(lang: Language): DialogueLine[] {
  const isRu = lang === "ru";
  let offset = 0;
  const lines: DialogueLine[] = [];
  const push = (items: Common_DialogueItem[]) => {
    const end = offset + 300;
    lines.push({ offset, end, items });
    offset = end;
  };
  push([
    {
      kind: "message",
      offset,
      n: 0,
      at: UPDATED_AT,
      role: "user",
      text: isRu
        ? "Проверь сборку и статус тестов."
        : "Check the build and test status.",
      truncated: false,
    },
  ]);
  push([
    {
      kind: "message",
      offset,
      n: 0,
      at: UPDATED_AT,
      role: "assistant",
      text: isRu ? "Запускаю проверку сборки." : "Running build verification.",
      truncated: false,
    },
  ]);
  push([
    {
      kind: "tool_call",
      offset,
      n: 0,
      at: UPDATED_AT,
      call_id: "toolu_01",
      name: "Bash",
      summary: "bun run check",
    },
  ]);
  push([
    {
      kind: "tool_result",
      offset,
      n: 0,
      at: UPDATED_AT,
      call_id: "toolu_01",
      text: "ok",
      truncated: false,
      is_error: false,
    },
  ]);
  push([
    {
      kind: "message",
      offset,
      n: 0,
      at: UPDATED_AT,
      role: "assistant",
      text: isRu
        ? "Готово: все проверки зелёные."
        : "Done: all checks are green.",
      truncated: false,
    },
  ]);
  return lines;
}

function makeScenePayload(options: {
  lang: Language;
  phone: boolean;
  mode: SceneMode;
  grid: GridSize;
}): Omit<BridgePayload, keyof FixtureBuild> {
  const copy = LOCALE_COPY[options.lang];
  const stopped = options.mode === "stopped";
  const project: Common_Project = {
    id: PROJECT_ID,
    key: "payments",
    name: copy.projectName,
    path: "/projects/payments",
    canonical_path: "/projects/payments",
    common_dir: "/projects/payments/.git",
    default_branch: "main",
    state: "ok",
    agent_mode: "team",
    terminal_history_lines: 1000,
    summary: {
      worktrees: {
        total: 1,
        sibling: 0,
        external: 0,
        missing: 0,
        possible_survivors: 0,
      },
      terminals: { running: stopped ? 1 : 2 },
    },
    added_at: CREATED_AT,
  };
  const account: Common_Account = {
    id: ACCOUNT_ID,
    client: "claude_code",
    label: copy.accountLabel,
    kind: "subscription",
    overage: "none",
    home: {
      path: "/accounts/claude-main",
      canonical_path: "/accounts/claude-main",
      location: "ade",
      origin: "created",
      state: "ok",
    },
    is_default: true,
    sign_in: {
      state: "signed_in",
      source: "vendor_status",
      method: "claude.ai",
      checked_at: UPDATED_AT,
      identity: null,
      plan: null,
      expires_at: null,
    },
    limits: null,
    projection: "none",
    created_at: CREATED_AT,
    updated_at: UPDATED_AT,
  };
  const session = {
    client: "claude_code" as const,
    id: SESSION_ID,
    bound_by: "launch" as const,
    verification: "verified" as const,
    resumable: true,
  };
  const workerTerminal: Common_Terminal = {
    id: WORKER_TERMINAL_ID,
    project_id: PROJECT_ID,
    worktree_id: null,
    cwd: project.path,
    shell: { program: "/usr/bin/claude", args: [] },
    title: copy.workerTitle,
    title_user: copy.workerTitle,
    title_program: null,
    size: options.grid,
    state: stopped ? "exited" : "running",
    generation: 1,
    process: null,
    exit: stopped
      ? {
          reason: "core_stop",
          status: { kind: "unix_code", code: 0 },
          forced: false,
          at: UPDATED_AT,
        }
      : null,
    survivors: "none",
    output_epoch: EPOCH,
    seq_head: 0,
    attached: 0,
    position: 0,
    created_at: CREATED_AT,
    accounts: [
      { client: "claude_code", account_id: ACCOUNT_ID, resolved_by: "role" },
    ],
    agent: {
      role_id: WORKER_ROLE_ID,
      client: "claude_code",
      session_mode: "new",
      model: "claude-opus-5-5",
      effort: "high",
      state: stopped ? "ended" : "running",
      state_since: UPDATED_AT,
      session,
      last_error: null,
      idle_confirmed_at: null,
      limit: null,
      usage: null,
      notes: options.mode === "warning" ? ["hooks_disabled"] : [],
    },
  };
  const shellTerminal: Common_Terminal = {
    id: SHELL_TERMINAL_ID,
    project_id: PROJECT_ID,
    worktree_id: null,
    cwd: project.path,
    shell: { program: "/bin/bash", args: [] },
    title: copy.shellTitle,
    title_user: copy.shellTitle,
    title_program: null,
    size: options.grid,
    state: "running",
    generation: 1,
    process: null,
    exit: null,
    survivors: "none",
    output_epoch: EPOCH,
    seq_head: 0,
    attached: 0,
    position: 1,
    created_at: CREATED_AT,
  };
  const leadRole: Common_AdapterRole = {
    id: LEAD_ROLE_ID,
    project_id: PROJECT_ID,
    key: "lead",
    title: copy.leadTitle,
    client: "claude_code",
    model: "claude-opus-5-5",
    effort: "high",
    worktree_id: null,
    terminal_id: null,
    session: null,
    history: [],
    state: "never_started",
    created_at: CREATED_AT,
    updated_at: UPDATED_AT,
    removed_at: null,
    control: {
      set: "lead",
      started_by: { kind: "owner" },
      keep: null,
      launch: null,
    },
  };
  const workerRole: Common_AdapterRole = {
    id: WORKER_ROLE_ID,
    project_id: PROJECT_ID,
    key: "dev-2",
    title: copy.workerTitle,
    client: "claude_code",
    model: "claude-opus-5-5",
    effort: "high",
    worktree_id: null,
    terminal_id: WORKER_TERMINAL_ID,
    session: stopped ? session : null,
    history: [],
    state: stopped ? "ended" : "running",
    created_at: CREATED_AT,
    updated_at: UPDATED_AT,
    removed_at: null,
    control: {
      set: "worker",
      started_by: { kind: "owner" },
      keep: null,
      launch: stopped
        ? {
            state: "exited",
            generation: 1,
            spawned_at: CREATED_AT,
            at: UPDATED_AT,
          }
        : null,
    },
    ...(stopped
      ? {
          recovery: {
            on_reboot: true,
            on_reset: false,
            on_crash: false,
            pm_role_id: null,
            authority: "ade" as const,
            revision: 1,
            duty_role_id: null,
            state: "idle" as const,
            cause: null,
            attempts: 0,
            waiting: null,
            next_check_at: null,
            deadline_at: null,
            last: {
              outcome: "failed" as const,
              cause: "reboot" as const,
              reason: "handover_transcript_unavailable",
              at: FAILED_AT,
            },
          },
        }
      : {}),
  };

  return {
    lang: options.lang,
    phone: options.phone,
    phoneDeviceId: PHONE_DEVICE_ID,
    epoch: EPOCH,
    at: UPDATED_AT,
    sessionId: SESSION_ID,
    project,
    account,
    terminals: [workerTerminal, shellTerminal],
    roles: [leadRole, workerRole],
    lines: makeDialogueLines(options.lang),
    output: makeTerminalOutput(options.lang, options.grid.rows),
    grid: options.grid,
  };
}

function fixtureBridge(setup: BridgePayload) {
  const encoder = new TextEncoder();
  const decoder = new TextDecoder();
  const callbacks = new Map<number, (message: unknown) => void>();
  let tauriChannel: ((message: unknown) => void) | undefined;
  let tauriIndex = 0;
  let ev = 1;
  let stream = 0;

  const core = {
    version: setup.build,
    instance_id: setup.epoch,
    boot: "fixture",
    state: "ready",
    started_at: setup.at,
    build: setup.build,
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
    store: {
      state: "ok",
      schema_version: 4,
      path: "/state/ade.sqlite3",
      last_backup: null,
      last_backup_missing: false,
    },
    environment: { source: "inherited", warning: null, read_at: setup.at },
    git: { available: true, version: null },
    projects_root: "/projects",
    control: { available: true },
  };
  const firstTerminal = setup.terminals[0];
  if (!firstTerminal) throw new Error("Missing active terminal");
  const activeTerminal: Common_Terminal = firstTerminal;

  type Emit = (frame: string | ArrayBuffer) => void;

  function sendJson(emit: Emit, frame: object) {
    emit(JSON.stringify(frame));
  }

  function sendSnapshot(emit: Emit, targetStream: number) {
    const bytes = encoder.encode(setup.output);
    sendJson(emit, {
      t: "evt",
      stream: targetStream,
      name: "stream.snapshot",
      data: {
        snap: 1,
        seq: 0,
        generation: activeTerminal.generation,
        ...setup.grid,
        encoding: "vt-replay-1",
        bytes: bytes.length,
      },
    });
    const packet = new Uint8Array(16 + bytes.length);
    const header = new DataView(packet.buffer);
    header.setUint8(0, 2);
    header.setUint8(1, 1);
    header.setUint32(4, targetStream);
    header.setBigUint64(8, 0n);
    packet.set(bytes, 16);
    emit(packet.buffer);
  }

  function dialogueRead() {
    const total = setup.lines.at(-1)?.end ?? 0;
    return {
      state: "available",
      client: "claude_code",
      session_id: setup.sessionId,
      generation: activeTerminal.generation,
      items: setup.lines.flatMap((line) => line.items),
      start: 0,
      end: total,
      size: total,
      older: false,
      more: false,
    };
  }

  function receive(payload: string, emit: Emit) {
    const frame = JSON.parse(payload) as {
      t: string;
      id: number;
      op: string;
      args: Record<string, unknown>;
    };
    const reply = (result: object) =>
      sendJson(emit, { t: "res", id: frame.id, ev, ok: true, result });
    const unsupported = () =>
      sendJson(emit, {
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
    if (frame.t === "hello") {
      sendJson(emit, {
        t: "welcome",
        protocol: 1,
        core,
        limits,
        features: ["agents", "accounts", "control", "attachments"],
        principal: setup.phone
          ? {
              kind: "phone",
              via: "phone-session",
              device_id: setup.phoneDeviceId,
            }
          : { kind: "owner", via: "peer" },
        grants: [{ ops: ["*"], scope: { kind: "all" } }],
      });
      return;
    }
    if (frame.t !== "req") return;
    switch (frame.op) {
      case "core.status":
        reply(status);
        return;
      case "events.subscribe":
        reply({
          sub: 1,
          cursor: { epoch: setup.epoch, ev },
          snapshot: {
            core: status,
            projects: [setup.project],
            terminals: setup.terminals,
            operations: [],
            worktrees: [],
            accounts: [setup.account],
          },
        });
        return;
      case "project.list":
        reply({ projects: [setup.project] });
        return;
      case "terminal.list":
        reply({ terminals: setup.terminals });
        return;
      case "role.list":
        reply({ roles: setup.roles });
        return;
      case "worktree.list":
        reply({ worktrees: [] });
        return;
      case "account.list":
        reply({ accounts: [setup.account] });
        return;
      case "account.resolve":
        reply({
          account: setup.account,
          binding: {
            client: setup.account.client,
            account_id: setup.account.id,
            resolved_by: "role",
          },
        });
        return;
      case "control.approval.list":
        reply({ approvals: [] });
        return;
      case "control.session.list":
        reply({ sessions: [] });
        return;
      case "control.consent.list":
        reply({ consents: [] });
        return;
      case "terminal.attach": {
        const nextStream = ++stream;
        reply({
          stream: nextStream,
          mode: "control",
          mode_used: "snapshot",
          output_epoch: setup.epoch,
          size: setup.grid,
          state: activeTerminal.state,
          generation: activeTerminal.generation,
          seq_head: 0,
          size_owner: false,
        });
        sendSnapshot(emit, nextStream);
        return;
      }
      case "terminal.detach":
        reply({ stream });
        return;
      case "terminal.resize":
        reply({ size: setup.grid });
        return;
      case "dialogue.read":
        reply(dialogueRead());
        return;
      default:
        unsupported();
    }
  }

  localStorage.setItem("ade.ui.language.v1", setup.lang);
  Object.assign(window, { ADE_RENDERER: "dom" });

  if (setup.phone) {
    localStorage.setItem("ade.lan.device.v1", "ade-1264-phone-device");
    class FixtureSocket {
      static readonly CONNECTING = 0;
      static readonly OPEN = 1;
      static readonly CLOSING = 2;
      static readonly CLOSED = 3;
      readyState = FixtureSocket.OPEN;
      protocol = "ade-core.1";
      binaryType = "arraybuffer";
      onopen?: () => void;
      onmessage?: (event: { data: string | ArrayBuffer }) => void;
      onerror?: () => void;
      onclose?: (event: { code: number }) => void;
      constructor() {
        queueMicrotask(() => {
          if (this.readyState === FixtureSocket.OPEN) this.onopen?.();
        });
      }
      send(payload: string) {
        receive(payload, (data) => {
          if (this.readyState === FixtureSocket.OPEN)
            this.onmessage?.({ data });
        });
      }
      close() {
        this.readyState = FixtureSocket.CLOSED;
      }
    }
    Object.assign(window, { WebSocket: FixtureSocket });
    return;
  }

  const emitTauri: Emit = (data) => {
    if (typeof data === "string") {
      const payload = encoder.encode(data);
      const message = new Uint8Array(payload.length + 1);
      message.set(payload, 1);
      tauriChannel?.({ index: tauriIndex++, message });
    } else {
      const payload = new Uint8Array(data);
      const message = new Uint8Array(payload.length + 1);
      message[0] = 1;
      message.set(payload, 1);
      tauriChannel?.({ index: tauriIndex++, message });
    }
  };

  Object.assign(window, {
    isTauri: true,
    __ADE_DESKTOP__: {
      locale: setup.lang === "ru" ? "ru-RU" : "en-US",
      editorSupported: false,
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
          case "list_repositories":
            return [];
          case "ui_ready":
          case "core_close":
            return null;
          case "core_open":
            tauriChannel = callbacks.get(
              (args as { channel: { id: number } }).channel.id,
            );
            tauriIndex = 0;
            return { conn: 1 };
          case "core_send": {
            const body = args as Uint8Array;
            receive(decoder.decode(body.subarray(1)), emitTauri);
            return null;
          }
          default:
            return null;
        }
      },
    },
  });
}

async function openScene(
  page: Page,
  options: {
    lang: Language;
    phone: boolean;
    mode: SceneMode;
    viewport: { width: number; height: number };
    grid: GridSize;
  },
): Promise<{ url: string; fixtureSha256: string }> {
  await page.clock.setFixedTime(new Date(FIXED_NOW_ISO));
  await page.setViewportSize(options.viewport);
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
  const basePayload = makeScenePayload({
    lang: options.lang,
    phone: options.phone,
    mode: options.mode,
    grid: options.grid,
  });
  const complete: BridgePayload = { ...basePayload, ...fixtureBuild() };
  const fixtureSha256 = sha256(JSON.stringify(complete));
  await page.addInitScript(fixtureBridge, complete);
  const url = `/?project=${PROJECT_ID}&tab=terminals&terminal=${WORKER_TERMINAL_ID}`;
  await page.goto(url);
  await expect(page.locator('[data-core="other-build"]')).toHaveCount(0);
  if (options.mode === "stopped") {
    await expect(
      page.locator(".role-view-terminal .stopped-role"),
    ).toBeVisible();
    await expect(
      page.locator(".role-view-terminal .stopped-role [data-launch-account]"),
    ).toBeVisible();
  } else {
    const screen = page.locator(".terminal-screen");
    await expect(screen).toHaveAttribute("data-attachment", "attached");
    await expect(screen).toHaveAttribute(
      "data-rows",
      String(options.grid.rows),
    );
    await expect(screen.locator(".xterm-screen")).toBeVisible();
    await expect(screen.locator(".terminal-empty")).toBeHidden();
  }
  await settlePaint(page);
  return { url, fixtureSha256 };
}

async function settlePaint(page: Page) {
  await expect(page.locator('[data-core="other-build"]')).toHaveCount(0);
  await page.evaluate(() =>
    document.fonts.ready.then(
      () =>
        new Promise<void>((resolve) =>
          requestAnimationFrame(() => requestAnimationFrame(() => resolve())),
        ),
    ),
  );
}

async function measureFirstLookRows(page: Page): Promise<RowMetrics> {
  return page.evaluate(() => {
    const screen = document.querySelector<HTMLElement>(".terminal-screen");
    const mount = document.querySelector<HTMLElement>(".terminal-mount");
    const xterm = document.querySelector<HTMLElement>(".xterm-screen");
    if (!screen || !mount || !xterm) {
      throw new Error("Terminal screen elements are missing");
    }
    const pane = screen.closest<HTMLElement>(".pane");
    const screenBox = screen.getBoundingClientRect();
    const mountBox = mount.getBoundingClientRect();
    const xtermBox = xterm.getBoundingClientRect();
    const paneBox = pane ? pane.getBoundingClientRect() : null;
    const clipTop = Math.max(
      0,
      mountBox.top,
      ...(paneBox ? [paneBox.top] : []),
    );
    const clipBottom = Math.min(
      window.innerHeight,
      mountBox.bottom,
      ...(paneBox ? [paneBox.bottom] : []),
    );
    const totalRows = Number(screen.dataset.rows ?? "0");
    const totalCols = Number(screen.dataset.cols ?? "0");
    const rowPitchPx = totalRows > 0 ? xtermBox.height / totalRows : 0;
    const firstFullRowIndex =
      rowPitchPx > 0
        ? Math.max(0, Math.ceil((clipTop - xtermBox.top - 0.5) / rowPitchPx))
        : 0;
    const lastFullRowExclusive =
      rowPitchPx > 0
        ? Math.min(
            totalRows,
            Math.floor((clipBottom - xtermBox.top + 0.5) / rowPitchPx),
          )
        : 0;
    const gridFullyVisibleRows = Math.max(
      0,
      lastFullRowExclusive - firstFullRowIndex,
    );
    const domRows = [
      ...document.querySelectorAll<HTMLElement>(".xterm-rows > div"),
    ];
    const visibleDomIndices: number[] = [];
    domRows.forEach((row, index) => {
      const rect = row.getBoundingClientRect();
      if (
        rect.height > 0 &&
        rect.top >= clipTop - 0.5 &&
        rect.bottom <= clipBottom + 0.5
      ) {
        visibleDomIndices.push(index);
      }
    });
    return {
      scrollY: window.scrollY,
      viewportWidth: window.innerWidth,
      viewportHeight: window.innerHeight,
      documentScrollWidth: document.documentElement.scrollWidth,
      horizontalOverflowPx: Math.max(
        0,
        document.documentElement.scrollWidth - window.innerWidth,
      ),
      terminalScreenTop: Number(screenBox.top.toFixed(2)),
      terminalScreenBottom: Number(screenBox.bottom.toFixed(2)),
      xtermScreenTop: Number(xtermBox.top.toFixed(2)),
      xtermScreenBottom: Number(xtermBox.bottom.toFixed(2)),
      clipTop: Number(clipTop.toFixed(2)),
      clipBottom: Number(clipBottom.toFixed(2)),
      totalRows,
      totalCols,
      rowPitchPx: Number(rowPitchPx.toFixed(2)),
      firstFullRowIndex,
      lastFullRowExclusive,
      gridFullyVisibleRows,
      domRowCount: domRows.length,
      domFullyVisibleRows: visibleDomIndices.length,
      domFirstVisibleRowIndex: visibleDomIndices[0] ?? null,
      domLastVisibleRowIndex: visibleDomIndices.at(-1) ?? null,
      renderer: screen.dataset.renderer ?? null,
      attachment: screen.dataset.attachment ?? null,
    };
  });
}

async function measureControls(
  page: Page,
  selectors: readonly string[],
): Promise<{
  scrollY: number;
  horizontalOverflowPx: number;
  controls: ControlBox[];
  minTouchTargetPx: number | null;
}> {
  return page.evaluate((list) => {
    const controls: ControlBox[] = [];
    for (const selector of list) {
      for (const element of document.querySelectorAll<HTMLElement>(selector)) {
        const style = getComputedStyle(element);
        const rect = element.getBoundingClientRect();
        if (
          style.display === "none" ||
          style.visibility === "hidden" ||
          rect.width === 0 ||
          rect.height === 0
        ) {
          continue;
        }
        controls.push({
          selector,
          label:
            element.getAttribute("aria-label") ??
            element.innerText.trim().replace(/\s+/g, " "),
          width: Number(rect.width.toFixed(2)),
          height: Number(rect.height.toFixed(2)),
          inViewport:
            rect.left >= -0.5 &&
            rect.right <= window.innerWidth + 0.5 &&
            rect.top >= -0.5 &&
            rect.bottom <= window.innerHeight + 0.5,
        });
      }
    }
    const minTouchTargetPx = controls.length
      ? Math.min(...controls.map((item) => Math.min(item.width, item.height)))
      : null;
    return {
      scrollY: window.scrollY,
      horizontalOverflowPx: Math.max(
        0,
        document.documentElement.scrollWidth - window.innerWidth,
      ),
      controls,
      minTouchTargetPx,
    };
  }, selectors);
}

async function findMidWordBreaks(locator: Locator): Promise<string[]> {
  return locator.evaluate((root) => {
    const broken: string[] = [];
    const walker = document.createTreeWalker(root, NodeFilter.SHOW_TEXT);
    for (let node = walker.nextNode(); node; node = walker.nextNode()) {
      const text = node.textContent ?? "";
      for (const match of text.matchAll(/\S+/g)) {
        const start = match.index ?? 0;
        const range = document.createRange();
        range.setStart(node, start);
        range.setEnd(node, start + match[0].length);
        const lines = new Set(
          [...range.getClientRects()]
            .filter((rect) => rect.width > 0 && rect.height > 0)
            .map((rect) => Math.round(rect.top)),
        );
        if (lines.size > 1) broken.push(match[0]);
      }
    }
    return broken;
  });
}

async function savePhoneFrame(
  page: Page,
  engine: string,
  lang: Language,
  scene: string,
  extra: Partial<PhoneSceneReport> & { selectors: readonly string[] },
) {
  await settlePaint(page);
  const dir = join(CAPTURE.outDir, "phone", engine);
  mkdirSync(dir, { recursive: true });
  const pngFile = `phone-390-${lang}-${scene}.png`;
  const pngPath = join(dir, pngFile);
  const bytes = await page.screenshot({
    path: pngPath,
    animations: "disabled",
  });
  await expect(page.locator('[data-core="other-build"]')).toHaveCount(0);
  const measured = await measureControls(page, extra.selectors);
  expect(measured.horizontalOverflowPx, `${pngFile}: horizontal overflow`).toBe(
    0,
  );
  if (measured.minTouchTargetPx !== null) {
    expect(
      measured.minTouchTargetPx,
      `${pngFile}: touch targets must stay >= 44px`,
    ).toBeGreaterThanOrEqual(43.5);
  }
  const report: PhoneSceneReport = {
    scene: `${lang}-${scene}`,
    lang,
    engine,
    treeSha: CAPTURE.treeSha,
    pngFile,
    pngSha256: sha256(bytes),
    scrollY: measured.scrollY,
    horizontalOverflowPx: measured.horizontalOverflowPx,
    minTouchTargetPx: measured.minTouchTargetPx,
    controls: measured.controls,
    ...(extra.rows ? { rows: extra.rows } : {}),
    ...(extra.midWordBreakWords
      ? { midWordBreakWords: extra.midWordBreakWords }
      : {}),
  };
  writeJsonRecord(join(dir, "phone-measurements.json"), report);
}

const PHONE_HEADER_SELECTORS = [
  ".terminal-head[data-compact] .terminal-attach-menu > .more-menu-toggle",
  ".terminal-head[data-compact] .role-summary > .role-details > .more-menu-toggle",
  ".terminal-head[data-compact] .terminal-toolbar > button",
  ".terminal-head[data-compact] .role-tab-lead button",
  ".terminal-head[data-compact] button.role-tab-more",
  ".terminal-head[data-compact] .role-views > button",
  ".terminal-head[data-compact] .role-warning",
] as const;

const PHONE_VIEWPORT = { width: 390, height: 844 };
const PHONE_GRID: GridSize = { cols: 38, rows: 24 };

test.use({ timezoneId: "UTC", colorScheme: "dark" });

for (const lang of ["ru", "en"] as const) {
  test.describe(`ADE-1264 phone 390x844 (${lang}) @phone`, () => {
    test.use({ locale: LOCALE_COPY[lang].locale });

    test(`at rest and Attach menu open (${lang}) @phone`, async ({
      page,
    }, info) => {
      const copy = LOCALE_COPY[lang];
      await openScene(page, {
        lang,
        phone: true,
        mode: "rest",
        viewport: PHONE_VIEWPORT,
        grid: PHONE_GRID,
      });
      await expect(page.locator(".project-head[data-compact]")).toBeVisible();
      await expect(page.locator(".terminal-head[data-compact]")).toBeVisible();
      await expect(page.locator(".owner-attachments")).toHaveCount(0);
      await expect(page.locator(".terminal-head .role-warning")).toHaveCount(0);

      const attachToggle = page.locator(
        ".terminal-head[data-compact] .terminal-attach-menu > .more-menu-toggle",
      );
      await expect(attachToggle).toBeVisible();
      await expect(attachToggle).toBeEnabled();

      const rows = await measureFirstLookRows(page);
      expect(rows.scrollY, "at rest must not scroll before capture").toBe(0);
      expect(rows.gridFullyVisibleRows).toBeGreaterThanOrEqual(8);
      expect(rows.domFullyVisibleRows).toBeGreaterThanOrEqual(8);
      await savePhoneFrame(page, info.project.name, lang, "rest", {
        selectors: PHONE_HEADER_SELECTORS,
        rows,
      });

      await attachToggle.click();
      await expect(attachToggle).toHaveAttribute("aria-expanded", "true");
      const menuList = page.locator(
        ".terminal-head[data-compact] .terminal-attach-menu > .more-menu-list",
      );
      await expect(menuList).toBeVisible();
      const items = menuList.locator("button");
      await expect(items).toHaveCount(3);
      await expect(items).toHaveText([...copy.attachMenuButtons]);
      const menuBox = await menuList.boundingBox();
      expect(menuBox).not.toBeNull();
      expect(menuBox!.x).toBeGreaterThanOrEqual(0);
      expect(menuBox!.y).toBeGreaterThanOrEqual(0);
      expect(menuBox!.x + menuBox!.width).toBeLessThanOrEqual(
        PHONE_VIEWPORT.width + 0.5,
      );
      expect(menuBox!.y + menuBox!.height).toBeLessThanOrEqual(
        PHONE_VIEWPORT.height + 0.5,
      );
      await savePhoneFrame(page, info.project.name, lang, "attach-menu", {
        selectors: [
          ...PHONE_HEADER_SELECTORS,
          ".terminal-attach-menu > .more-menu-list > button",
        ],
      });
    });

    test(`warning folded first-look row count and warning open (${lang}) @phone`, async ({
      page,
    }, info) => {
      const copy = LOCALE_COPY[lang];
      await openScene(page, {
        lang,
        phone: true,
        mode: "warning",
        viewport: PHONE_VIEWPORT,
        grid: PHONE_GRID,
      });
      // First look without any earlier scrolling.
      const warning = page.locator(
        ".terminal-head[data-compact] .role-warning",
      );
      await expect(warning).toHaveCount(1);
      await expect(warning).toBeInViewport({ ratio: 1 });
      await expect(warning).toContainText(copy.hookWarningSnippet);
      await expect(warning).toHaveCSS("border-left-width", "3px");
      await expect(warning.locator("span")).toHaveCSS("white-space", "nowrap");
      await expect(warning.locator("span")).toHaveCSS(
        "text-overflow",
        "ellipsis",
      );
      const detailsToggle = page.locator(
        ".terminal-head[data-compact] .role-summary > .role-details > .more-menu-toggle",
      );
      await expect(detailsToggle).toHaveAttribute("aria-expanded", "false");
      await expect(
        page.locator(".role-details > .more-menu-list"),
      ).toBeHidden();

      const rows = await measureFirstLookRows(page);
      expect(
        rows.scrollY,
        "warning-folded measurement must occur at scrollY 0 without earlier scrolling",
      ).toBe(0);
      expect(
        rows.gridFullyVisibleRows,
        `${lang} warning-folded grid fully visible rows`,
      ).toBeGreaterThanOrEqual(8);
      expect(
        rows.domFullyVisibleRows,
        `${lang} warning-folded DOM fully visible rows`,
      ).toBeGreaterThanOrEqual(8);
      await savePhoneFrame(page, info.project.name, lang, "warning-folded", {
        selectors: PHONE_HEADER_SELECTORS,
        rows,
      });

      await warning.click();
      await expect(detailsToggle).toHaveAttribute("aria-expanded", "true");
      const panel = page.locator(".role-details > .more-menu-list");
      await expect(panel).toBeVisible();
      await expect(panel.locator(".hook-status p")).toContainText(
        copy.hookWarningSnippet,
      );
      await expect(panel.locator(".role-tab-facts")).toBeVisible();
      const panelBox = await panel.boundingBox();
      expect(panelBox).not.toBeNull();
      expect(panelBox!.x).toBeGreaterThanOrEqual(0);
      expect(panelBox!.x + panelBox!.width).toBeLessThanOrEqual(
        PHONE_VIEWPORT.width + 0.5,
      );
      await savePhoneFrame(page, info.project.name, lang, "warning-open", {
        selectors: PHONE_HEADER_SELECTORS,
      });
    });

    test(`stopped agent with long start text (${lang}) @phone`, async ({
      page,
    }, info) => {
      const copy = LOCALE_COPY[lang];
      await openScene(page, {
        lang,
        phone: true,
        mode: "stopped",
        viewport: PHONE_VIEWPORT,
        grid: PHONE_GRID,
      });
      const card = page.locator(".role-view-terminal .stopped-role");
      await expect(card).toBeInViewport({ ratio: 1 });
      const cardStart = card.getByRole("button", {
        name: copy.startFreshLabel,
        exact: true,
      });
      await expect(cardStart).toBeVisible();
      const cardBreaks = await findMidWordBreaks(cardStart);
      expect(
        cardBreaks,
        "no mid-word break in stopped card start button",
      ).toEqual([]);
      await savePhoneFrame(
        page,
        info.project.name,
        lang,
        "stopped-long-start",
        {
          selectors: [
            ...PHONE_HEADER_SELECTORS,
            ".role-view-terminal .stopped-role button",
          ],
          midWordBreakWords: cardBreaks,
        },
      );

      const dialogueTab = page.locator(
        '.terminal-head[data-compact] .role-views > button[data-view="dialogue"]',
      );
      await dialogueTab.click();
      await expect(dialogueTab).toHaveAttribute("aria-pressed", "true");
      const headerStart = page
        .locator(".terminal-head[data-compact] .role-tab-lead")
        .getByRole("button", { name: copy.startFreshLabel, exact: true });
      await expect(headerStart).toBeVisible();
      const headerBreaks = await findMidWordBreaks(headerStart);
      expect(
        headerBreaks,
        "no mid-word break in compact header start button",
      ).toEqual([]);
      await savePhoneFrame(
        page,
        info.project.name,
        lang,
        "stopped-long-start-dialogue",
        {
          selectors: PHONE_HEADER_SELECTORS,
          midWordBreakWords: headerBreaks,
        },
      );
    });

    test(`detached terminal (${lang}) @phone`, async ({ page }, info) => {
      const copy = LOCALE_COPY[lang];
      await openScene(page, {
        lang,
        phone: true,
        mode: "rest",
        viewport: PHONE_VIEWPORT,
        grid: PHONE_GRID,
      });
      const detachButton = page.locator(
        ".terminal-head[data-compact] .terminal-toolbar .terminal-attach",
      );
      await expect(detachButton).toHaveAttribute(
        "aria-label",
        copy.detachLabel,
      );
      await detachButton.click();

      await expect(page.locator(".terminal-screen")).toHaveAttribute(
        "data-attachment",
        "detached",
      );
      const toolbar = page.locator(
        '.terminal-display .terminal-toolbar[data-state="detached"]',
      );
      await expect(toolbar).toBeVisible();
      await expect(
        toolbar.locator('.terminal-status[data-state="detached"]'),
      ).toHaveText(copy.detachedStatus);
      await expect(toolbar.locator(".terminal-attach")).toHaveText(
        copy.attachTerminalLabel,
      );
      await expect(
        page.locator(
          ".terminal-head[data-compact] .terminal-attach-menu > .more-menu-toggle",
        ),
      ).toBeDisabled();
      await savePhoneFrame(page, info.project.name, lang, "detached", {
        selectors: [
          ...PHONE_HEADER_SELECTORS,
          ".terminal-display .terminal-toolbar > button",
        ],
      });
    });
  });
}

const DESKTOP_CASES = [
  {
    name: "desktop-1440x900-ru-rest",
    viewport: { width: 1440, height: 900 },
    grid: { cols: 64, rows: 22 },
    mode: "rest" as const,
    compact: false,
  },
  {
    name: "desktop-1440x900-ru-warning",
    viewport: { width: 1440, height: 900 },
    grid: { cols: 64, rows: 22 },
    mode: "warning" as const,
    compact: false,
  },
  {
    name: "desktop-800x600-ru-rest",
    viewport: { width: 800, height: 600 },
    grid: { cols: 44, rows: 14 },
    mode: "rest" as const,
    compact: true,
  },
  {
    name: "desktop-800x600-ru-warning",
    viewport: { width: 800, height: 600 },
    grid: { cols: 44, rows: 14 },
    mode: "warning" as const,
    compact: true,
  },
] as const;

test.describe("ADE-1264 desktop invariance baseline vs product @desktop", () => {
  test.use({ locale: "ru-RU" });

  for (const item of DESKTOP_CASES) {
    test(`${item.name} @desktop`, async ({ page }, info) => {
      const { url, fixtureSha256 } = await openScene(page, {
        lang: "ru",
        phone: false,
        mode: item.mode,
        viewport: item.viewport,
        grid: item.grid,
      });
      if (item.compact) {
        await expect(page.locator(".project-head[data-compact]")).toBeVisible();
        await expect(
          page.locator(".terminal-head[data-compact]"),
        ).toBeVisible();
        if (item.mode === "warning") {
          await expect(
            page.locator(".terminal-head[data-compact] .role-warning"),
          ).toBeVisible();
        }
      } else {
        await expect(
          page.locator(".project-head:not([data-compact])"),
        ).toBeVisible();
        await expect(
          page.locator(".terminal-head:not([data-compact])"),
        ).toBeVisible();
        await expect(page.locator(".role-view[data-split]")).toBeVisible();
      }
      await settlePaint(page);

      const dir = join(
        CAPTURE.outDir,
        "desktop",
        CAPTURE.phase,
        info.project.name,
      );
      mkdirSync(dir, { recursive: true });
      const pngFile = `${item.name}.png`;
      const bytes = await page.screenshot({
        path: join(dir, pngFile),
        animations: "disabled",
      });
      await expect(page.locator('[data-core="other-build"]')).toHaveCount(0);

      const domMeta = await page.evaluate(() => {
        const screen = document.querySelector<HTMLElement>(".terminal-screen");
        return {
          deviceScaleFactor: window.devicePixelRatio,
          userAgent: navigator.userAgent,
          renderer: screen?.dataset.renderer ?? null,
          cols: screen?.dataset.cols ?? null,
          rows: screen?.dataset.rows ?? null,
          attachment: screen?.dataset.attachment ?? null,
          projectCompact:
            document.querySelector(".project-head[data-compact]") !== null,
          terminalCompact:
            document.querySelector(".terminal-head[data-compact]") !== null,
        };
      });

      const record: DesktopParityRecord = {
        scene: item.name,
        engine: info.project.name,
        phase: CAPTURE.phase,
        treeSha: CAPTURE.treeSha,
        distManifestSha256: CAPTURE.distManifestSha256,
        specSha256: CAPTURE.specSha256,
        origin: ORIGIN,
        url,
        fixedNowIso: FIXED_NOW_ISO,
        locale: "ru-RU",
        language: "ru",
        colorScheme: "dark",
        viewport: item.viewport,
        deviceScaleFactor: domMeta.deviceScaleFactor,
        userAgent: domMeta.userAgent,
        renderer: domMeta.renderer,
        cols: domMeta.cols,
        rows: domMeta.rows,
        attachment: domMeta.attachment,
        projectCompact: domMeta.projectCompact,
        terminalCompact: domMeta.terminalCompact,
        fixtureSha256,
        pngFile,
        pngSha256: sha256(bytes),
      };
      writeJsonRecord(join(dir, "desktop-parity.json"), record);
    });
  }
});
