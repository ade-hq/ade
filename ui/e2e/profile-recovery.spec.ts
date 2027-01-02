import { expect, test, type Locator, type Page } from "@playwright/test";
import { once, type EventEmitter } from "node:events";
import { createServer, type IncomingMessage, type Server } from "node:http";
import { createRequire } from "node:module";
import { addCoreBridge, shot, type FixtureBuild } from "./support/core-build";
import type {
  ProfileRecoveryRegistration,
  ProfileRecoveryReview,
} from "../src/data/projects-source";
import type {
  Common_Account,
  Common_AdapterHandoverPackPreview,
  Common_Project,
  Common_Terminal,
} from "../src/ipc/wire.generated";

const id = (suffix: number) =>
  `01a254bc-f780-7000-8000-${String(suffix).padStart(12, "0")}`;
const projectId = id(1);
const terminalId = id(2);
const roleId = id(3);
const accountId = id(4);
const alternateId = id(5);
const freshId = id(6);
const epoch = id(7);
const deviceId = id(8);
const at = "2026-12-10T04:00:00.000Z";
const expires = "2026-12-10T04:05:00.000Z";
const originalModel = "fixture-original-model";
const cataloguedModel = "fixture-catalogued-model";
const unlistedModel = "fixture-custom-model";
const alternateModel = "fixture-other-model";
const effort = "xhigh";
const replacementHome = "/profiles/replacement";
const note = "Keep the handover draft.";
const alternateLabel = "Other Codex";
const freshLabel = "New Codex registration";

const project: Common_Project = {
  id: projectId,
  key: "fixture",
  name: "Fixture project",
  path: "/projects/fixture",
  canonical_path: "/projects/fixture",
  common_dir: "/projects/fixture/.git",
  default_branch: "main",
  agent_mode: "single",
  state: "ok",
  summary: {
    worktrees: {
      total: 0,
      sibling: 0,
      external: 0,
      missing: 0,
      possible_survivors: 0,
    },
    terminals: { running: 1 },
  },
  added_at: at,
};
const account: Common_Account = {
  id: accountId,
  client: "codex",
  label: "Original Codex",
  kind: "subscription",
  overage: "none",
  limit_ceiling_percent: 90,
  home: {
    path: "/profiles/original",
    canonical_path: "/profiles/original",
    location: "ade",
    origin: "created",
    state: "ok",
  },
  is_default: true,
  sign_in: {
    state: "signed_in",
    source: "vendor_status",
    method: "chatgpt",
    checked_at: at,
    identity: null,
    plan: null,
    expires_at: null,
  },
  limits: null,
  projection: "none",
  created_at: at,
  updated_at: at,
};
const terminal: Common_Terminal = {
  id: terminalId,
  project_id: projectId,
  worktree_id: null,
  cwd: project.path,
  shell: { program: "/usr/bin/codex", args: [] },
  title: "Fixture agent",
  title_user: "Fixture agent",
  title_program: null,
  size: { cols: 80, rows: 24 },
  state: "running",
  generation: 1,
  process: null,
  exit: null,
  survivors: "none",
  output_epoch: epoch,
  seq_head: 0,
  attached: 0,
  position: 0,
  created_at: at,
  accounts: [{ client: "codex", account_id: accountId, resolved_by: "role" }],
  agent: {
    role_id: roleId,
    client: "codex",
    session_mode: "new",
    model: originalModel,
    effort: "high",
    state: "waiting_input",
    state_since: at,
    idle_confirmed_at: at,
    session: {
      client: "codex",
      id: id(9),
      bound_by: "launch",
      verification: "verified",
      resumable: true,
    },
    last_error: null,
    limit: null,
    usage: {
      input_tokens: 11200,
      output_tokens: 1300,
      cache_read_tokens: 0,
      cache_write_tokens: 0,
      reasoning_tokens: null,
    },
    notes: [],
  },
};

type Request = {
  t: "req";
  id: number;
  op: string;
  args: Record<string, unknown>;
  op_id?: string;
};

type FixtureWindow = Window & {
  profileFixtureRequest?: (text: string) => Promise<void>;
  profileFixtureDeliver?: (frame: object) => void;
};

function desktopBridge({ desktop }: FixtureBuild) {
  const bridge: FixtureWindow = window;
  const callbacks = new Map<number, (message: unknown) => void>();
  let index = 0;
  let channel: ((message: unknown) => void) | undefined;
  bridge.profileFixtureDeliver = (frame) => {
    const payload = new TextEncoder().encode(JSON.stringify(frame));
    const message = new Uint8Array(payload.length + 1);
    message.set(payload, 1);
    channel?.({ index: index++, message });
  };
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
          case "core_open":
            channel = callbacks.get(
              (args as { channel: { id: number } }).channel.id,
            );
            index = 0;
            return { conn: 1 };
          case "core_send":
            await bridge.profileFixtureRequest?.(
              new TextDecoder().decode((args as Uint8Array).subarray(1)),
            );
            return null;
          case "desktop_build":
            return desktop;
          case "editor_options":
          case "list_repositories":
            return [];
          default:
            return null;
        }
      },
    },
  });
}

const readOps = [
  "core.status",
  "events.subscribe",
  "terminal.list",
  "role.list",
  "worktree.list",
  "account.list",
  "account.resolve",
  "account.project.get",
  "account.model_options",
  "agent.handover_pack",
];
const profileOps = [
  "account.profile.review",
  "account.profile.cancel",
  "account.profile.confirm",
];

type FixtureOptions = {
  client?: "codex" | "qwen_code";
  phone?: boolean;
  implicit?: boolean;
  compatible?: boolean;
  fault?: string;
  soleAccount?: boolean;
  bothQwenProfilesChanged?: boolean;
  holdReview?: boolean;
  holdConfirm?: boolean;
  catalogueGate?: Promise<void>;
  confirmError?: "conflict" | "timeout";
};

type SendFrame = (frame: object) => Promise<void>;

function fixtureCore(options: FixtureOptions) {
  const client = options.client ?? "codex";
  const original: Common_Account =
    client === "codex"
      ? account
      : {
          ...account,
          client,
          label: "Original Qwen",
          kind: "api_key",
          overage: "unknown",
          limit_ceiling_percent: undefined,
          sign_in: {
            ...account.sign_in,
            state: "configured",
            source: "credential_present",
            method: null,
          },
        };
  const accountRows = [{ ...original }];
  if (!options.soleAccount)
    accountRows.push({
      ...original,
      id: alternateId,
      label: client === "codex" ? alternateLabel : "Other Qwen",
      is_default: false,
      home: {
        ...account.home,
        path: "/profiles/other",
        canonical_path: "/profiles/other",
      },
    });
  let current: Common_Terminal = {
    ...terminal,
    shell:
      client === "codex"
        ? terminal.shell
        : { program: "/usr/bin/qwen", args: [] },
    accounts: options.implicit
      ? []
      : terminal.accounts?.map((binding) => ({ ...binding, client })),
    agent: terminal.agent && {
      ...terminal.agent,
      client,
      session: terminal.agent.session && { ...terminal.agent.session, client },
    },
  };
  let ev = 1;
  let reviewNumber = 0;
  let reviewed: ProfileRecoveryReview | undefined;
  let negotiated: string[] = [];
  let heldConfirmation: (() => Promise<void>) | undefined;
  let registered = false;
  let subscription: SendFrame | undefined;
  const requests: Request[] = [];
  const heldReviews: (() => Promise<void>)[] = [];
  const core = {
    version: "0.1.0",
    instance_id: epoch,
    boot: "fixture",
    state: "ready",
    started_at: at,
    build: "0.1.0",
  };
  const limits = {
    max_frame_bytes: 4194304,
    max_inflight: 64,
    max_input_bytes: 65536,
    input_queue_bytes: 1_048_576,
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
    environment: { source: "inherited", warning: null, read_at: at },
    git: { available: true, version: null },
    projects_root: "/projects",
  };
  const role = {
    id: roleId,
    project_id: projectId,
    key: "agent",
    title: terminal.title,
    client,
    model: current.agent?.model,
    effort: current.agent?.effort,
    worktree_id: null,
    terminal_id: terminalId,
    session: current.agent?.session,
    history: [],
    state: terminal.agent?.state,
    created_at: at,
    updated_at: at,
    removed_at: null,
  };
  const preview: Common_AdapterHandoverPackPreview = {
    estimate: true,
    resume: {
      available: true,
      via: "relaunch",
      reasons: [],
      checked: [],
      deferred: [],
    },
    note: { possible_after_wait: false, eligible_now: true },
    confirm_default: false,
    parts: [
      { kind: "header", state: "included", file: "README.md", bytes: 40 },
    ],
  };

  async function receive(text: string, deliver: SendFrame) {
    const frame = JSON.parse(text) as
      Request | { t: "hello"; features: string[]; auth?: { scheme: string } };
    if (frame.t === "hello") {
      const offered = [
        "agents",
        "accounts",
        "account_model_catalog",
        "account_profile_status",
      ];
      if (!options.phone && options.compatible !== false)
        offered.push("account_profile_recovery");
      if (options.phone) expect(frame.auth?.scheme).toBe("phone-session");
      negotiated = offered.filter((feature) =>
        frame.features.includes(feature),
      );
      await deliver({
        t: "welcome",
        protocol: 1,
        core,
        features: negotiated,
        limits,
        principal: options.phone
          ? { kind: "phone", via: "phone-session", device_id: deviceId }
          : { kind: "owner", via: "peer" },
        grants: [
          {
            ops: options.phone ? readOps : ["*"],
            scope: { kind: "all" },
          },
        ],
      });
      return;
    }
    if (frame.t !== "req") return;
    requests.push(frame);
    const reply = (result: object) =>
      deliver({ t: "res", id: frame.id, ev, ok: true, result });
    const refuse = (code: string, admitted = false) =>
      deliver({
        t: "res",
        id: frame.id,
        ev,
        ok: false,
        error: { code, message: code, details: {}, admitted, retryable: false },
      });
    const selected = accountRows.find((row) =>
      frame.args.account_id ? row.id === frame.args.account_id : row.is_default,
    );
    if (
      profileOps.includes(frame.op) &&
      !negotiated.includes("account_profile_recovery")
    ) {
      await refuse(options.phone ? "permission_denied" : "unknown_op");
      return;
    }
    switch (frame.op) {
      case "core.status":
        await reply(status);
        break;
      case "events.subscribe":
        subscription = deliver;
        await reply({
          sub: 1,
          cursor: { epoch, ev },
          snapshot: {
            core: status,
            projects: [project],
            terminals: [current],
            worktrees: [],
            operations: [],
            accounts: accountRows,
          },
        });
        break;
      case "terminal.list":
        await reply({ terminals: [current] });
        break;
      case "role.list":
        await reply({ roles: [role] });
        break;
      case "worktree.list":
        await reply({ worktrees: [] });
        break;
      case "account.list":
        await reply({ accounts: accountRows });
        break;
      case "account.resolve":
        if (frame.args.client !== client || !selected)
          await refuse("no_account");
        else
          await reply({
            binding: {
              client,
              account_id: selected.id,
              resolved_by: "client_default",
            },
            account: selected,
          });
        break;
      case "account.project.get":
        await reply({
          settings: { project_id: projectId, auto_move: false, allowed: [] },
        });
        break;
      case "account.model_options": {
        if (options.catalogueGate) await options.catalogueGate;
        let error: string | undefined;
        if (selected?.id === freshId) error = "auth_required";
        if (selected?.id === accountId) {
          error =
            selected.home.canonical_path === replacementHome
              ? "profile_changed"
              : options.fault;
        }
        // Both directories are present in account.list, but their bindings changed in place.
        if (
          options.bothQwenProfilesChanged &&
          client === "qwen_code" &&
          selected
        )
          error = "profile_changed";
        if (
          error?.startsWith("profile_") &&
          !negotiated.includes("account_profile_status")
        )
          error = "auth_required";
        const available = selected && !error;
        const availableModel =
          selected?.id === alternateId ? alternateModel : originalModel;
        await reply({
          default_model: available ? availableModel : null,
          models: available
            ? [
                {
                  id: availableModel,
                  output_micros_per_mtok: null,
                  efforts: null,
                },
                ...(client === "codex" && selected.id === accountId
                  ? [
                      {
                        id: cataloguedModel,
                        output_micros_per_mtok: null,
                        efforts: ["medium", effort],
                      },
                    ]
                  : []),
              ]
            : [],
          efforts: available && client === "codex" ? ["high"] : [],
          catalog: {
            account_id: selected?.id ?? null,
            account_kind: selected?.kind ?? null,
            source: available
              ? client === "codex"
                ? "vendor_cache"
                : "configured"
              : null,
            fetched_at: null,
            stale_at: null,
            published_on: null,
            refreshable: false,
            status: available ? "ready" : "unavailable",
            error: error ?? null,
          },
        });
        break;
      }
      case "agent.handover_pack":
        await reply(preview);
        break;
      case "account.profile.review": {
        if (client !== "codex") {
          await refuse("unsupported");
          break;
        }
        expect(frame.args).toEqual({ account_id: accountId });
        const review: ProfileRecoveryReview = {
          review_id: id(100 + ++reviewNumber),
          account_id: accountId,
          expires_at: expires,
          was_default: true,
          projects: [{ id: projectId, name: project.name }],
          roles: [{ id: roleId, name: terminal.title }],
        };
        reviewed = review;
        if (options.holdReview) heldReviews.push(() => reply(review));
        else await reply(review);
        break;
      }
      case "account.profile.cancel":
        expect(frame.args).toEqual({ review_id: reviewed?.review_id });
        reviewed = undefined;
        await reply({ cancelled: true });
        break;
      case "account.profile.confirm": {
        expect(reviewed).toBeDefined();
        expect(frame.args).toEqual({
          review_id: reviewed?.review_id,
          accept_new_registration: true,
        });
        expect(frame.op_id).toMatch(
          /^[0-9a-f]{8}-[0-9a-f]{4}-7[0-9a-f]{3}-[89ab][0-9a-f]{3}-[0-9a-f]{12}$/,
        );
        reviewed = undefined;
        if (options.confirmError) {
          await refuse(
            options.confirmError,
            options.confirmError === "timeout",
          );
          break;
        }
        const receipt: ProfileRecoveryRegistration = {
          account_id: accountId,
          new_account_id: freshId,
          label: freshLabel,
        };
        const complete = () => {
          registered = true;
          return reply(receipt);
        };
        if (options.holdConfirm) heldConfirmation = complete;
        else await complete();
        break;
      }
      default:
        await refuse("unsupported");
    }
  }

  async function publish(name: string, data: object) {
    if (!subscription) throw new Error("The profile fixture has no subscriber");
    await subscription({ t: "evt", sub: 1, ev: ++ev, name, data });
  }

  return {
    receive,
    catalogueReads: () =>
      requests.filter((frame) => frame.op === "account.model_options").length,
    catalogueTargets: () =>
      requests
        .filter((frame) => frame.op === "account.model_options")
        .map((frame) => frame.args.account_id),
    operations: () =>
      requests
        .filter((frame) => profileOps.includes(frame.op))
        .map((frame) => frame.op),
    writes: () =>
      requests
        .filter(
          (frame) =>
            frame.op_id ||
            /^(account\.(profile|model_options_refresh)|agent\.(relaunch|handover_confirm|stop)|terminal\.(create|respawn|close))/.test(
              frame.op,
            ),
        )
        .map((frame) => frame.op),
    replaceProfile: async () => {
      // The same configured path now resolves to a replacement directory.
      const updated = {
        ...original,
        home: { ...original.home, canonical_path: replacementHome },
      };
      accountRows[0] = updated;
      await publish("account.updated", { account: updated });
    },
    publishTerminal: async (
      state: "running" | "waiting_input",
      generation = current.generation,
    ) => {
      const agent = current.agent;
      if (!agent) throw new Error("The profile fixture needs a managed agent");
      current = {
        ...current,
        generation,
        agent: {
          ...agent,
          state,
          idle_confirmed_at: state === "waiting_input" ? at : null,
        },
      };
      await publish("terminal.updated", { terminal: current });
    },
    publishRegistration: async () => {
      expect(registered).toBe(true);
      const previous = accountRows.find((row) => row.id === accountId);
      if (!previous)
        throw new Error("The original registration must remain in the fixture");
      const retired: Common_Account = {
        ...previous,
        home: { ...previous.home, state: "missing" },
      };
      const fresh: Common_Account = {
        id: freshId,
        client: "codex",
        label: freshLabel,
        kind: "subscription",
        is_default: false,
        home: { ...previous.home, origin: "adopted" },
        overage: "unknown",
        sign_in: {
          state: "unknown",
          source: "none",
          method: null,
          identity: null,
          plan: null,
          expires_at: null,
          checked_at: null,
        },
        limits: null,
        projection: "none",
        created_at: at,
        updated_at: at,
      };
      accountRows[0] = retired;
      accountRows.push(fresh);
      await publish("account.updated", { account: retired });
      await publish("account.added", { account: fresh });
    },
    changeDefault: async () => {
      for (const [index, row] of accountRows.entries()) {
        const updated = { ...row, is_default: row.id === alternateId };
        accountRows[index] = updated;
        await publish("account.updated", { account: updated });
      }
    },
    pendingReviews: () => heldReviews.length,
    answerReview: () => heldReviews.shift()?.(),
    holdingConfirm: () => Boolean(heldConfirmation),
    answerConfirm: () => heldConfirmation?.(),
  };
}

async function fixture(page: Page, options: FixtureOptions = {}) {
  const backend = fixtureCore(options);
  const deliver: SendFrame = (frame) =>
    page.evaluate(
      (frame) => (window as FixtureWindow).profileFixtureDeliver?.(frame),
      frame,
    );
  await page.exposeFunction("profileFixtureRequest", (text: string) =>
    backend.receive(text, deliver),
  );
  await addCoreBridge(page, desktopBridge, {});
  return backend;
}

type PairedSocket = {
  protocol: string;
  on(event: "message", receive: (message: Buffer) => Promise<void>): void;
  on(event: "error", receive: () => void): void;
  send(message: string, done: (error?: Error) => void): void;
  terminate(): void;
};

type PairedServer = EventEmitter & {
  clients: ReadonlySet<PairedSocket>;
  close(done: () => void): void;
};

function pairedServer(listener: Server) {
  // Use Playwright's pinned server for the HTTP upgrade, as in setup-checks.
  const require = createRequire(import.meta.url);
  const fromTest = createRequire(
    require.resolve("@playwright/test/package.json"),
  );
  const fromPlaywright = createRequire(
    fromTest.resolve("playwright/package.json"),
  );
  const { wsServer } = fromPlaywright("playwright-core/lib/utilsBundle") as {
    wsServer: new (options: {
      server: Server;
      path: string;
      handleProtocols: (protocols: Set<string>) => string | false;
      verifyClient: (
        info: { req: IncomingMessage },
        done: (accepted: boolean, status: number) => void,
      ) => void;
    }) => PairedServer;
  };
  return new wsServer({
    server: listener,
    path: "/core",
    handleProtocols: (protocols) =>
      protocols.has("ade-core.1") ? "ade-core.1" : false,
    verifyClient: ({ req }, done) => {
      const address = listener.address();
      const host =
        address && typeof address !== "string"
          ? `${address.address}:${address.port}`
          : null;
      done(
        host !== null &&
          req.headers.host === host &&
          req.headers.origin === `http://${host}`,
        403,
      );
    },
  });
}

const pairedTest = test.extend<{
  pairedOptions: Pick<FixtureOptions, "client" | "soleAccount" | "fault">;
  paired: {
    origin: string;
    protocols: string[];
    backend: ReturnType<typeof fixtureCore>;
  };
}>({
  pairedOptions: [{}, { option: true }],
  async paired({ baseURL, pairedOptions }, use) {
    if (!baseURL)
      throw new Error("The paired fixture needs the preview origin");
    const preview = new URL(baseURL);
    if (
      preview.origin !== `http://127.0.0.1:${preview.port}` ||
      preview.username ||
      preview.password
    )
      throw new Error("The paired fixture needs a loopback preview");

    const backend = fixtureCore({
      phone: true,
      fault: "profile_changed",
      ...pairedOptions,
    });
    const protocols: string[] = [];
    const assets = new AbortController();
    const listener = createServer(async (request, response) => {
      if (request.method !== "GET" && request.method !== "HEAD") {
        response.writeHead(405, { Allow: "GET, HEAD" }).end();
        return;
      }
      try {
        const target = request.url;
        if (!target?.startsWith("/") || target.startsWith("//")) {
          response.writeHead(400).end();
          return;
        }
        const upstream = new URL(target, preview);
        if (upstream.origin !== preview.origin) {
          response.writeHead(400).end();
          return;
        }
        if (upstream.pathname === "/core") {
          response
            .writeHead(426, { Connection: "Upgrade", Upgrade: "websocket" })
            .end();
          return;
        }
        const asset = await fetch(upstream, {
          headers: { Connection: "close" },
          redirect: "error",
          signal: assets.signal,
        });
        let body = Buffer.from(await asset.arrayBuffer());
        if (upstream.pathname === "/" && asset.ok) {
          const html = body.toString("utf8");
          if (!html.includes("<head>")) throw new Error("Missing preview head");
          body = Buffer.from(
            html.replace(
              "<head>",
              '<head><meta name="ade-core" content="lan">',
            ),
          );
        }
        response.writeHead(asset.status, {
          "Content-Type":
            asset.headers.get("content-type") ?? "application/octet-stream",
          "Content-Length": body.length,
          "Cache-Control": "no-store",
        });
        response.end(request.method === "HEAD" ? undefined : body);
      } catch {
        if (!assets.signal.aborted) response.writeHead(502).end();
      }
    });
    const server = pairedServer(listener);
    server.on("connection", (socket: PairedSocket) => {
      protocols.push(socket.protocol);
      socket.on("error", () => socket.terminate());
      socket.on("message", async (message) => {
        try {
          await backend.receive(
            message.toString(),
            (frame) =>
              new Promise<void>((resolve, reject) => {
                socket.send(JSON.stringify(frame), (error) =>
                  error ? reject(error) : resolve(),
                );
              }),
          );
        } catch {
          socket.terminate();
        }
      });
    });

    try {
      listener.listen(0, "127.0.0.1");
      await once(listener, "listening");
      const address = listener.address();
      if (!address || typeof address === "string")
        throw new Error("The paired fixture has no loopback port");
      await use({
        origin: `http://127.0.0.1:${address.port}`,
        protocols,
        backend,
      });
    } finally {
      assets.abort();
      for (const socket of server.clients) socket.terminate();
      const closed = Promise.all([
        new Promise<void>((resolve) => server.close(resolve)),
        new Promise<void>((resolve) => listener.close(() => resolve())),
      ]);
      listener.closeAllConnections();
      await closed;
    }
  },
});

const labels = {
  en: {
    more: "More actions",
    open: "Replace agent, model, or account…",
    form: "Replace agent",
    replace: "Replace",
    cancelReplace: "Cancel",
    stopNow: "Stop and apply now",
    interrupt: "Interrupt the working agent?",
    confirmReplace: "Yes, replace",
    account: "Account",
    model: "Model",
    other: "Other model…",
    effort: "Effort",
    savedEffort: "Extra high",
    custom: "Model ID",
    fresh: "New session with the context handed over",
    resume: "Continue this session",
    note: "Anything else to pass on",
    agentNote: "Ask the agent to write a note before it stops",
    changed: "Profile folder changed",
    review: "Review profile",
    cancel: "Cancel review",
    register: "Register for future use",
    select: "Select new account",
    success: "Profile registered",
    phone: /Open adehq on the computer/,
    defaultImpact: /The default still points to the original account/,
  },
  ru: {
    more: "Ещё действия",
    open: "Заменить агента, модель или аккаунт…",
    form: "Заменить агента",
    replace: "Заменить",
    cancelReplace: "Отмена",
    stopNow: "Остановить и применить сейчас",
    interrupt: "Прервать работу агента?",
    confirmReplace: "Да, заменить",
    account: "Аккаунт",
    model: "Модель",
    other: "Другая модель…",
    effort: "Усилие",
    savedEffort: "Очень высокое",
    custom: "Идентификатор модели",
    fresh: "Новая сессия с передачей контекста",
    resume: "Продолжить эту сессию",
    note: "Что передать дополнительно",
    agentNote: "Попросить агента написать записку перед остановкой",
    changed: "Папка профиля изменилась",
    review: "Проверить профиль",
    cancel: "Отменить проверку",
    register: "Зарегистрировать для будущих сессий",
    select: "Выбрать новый аккаунт",
    success: "Профиль зарегистрирован",
    phone: /Откройте adehq на компьютере/,
    defaultImpact: /По умолчанию по-прежнему выбран прежний аккаунт/,
  },
};

async function open(
  page: Page,
  language: keyof typeof labels,
  width: number,
  origin = "",
) {
  const text = labels[language];
  await page.setViewportSize({ width, height: width === 390 ? 844 : 900 });
  await page.clock.setFixedTime(new Date(at));
  await page.addInitScript(
    (locale) => localStorage.setItem("ade.ui.language.v1", locale),
    language,
  );
  await page.goto(`${origin}/?project=${projectId}`);
  const header = page.getByRole("region", {
    name: terminal.title,
    exact: true,
  });
  await header.getByRole("button", { name: text.more, exact: true }).click();
  await header.getByRole("button", { name: text.open, exact: true }).click();
  const form = header.getByRole("form", { name: text.form });
  await expect(form).toBeVisible();
  await page.evaluate(() => document.fonts.ready);
  return { form, header };
}

async function choose(form: Locator, field: string, option: string | RegExp) {
  await form.getByRole("combobox", { name: field, exact: true }).click();
  await form
    .getByRole("listbox", { name: field, exact: true })
    .getByRole("option", { name: option })
    .click();
}

async function expectClearOfFooter(target: Locator) {
  await expect(target).toBeInViewport({ ratio: 1 });
  await expect
    .poll(() =>
      target.evaluate((element) => {
        const panel = element.closest(".role-options-popover");
        const scroller = panel?.querySelector(".handover-columns");
        const footer = panel?.querySelector(".handover-actions");
        if (!panel || !scroller || !footer) return null;
        const targetBox = element.getBoundingClientRect();
        const scrollerBox = scroller.getBoundingClientRect();
        const footerBox = footer.getBoundingClientRect();
        const panelStyle = getComputedStyle(panel);
        const panelBottom =
          panel.getBoundingClientRect().bottom -
          Number.parseFloat(panelStyle.borderBottomWidth) -
          Number.parseFloat(panelStyle.paddingBottom);
        return {
          aboveFooter: targetBox.bottom <= footerBox.top,
          insideScroller:
            targetBox.top >= scrollerBox.top &&
            targetBox.bottom <= scrollerBox.bottom,
          scrollerAboveFooter: scrollerBox.bottom <= footerBox.top,
          footerInsideViewport: footerBox.bottom <= window.innerHeight,
          footerAtPanelEdge: Math.abs(footerBox.bottom - panelBottom) <= 1,
        };
      }),
    )
    .toEqual({
      aboveFooter: true,
      insideScroller: true,
      scrollerAboveFooter: true,
      footerInsideViewport: true,
      footerAtPanelEdge: true,
    });
}

for (const language of ["en", "ru"] as const) {
  const text = labels[language];

  test(`${language} phone replacement keeps its sheet and draft across a short viewport`, async ({
    page,
  }) => {
    const backend = await fixture(page);
    const width = 390;
    const { form, header } = await open(page, language, width);
    const sheet = header.getByRole("dialog", { name: text.form });
    const more = header.getByRole("button", { name: text.more, exact: true });
    const actions = form.locator(".handover-actions");
    const freshSession = form.getByRole("radio", { name: text.fresh });
    await freshSession.check();
    const noteField = form.getByRole("textbox", { name: text.note });
    await noteField.fill(note);
    // ADE-478: the sheet stands on the window's bottom edge, wherever its
    // button is, and its fields scroll only when it takes the whole height.
    const takesWindow = () =>
      sheet.evaluate((element) => {
        const { top, bottom } = element.getBoundingClientRect();
        const fields = element.querySelector(".handover-columns");
        if (!fields) return false;
        const whole = fields.scrollHeight <= fields.clientHeight;
        return (top < 9 || whole) && Math.abs(window.innerHeight - bottom) < 1;
      });
    await expect.poll(takesWindow).toBe(true);

    for (const height of [360, 844]) {
      await page.setViewportSize({ width, height });
      if (height === 360) await noteField.scrollIntoViewIfNeeded();
      await expect(sheet).toBeInViewport({ ratio: 1 });
      await expect.poll(takesWindow).toBe(true);
      await expectClearOfFooter(noteField);
      await expect(
        actions.getByRole("button", { name: text.replace, exact: true }),
      ).toBeInViewport({ ratio: 1 });
      await expect(
        actions.getByRole("button", { name: text.cancelReplace, exact: true }),
      ).toBeInViewport({ ratio: 1 });
    }

    const scrollBefore = await page.evaluate(() => window.scrollY);
    await page.evaluate(() => window.scrollBy(0, 128));
    await expect
      .poll(() => page.evaluate(() => window.scrollY))
      .toBeGreaterThan(scrollBefore);
    await expect.poll(takesWindow).toBe(true);
    await expect(sheet).toBeInViewport({ ratio: 1 });
    await expect(noteField).toHaveValue(note);
    await actions
      .getByRole("button", { name: text.cancelReplace, exact: true })
      .click();
    await expect(form).toHaveCount(0);
    await expect(more).toBeFocused();
    expect(backend.writes()).toEqual([]);
  });

  test(`${language} phone replacement stays above the keyboard while a note is typed`, async ({
    page,
  }, info) => {
    await fixture(page);
    const { form, header } = await open(page, language, 390);
    const sheet = header.getByRole("dialog", { name: text.form });
    await form.getByRole("radio", { name: text.fresh }).check();
    const noteField = form.getByRole("textbox", { name: text.note });
    await noteField.click();
    // A phone's keyboard shortens what is in view, not the layout.
    const keyboard = (height: number, offsetTop: number) =>
      page.evaluate(
        ({ height, offsetTop }) => {
          const viewport = window.visualViewport!;
          for (const [name, value] of Object.entries({ height, offsetTop }))
            Object.defineProperty(viewport, name, {
              configurable: true,
              get: () => value,
            });
          viewport.dispatchEvent(new Event("resize"));
        },
        { height, offsetTop },
      );
    for (const offsetTop of [0, 40]) {
      await keyboard(508, offsetTop);
      const top = (await sheet.boundingBox())!.y;
      expect(top).toBeGreaterThanOrEqual(offsetTop);
      for (const target of [
        form.getByRole("heading", { name: text.form }),
        noteField,
        form.getByRole("button", { name: text.replace, exact: true }),
        form.getByRole("button", { name: text.cancelReplace, exact: true }),
      ]) {
        await expect(target).toBeInViewport({ ratio: 1 });
        const box = (await target.boundingBox())!;
        expect(box.y).toBeGreaterThanOrEqual(offsetTop);
        expect(box.y + box.height).toBeLessThanOrEqual(offsetTop + 508);
      }
      await expectClearOfFooter(noteField);
    }
    await noteField.pressSequentially("Keep");
    await expect(noteField).toBeFocused();
    await shot(page, {
      path: info.outputPath(`ade-478-panel-keyboard-${language}-390.png`),
      animations: "disabled",
    });
    await keyboard(844, 0);
    await expect
      .poll(async () => {
        const box = (await sheet.boundingBox())!;
        return Math.abs(box.y + box.height - 844);
      })
      .toBeLessThan(1);
    await expect(noteField).toHaveValue("Keep");
  });

  test(
    `${language} phone replacement keeps the focused note in view after a late catalogue`,
    {
      annotation: [
        {
          type: "why-engines",
          description:
            "Chromium reproduced the clipping and WebKit drives the iPhone and desktop sheet.",
        },
        {
          type: "why-languages",
          description:
            "The translated account and note hints wrap to different heights.",
        },
      ],
    },
    async ({ context, page }) => {
      for (const scrollAway of [false, true]) {
        const phone = scrollAway ? await context.newPage() : page;
        let releaseCatalogue: (() => void) | undefined;
        const catalogueGate = new Promise<void>((resolve) => {
          releaseCatalogue = resolve;
        });
        const backend = await fixture(phone, { catalogueGate });
        const { form } = await open(phone, language, 390);
        await form.getByRole("radio", { name: text.fresh }).check();
        const noteField = form.getByRole("textbox", { name: text.note });
        await noteField.click();
        await expect.poll(backend.catalogueReads).toBeGreaterThan(0);
        await phone.evaluate(() => {
          const viewport = window.visualViewport!;
          Object.defineProperty(viewport, "height", {
            configurable: true,
            get: () => 508,
          });
          viewport.dispatchEvent(new Event("resize"));
        });
        await expectClearOfFooter(noteField);
        if (scrollAway) {
          const box = (await noteField.boundingBox())!;
          await phone.mouse.move(box.x + box.width / 2, box.y + box.height / 2);
          await phone.mouse.wheel(0, -2400);
          await expect(noteField).not.toBeInViewport();
        }

        releaseCatalogue!();
        await expect(form.locator(".model-catalog-footer")).toBeVisible();
        await expect(form.locator(".legacy-account-hint")).toBeVisible();
        await expect(
          form.getByRole("button", { name: text.replace, exact: true }),
        ).toBeEnabled();
        await expect(noteField).toBeFocused();
        if (scrollAway) {
          await expect(noteField).not.toBeInViewport();
        } else {
          await expectClearOfFooter(noteField);
          await noteField.pressSequentially("Keep");
          await expect(noteField).toHaveValue("Keep");
        }
      }
    },
  );

  test(`${language} desktop replacement keeps its scroll when the window changes`, async ({
    page,
  }) => {
    await fixture(page);
    const { form, header } = await open(page, language, 1440);
    const sheet = header.getByRole("dialog", { name: text.form });
    await form.getByRole("radio", { name: text.fresh }).check();
    await page.setViewportSize({ width: 1440, height: 420 });
    await form.getByRole("textbox", { name: text.note }).focus();
    // ADE-483: only a phone's keyboard brings the typed field back.
    const scrolled = await sheet
      .locator("[data-place-scroll]")
      .evaluate((fields) => {
        fields.scrollTop = 0;
        window.visualViewport!.dispatchEvent(new Event("resize"));
        return {
          room: fields.scrollHeight - fields.clientHeight,
          top: fields.scrollTop,
        };
      });
    expect(scrolled.room).toBeGreaterThan(0);
    expect(scrolled.top).toBe(0);
  });

  test(`${language} phone running replacement keeps confirmation actions reachable`, async ({
    page,
  }) => {
    const backend = await fixture(page);
    const { form, header } = await open(page, language, 390);
    await page.setViewportSize({ width: 390, height: 667 });
    const sheet = header.getByRole("dialog", { name: text.form });
    const more = header.getByRole("button", { name: text.more, exact: true });
    await more.evaluate((element) => {
      const anchor = element.getBoundingClientRect();
      window.scrollBy(
        0,
        anchor.top + anchor.height / 2 - window.innerHeight / 2,
      );
    });
    await backend.publishTerminal("running");
    await expect(header.locator(".role-tab-state")).toHaveAttribute(
      "data-state",
      "running",
    );
    const freshSession = form.getByRole("radio", { name: text.fresh });
    await freshSession.check();
    const noteField = form.getByRole("textbox", { name: text.note });
    await noteField.fill(note);
    const stopNow = form.getByRole("radio", { name: text.stopNow });
    await stopNow.check();
    const replace = form.getByRole("button", {
      name: text.replace,
      exact: true,
    });
    await replace.click();

    const confirmation = sheet.getByRole("group", { name: text.interrupt });
    const yes = confirmation.getByRole("button", { name: text.confirmReplace });
    const cancel = confirmation.getByRole("button", {
      name: text.cancelReplace,
      exact: true,
    });
    await expect(yes).toBeFocused();
    await expect(yes).toBeInViewport({ ratio: 1 });
    await expect(cancel).toBeInViewport({ ratio: 1 });
    await expect(sheet).toBeInViewport({ ratio: 1 });
    expect(
      await sheet.evaluate(
        (element) => element.scrollHeight - element.clientHeight,
      ),
    ).toBe(0);
    await yes.click({ trial: true });
    await cancel.click();
    await expect(confirmation).toHaveCount(0);
    await expect(replace).toBeEnabled();
    await expect(freshSession).toBeChecked();
    await expect(stopNow).toBeChecked();
    await expect(noteField).toHaveValue(note);
    expect(backend.writes()).toEqual([]);
  });

  for (const width of [390, 1440]) {
    test(`${language} replacement with a refused account keeps its actions in view at ${width}px`, async ({
      page,
    }, info) => {
      const backend = await fixture(page);
      const { form } = await open(page, language, width);
      await form.getByRole("radio", { name: text.fresh }).check();
      await backend.replaceProfile();
      const fault = form.getByRole("region", { name: text.changed });
      await expect(fault).toBeVisible();
      for (const height of width === 390 ? [844] : [900, 700]) {
        await page.setViewportSize({ width, height });
        for (const target of [
          fault.getByRole("button", { name: text.review }),
          form.getByRole("textbox", { name: text.note }),
        ]) {
          await target.scrollIntoViewIfNeeded();
          await expectClearOfFooter(target);
          for (const name of [text.replace, text.cancelReplace])
            await expect(
              form.getByRole("button", { name, exact: true }),
            ).toBeInViewport({ ratio: 1 });
        }
        await fault.scrollIntoViewIfNeeded();
        await shot(page, {
          path: info.outputPath(
            `ade-478-panel-refused-${language}-${width}x${height}.png`,
          ),
          animations: "disabled",
        });
      }
    });
  }

  for (const width of [390, 1024, 1200, 1440]) {
    test(`${language} profile review preserves the open draft at ${width}px`, async ({
      page,
    }, info) => {
      const proveStableScope = language === "en" && width === 1024;
      const literalDraft = width === 1200;
      const model = literalDraft ? unlistedModel : cataloguedModel;
      const backend = await fixture(page, {
        soleAccount: proveStableScope,
        holdConfirm: proveStableScope,
      });
      const { form, header } = await open(page, language, width);
      if (width > 390)
        await expect(page.locator("nav.rail .project-list")).toBeVisible();
      const accountField = form.getByRole("combobox", {
        name: text.account,
        exact: true,
      });
      await expect(accountField).toContainText(account.label);
      if (proveStableScope) {
        await accountField.click();
        await expect(
          form.getByRole("listbox", { name: text.account }).getByRole("option"),
        ).toHaveCount(1);
        await accountField.press("Escape");
      }
      await choose(form, text.model, text.other);
      const modelField = form.getByRole("textbox", { name: text.custom });
      await modelField.fill(model);
      const effortField = form.getByRole("combobox", {
        name: text.effort,
        exact: true,
      });
      if (literalDraft) {
        await effortField.click();
        const levels = form
          .getByRole("listbox", { name: text.effort })
          .getByRole("option");
        await expect(levels).toHaveText(
          language === "en"
            ? [
                "Default",
                "Low",
                "Medium",
                "High",
                "Extra high",
                "Maximum",
                "Ultra",
              ]
            : [
                "По умолчанию",
                "Низкое",
                "Среднее",
                "Высокое",
                "Очень высокое",
                "Максимальное",
                "Ultra",
              ],
        );
        await expect(levels.first()).toHaveAttribute("aria-selected", "true");
        for (const level of await levels.all())
          await expect(level).toBeEnabled();
        await effortField.press("Escape");
      } else await choose(form, text.effort, text.savedEffort);
      const freshSession = form.getByRole("radio", { name: text.fresh });
      await freshSession.check();
      const noteField = form.getByRole("textbox", { name: text.note });
      await noteField.fill(note);
      const agentNote = form.getByRole("checkbox", { name: text.agentNote });
      await expect(agentNote).toBeEnabled();
      await expect(agentNote).toBeChecked();
      await agentNote.uncheck();
      await expect(agentNote).toBeEnabled();
      await expect(agentNote).not.toBeChecked();

      const modelFieldButton = form.getByRole("combobox", {
        name: text.model,
        exact: true,
      });
      await expect(modelFieldButton).toHaveAttribute("aria-expanded", "false");
      if (!literalDraft)
        await expect(effortField).toHaveAttribute("aria-expanded", "false");
      await expect(form.getByRole("listbox")).toHaveCount(0);
      const readsBeforeReplacement = backend.catalogueReads();
      await backend.replaceProfile();
      const fault = form.getByRole("heading", { name: text.changed });
      await expect(fault).toBeVisible();
      expect(backend.catalogueReads()).toBeGreaterThan(readsBeforeReplacement);
      await expect(form.getByRole("listbox")).toHaveCount(0);
      await fault.scrollIntoViewIfNeeded();
      await shot(page, {
        path: info.outputPath(`profile-fault-${language}-${width}.png`),
        animations: "disabled",
      });

      const review = form.getByRole("button", { name: text.review });
      await review.focus();
      if (width === 390) {
        await expect(review).toBeFocused();
        await expectClearOfFooter(review);
        await expectClearOfFooter(
          form.getByRole("region", { name: text.changed }),
        );
      }
      await review.press("Enter");
      const register = form.getByRole("button", { name: text.register });
      const cancel = form.getByRole("button", { name: text.cancel });
      const impact = form.locator(".handover-profile-impact");
      await expect(impact.getByText(text.defaultImpact)).toBeVisible();
      await expect(
        impact.getByText(project.name, { exact: true }),
      ).toBeVisible();
      await expect(
        impact.getByText(terminal.title, { exact: true }),
      ).toBeVisible();
      await expect(fault).toBeFocused();
      const agentState = header.locator(".role-tab-state");
      if (proveStableScope) {
        await backend.publishTerminal("running");
        await expect(agentState).toHaveAttribute("data-state", "running");
        await expect(impact.getByText(text.defaultImpact)).toBeVisible();
        await expect(register).toBeEnabled();
        await expect(fault).toBeFocused();
      }
      expect(backend.operations()).toEqual(["account.profile.review"]);
      const popover = page.getByRole("dialog", { name: text.form });
      expect(
        await popover.evaluate(
          (element) => element.scrollWidth - element.clientWidth,
        ),
      ).toBeLessThanOrEqual(1);
      if (width === 390)
        expect(
          await form
            .locator(".handover-columns")
            .evaluate((element) => element.scrollWidth - element.clientWidth),
        ).toBeLessThanOrEqual(1);
      await shot(page, {
        path: info.outputPath(`profile-review-${language}-${width}.png`),
        animations: "disabled",
      });
      await cancel.focus();
      await expect(cancel).toBeInViewport();
      await cancel.press("Escape");
      await expect(register).toHaveCount(0);
      await expect(review).toBeFocused();
      await expect
        .poll(backend.operations)
        .toEqual(["account.profile.review", "account.profile.cancel"]);

      await review.press("Enter");
      await register.scrollIntoViewIfNeeded();
      await expect(register).toBeInViewport();
      if (width === 390) await expectClearOfFooter(register);
      if (width === 390)
        await shot(page, {
          path: info.outputPath(`profile-consent-${language}-${width}.png`),
          animations: "disabled",
        });
      await register.press("Enter");
      if (proveStableScope) {
        await expect.poll(backend.holdingConfirm).toBe(true);
        await expect(fault).toBeFocused();
        await backend.publishTerminal("waiting_input");
        await expect(agentState).toHaveAttribute("data-state", "waiting_input");
        await expect(form.getByText("Registering the folder…")).toBeVisible();
        await expect(fault).toBeFocused();
        await backend.answerConfirm();
      }
      const success = form.getByRole("heading", { name: text.success });
      await expect(success).toBeFocused();
      const select = form.getByRole("button", { name: text.select });
      await expect(select).toBeDisabled();
      if (proveStableScope) {
        await backend.publishTerminal("running");
        await expect(agentState).toHaveAttribute("data-state", "running");
        await expect(success).toBeFocused();
        await expect(select).toBeDisabled();
      }
      await backend.publishRegistration();
      await expect(select).toBeEnabled();
      if (width === 390) {
        await expectClearOfFooter(success);
        const registered = form.getByRole("region", { name: text.success });
        await expectClearOfFooter(registered.getByRole("status"));
        await expectClearOfFooter(select);
      }
      await expect(accountField).toContainText(account.label);
      if (proveStableScope) {
        await select.focus();
        await backend.publishTerminal("waiting_input");
        await expect(agentState).toHaveAttribute("data-state", "waiting_input");
        await expect(select).toBeFocused();
      }
      await shot(page, {
        path: info.outputPath(`profile-registered-${language}-${width}.png`),
        animations: "disabled",
      });
      await select.click();
      await expect(accountField).toBeFocused();
      await expect(accountField).toContainText(freshLabel);
      await expect(modelField).toHaveValue(model);
      if (literalDraft) {
        // The new profile needs sign-in. No effort was saved for this draft.
        await expect(effortField).toHaveCount(0);
      } else {
        await expect(effortField).toContainText(text.savedEffort);
        await effortField.click();
        const savedEffort = form
          .getByRole("listbox", { name: text.effort })
          .getByRole("option", { name: text.savedEffort });
        await expect(savedEffort).toHaveAttribute("aria-selected", "true");
        await expect(savedEffort).toHaveAttribute("aria-disabled", "true");
        await effortField.press("Escape");
      }
      await expect(noteField).toHaveValue(note);
      await expect(agentNote).toBeEnabled();
      await expect(agentNote).not.toBeChecked();
      await expect(freshSession).toBeChecked();
      await expect(
        form.getByRole("radio", { name: text.resume }),
      ).toBeDisabled();
      await expect(header.locator(".role-tab-account dd")).toHaveText(
        account.label,
      );
      await expect(header.locator(".role-tab-facts")).toContainText(
        originalModel,
      );
      await expect(page).toHaveURL(new RegExp(`project=${projectId}`));
      expect(backend.writes()).toEqual([
        "account.profile.review",
        "account.profile.cancel",
        "account.profile.review",
        "account.profile.confirm",
      ]);
    });
  }

  pairedTest(
    `${language} paired phone keeps the guidance in the draft and offers no review`,
    async ({ page, paired: { origin, protocols, backend } }, info) => {
      await page.addInitScript(() =>
        localStorage.setItem("ade.lan.device.v1", "synthetic-pairing-proof"),
      );
      const { form } = await open(page, language, 390, origin);
      const guidance = form.getByText(text.phone);
      await expect(guidance).toBeVisible();
      await expect(form.getByRole("button", { name: text.review })).toHaveCount(
        0,
      );
      await expect(
        form.getByRole("button", { name: text.register }),
      ).toHaveCount(0);
      await expect(form.getByRole("listbox")).toHaveCount(0);
      await guidance.scrollIntoViewIfNeeded();
      await expectClearOfFooter(guidance);
      await shot(page, {
        path: info.outputPath(`profile-phone-${language}-390.png`),
        animations: "disabled",
      });
      expect(protocols).toEqual(["ade-core.1", "ade-core.1"]);
      expect(backend.operations()).toEqual([]);
      expect(backend.writes()).toEqual([]);
    },
  );
}

test("an implicit default change discards a late review for the previous account", async ({
  page,
}) => {
  const backend = await fixture(page, {
    implicit: true,
    fault: "profile_changed",
    holdReview: true,
  });
  const { form } = await open(page, "en", 1024);
  await form.getByRole("button", { name: labels.en.review }).click();
  await expect.poll(backend.pendingReviews).toBe(1);
  await backend.changeDefault();
  await expect(
    form.getByRole("heading", { name: labels.en.changed }),
  ).toHaveCount(0);
  const modelButton = form.getByRole("combobox", {
    name: labels.en.model,
    exact: true,
  });
  await expect(modelButton).toContainText(originalModel);
  await modelButton.click();
  const menu = form.getByRole("listbox", { name: labels.en.model });
  // The other account's list lacks it, and the option says so (ADE-478).
  const savedModel = menu.getByRole("option", {
    name: new RegExp(`^${originalModel}`),
  });
  await expect(savedModel).toHaveAttribute("aria-selected", "true");
  await expect(savedModel).toHaveAttribute("aria-disabled", "true");
  await expect(savedModel).toHaveAccessibleName(
    `${originalModel} Missing from this account’s model list. Choose another model or account.`,
  );
  await expect(
    menu.getByRole("option", {
      name: `Default · ${alternateModel}`,
      exact: true,
    }),
  ).toBeEnabled();
  await expect(
    menu.getByRole("option", { name: alternateModel, exact: true }),
  ).toBeEnabled();
  await modelButton.press("Escape");
  await backend.answerReview();
  await expect
    .poll(backend.operations)
    .toEqual(["account.profile.review", "account.profile.cancel"]);
  await expect(
    form.getByRole("button", { name: labels.en.register }),
  ).toHaveCount(0);
  await expect(
    form.getByRole("button", { name: labels.en.select }),
  ).toHaveCount(0);
});

test("a new terminal generation cancels an open profile review", async ({
  page,
}) => {
  const backend = await fixture(page, { fault: "profile_changed" });
  const { form, header } = await open(page, "en", 1024);
  await form.getByRole("button", { name: labels.en.review }).click();
  const register = form.getByRole("button", { name: labels.en.register });
  await expect(register).toBeEnabled();
  await backend.publishTerminal("running", terminal.generation + 1);
  await expect(header.locator(".role-tab-state")).toHaveAttribute(
    "data-state",
    "running",
  );
  await expect(register).toHaveCount(0);
  await expect
    .poll(backend.operations)
    .toEqual(["account.profile.review", "account.profile.cancel"]);
});

test("a successful reply for a previous choice cannot select or reopen it", async ({
  page,
}) => {
  const backend = await fixture(page, {
    fault: "profile_changed",
    holdConfirm: true,
  });
  const { form } = await open(page, "en", 1024);
  await form.getByRole("button", { name: labels.en.review }).click();
  await form.getByRole("button", { name: labels.en.register }).click();
  await expect.poll(backend.holdingConfirm).toBe(true);
  await choose(form, "Account", alternateLabel);
  await backend.answerConfirm();
  await backend.publishRegistration();
  await expect(
    form.getByRole("combobox", { name: "Account", exact: true }),
  ).toContainText(alternateLabel);
  await expect(
    form.getByRole("heading", { name: labels.en.success }),
  ).toHaveCount(0);
  await expect(
    form.getByRole("button", { name: labels.en.select }),
  ).toHaveCount(0);
  expect(backend.operations()).toEqual([
    "account.profile.review",
    "account.profile.confirm",
  ]);
});

for (const error of ["conflict", "timeout"] as const) {
  test(`a confirmation ending in ${error} cannot replay`, async ({ page }) => {
    const backend = await fixture(page, {
      fault: "profile_changed",
      confirmError: error,
    });
    const { form } = await open(page, "en", 1024);
    await form.getByRole("button", { name: labels.en.review }).click();
    await form.getByRole("button", { name: labels.en.register }).click();
    await expect(
      form.getByText(
        error === "conflict"
          ? /Review the profile again/
          : /Could not confirm the result/,
      ),
    ).toBeVisible();
    await expect(
      form.getByRole("button", { name: labels.en.register }),
    ).toHaveCount(0);
    await expect(
      form.getByRole("button", { name: labels.en.review }),
    ).toHaveCount(error === "conflict" ? 1 : 0);
    expect(backend.operations()).toEqual([
      "account.profile.review",
      "account.profile.confirm",
    ]);
  });
}

for (const [fault, heading] of [
  ["profile_missing", "Profile folder is missing"],
  ["profile_not_directory", "Profile path is not a folder"],
  ["profile_unreadable", "Access to the profile folder is denied"],
  ["unsupported", "Model discovery is unavailable for this account"],
  ["auth_required", "Account sign-in required"],
  ["access_denied", "Model list access denied"],
  ["profile_changed", "Profile folder changed"],
] as const) {
  test(`${fault} gives closed-menu guidance without owner operations on an incompatible build`, async ({
    page,
  }) => {
    const backend = await fixture(page, { fault, compatible: false });
    const { form } = await open(page, "en", 1024);
    await expect(
      form.getByRole("heading", { name: heading, exact: true }),
    ).toBeVisible();
    if (fault === "profile_changed")
      await expect(
        form.getByText(/Update adehq and its desktop core/),
      ).toBeVisible();
    await expect(form.getByRole("listbox")).toHaveCount(0);
    await expect(
      form.getByRole("button", { name: labels.en.review }),
    ).toHaveCount(0);
    expect(backend.writes()).toEqual([]);
  });
}

const qwenGuidance = {
  en: {
    alternative:
      "Try another account or restore the original profile folder on the computer.",
    restore:
      "Restore the original profile folder on the computer where the account is registered.",
    savedEffort: "High",
    defaultEffort: "Default",
    configured: "From Qwen Code settings",
  },
  ru: {
    alternative:
      "Попробуйте другой аккаунт или восстановите исходную папку профиля на компьютере.",
    restore:
      "Восстановите исходную папку профиля на компьютере, где зарегистрирован аккаунт.",
    savedEffort: "Высокое",
    defaultEffort: "По умолчанию",
    configured: "Из настроек Qwen Code",
  },
};

test("model Details opens the source while the model list stays open", async ({
  page,
}) => {
  await fixture(page, { client: "qwen_code" });
  const { form } = await open(page, "ru", 1200);
  const name = labels.ru.model;
  const model = form.getByRole("combobox", { name, exact: true });
  const list = form.getByRole("listbox", { name, exact: true });
  const search = form.getByRole("combobox", {
    name: "Название или версия",
    exact: true,
  });
  const details = form.locator(".model-catalog-details");
  const summary = details.locator("summary").filter({ hasText: /^Подробнее$/ });
  const source = details.getByText(qwenGuidance.ru.configured, { exact: true });

  await expect(summary).toBeVisible();
  await model.press("Enter");
  await expect(search).toBeFocused();
  await expect(list).toBeVisible();
  await expect(
    list.getByRole("option", { name: originalModel, exact: true }),
  ).toBeEnabled();
  await expect(source).toBeHidden();

  await summary.click();
  await expect(list).toBeVisible();
  await expect(source).toBeVisible();
});

async function expectQwenGuidance(
  page: Page,
  backend: ReturnType<typeof fixtureCore>,
  language: keyof typeof labels,
  widths: readonly [number, ...number[]],
  soleAccount: boolean,
  outputPath: (name: string) => string,
  origin?: string,
) {
  const text = labels[language];
  const localized = qwenGuidance[language];
  const scenario = soleAccount ? "restore" : "alternative";
  const device = origin ? "paired" : "desktop";
  const { form, header } = await open(page, language, widths[0], origin);
  const accountField = form.getByRole("combobox", {
    name: text.account,
    exact: true,
  });
  await expect(accountField).toContainText("Original Qwen");
  const modelField = form.getByRole("combobox", {
    name: text.model,
    exact: true,
  });
  const effortField = form.getByRole("combobox", {
    name: text.effort,
    exact: true,
  });
  const details = form.locator(".model-catalog-details");
  const summary = details.locator("summary");
  const expectConfiguredSource = async () => {
    await expect(details).toHaveJSProperty("open", false);
    await summary.click();
    await expect(
      details.getByText(localized.configured, { exact: true }),
    ).toBeVisible();
    await summary.click();
    await expect(details).toHaveJSProperty("open", false);
  };
  await expectConfiguredSource();
  await expect(modelField).toContainText(originalModel);
  await expect(effortField).toHaveText(localized.savedEffort);
  const session = form.getByRole("radio", { name: text.fresh });
  await session.check();
  const noteField = form.getByRole("textbox", { name: text.note });
  await noteField.fill(note);
  await expect(form.getByRole("listbox")).toHaveCount(0);

  const reads = backend.catalogueReads();
  await backend.replaceProfile();
  const fault = form.getByRole("region", { name: text.changed });
  const guidance = fault.getByRole("status");
  await expect(guidance).toHaveText(localized[scenario]);
  await expect(form.getByRole("listbox")).toHaveCount(0);
  for (const action of [text.review, text.cancel, text.register, text.select]) {
    await expect(
      fault.getByRole("button", { name: action, exact: true }),
    ).toHaveCount(0);
  }
  await expect(accountField).toContainText("Original Qwen");
  await expect(modelField).toContainText(originalModel);
  await expect(effortField).toHaveText(localized.savedEffort);
  await expect(session).toBeChecked();
  await expect(noteField).toHaveValue(note);

  await effortField.click();
  const effortMenu = form.getByRole("listbox", { name: text.effort });
  const savedEffort = effortMenu.getByRole("option", {
    name: localized.savedEffort,
    exact: true,
  });
  await expect(effortMenu.getByRole("option")).toHaveCount(2);
  await expect(
    effortMenu.getByRole("option", {
      name: localized.defaultEffort,
      exact: true,
    }),
  ).toBeEnabled();
  await expect(savedEffort).toHaveAttribute("aria-selected", "true");
  await expect(savedEffort).toHaveAttribute("aria-disabled", "true");
  await effortField.press("Escape");
  await expect(effortField).toBeFocused();
  await expect(form.getByRole("listbox")).toHaveCount(0);
  expect(backend.catalogueReads()).toBe(reads + 1);

  await choose(form, text.model, text.other);
  const model = form.getByRole("textbox", { name: text.custom });
  await expect(model).toBeFocused();
  await model.fill(unlistedModel);
  await expect(model).toHaveValue(unlistedModel);
  await expect(effortField).toHaveCount(0);
  await expect(session).toBeChecked();
  await expect(noteField).toHaveValue(note);
  await expect.poll(backend.catalogueReads).toBe(reads + 2);

  for (const width of widths) {
    if (width !== widths[0]) await page.setViewportSize({ width, height: 900 });
    if (width > 390)
      await expect(page.locator("nav.rail .project-list")).toBeVisible();
    await guidance.scrollIntoViewIfNeeded();
    if (device === "paired") await expectClearOfFooter(guidance);
    await expect(guidance).toBeInViewport({ ratio: 1 });
    expect(
      await fault.evaluate(
        (element) => element.scrollWidth - element.clientWidth,
      ),
    ).toBeLessThanOrEqual(1);
    await shot(page, {
      path: outputPath(
        `profile-qwen-${device}-${scenario}-${language}-${width}.png`,
      ),
      animations: "disabled",
    });
  }
  expect(backend.catalogueReads()).toBe(reads + 2);

  if (!soleAccount) {
    await choose(form, text.account, "Other Qwen");
    await expect(accountField).toContainText("Other Qwen");
    await expect(fault).toHaveCount(0);
    await expectConfiguredSource();
    expect(backend.catalogueReads()).toBe(reads + 3);
    await expect(model).toHaveValue(unlistedModel);
    await effortField.click();
    const levels = form
      .getByRole("listbox", { name: text.effort })
      .getByRole("option");
    await expect(levels).toHaveText(
      language === "en"
        ? [
            localized.defaultEffort,
            "Low",
            "Medium",
            "High",
            "Extra high",
            "Maximum",
          ]
        : [
            localized.defaultEffort,
            "Низкое",
            "Среднее",
            "Высокое",
            "Очень высокое",
            "Максимальное",
          ],
    );
    await expect(levels.first()).toHaveAttribute("aria-selected", "true");
    for (const level of await levels.all()) await expect(level).toBeEnabled();
    await effortField.press("Escape");
    await expect(session).toBeChecked();
    await expect(noteField).toHaveValue(note);
  }
  await expect(header.locator(".role-tab-account dd")).toHaveText(
    "Original Qwen",
  );
  await expect(header.locator(".role-tab-facts")).toContainText(originalModel);
  await expect(page).toHaveURL(new RegExp(`project=${projectId}`));
  expect(backend.operations()).toEqual([]);
  expect(backend.writes()).toEqual([]);
}

test("two changed Qwen folders offer restoration after switching accounts in the draft", async ({
  page,
}) => {
  const backend = await fixture(page, {
    client: "qwen_code",
    bothQwenProfilesChanged: true,
  });
  const text = labels.en;
  const { form, header } = await open(page, "en", 1024);
  const accountField = form.getByRole("combobox", {
    name: text.account,
    exact: true,
  });
  const fault = form.getByRole("region", { name: text.changed });
  const guidance = fault.getByRole("status");
  const submit = form.getByRole("button", { name: text.replace, exact: true });
  await expect(accountField).toContainText("Original Qwen");
  await expect(guidance).toHaveText(qwenGuidance.en.alternative);
  await expect(submit).toBeDisabled();
  await expect(submit).toHaveAccessibleDescription(text.changed);
  await expect(fault.getByRole("button")).toHaveCount(0);
  expect(backend.catalogueTargets()).toEqual([accountId]);

  await choose(form, text.model, text.other);
  const model = form.getByRole("textbox", { name: text.custom });
  await model.fill(unlistedModel);
  const session = form.getByRole("radio", { name: text.fresh });
  await session.check();
  const noteField = form.getByRole("textbox", { name: text.note });
  await noteField.fill(note);
  await expect.poll(backend.catalogueTargets).toEqual([accountId, accountId]);

  await choose(form, text.account, "Other Qwen");
  await expect(accountField).toContainText("Other Qwen");
  await expect(guidance).toHaveText(qwenGuidance.en.alternative);
  await expect(submit).toBeDisabled();
  await expect(submit).toHaveAccessibleDescription(text.changed);
  await expect(fault.getByRole("button")).toHaveCount(0);
  await expect(form.getByRole("listbox")).toHaveCount(0);
  await expect(model).toHaveValue(unlistedModel);
  await expect(form.getByRole("combobox", { name: text.effort })).toHaveCount(
    0,
  );
  await expect(session).toBeChecked();
  await expect(noteField).toHaveValue(note);
  await expect(header.locator(".role-tab-account dd")).toHaveText(
    "Original Qwen",
  );
  await expect(header.locator(".role-tab-facts")).toContainText(originalModel);
  await expect(page).toHaveURL(new RegExp(`project=${projectId}`));
  expect(backend.catalogueTargets()).toEqual([
    accountId,
    accountId,
    alternateId,
  ]);
  expect(backend.operations()).toEqual([]);
  expect(backend.writes()).toEqual([]);
});

for (const soleAccount of [false, true]) {
  const scenario = soleAccount
    ? "restore the original folder"
    : "choose another account";
  pairedTest.describe(`Qwen profile guidance to ${scenario}`, () => {
    pairedTest.use({
      pairedOptions: { client: "qwen_code", soleAccount, fault: undefined },
    });
    for (const language of ["en", "ru"] as const) {
      pairedTest(
        `${language} desktop keeps the draft with Qwen profile guidance to ${scenario}`,
        async ({ page }, info) => {
          const backend = await fixture(page, {
            client: "qwen_code",
            soleAccount,
          });
          await expectQwenGuidance(
            page,
            backend,
            language,
            [1024, 1200, 1440],
            soleAccount,
            (name) => info.outputPath(name),
          );
        },
      );

      pairedTest(
        `${language} paired phone keeps the draft with Qwen profile guidance to ${scenario}`,
        async ({ page, paired: { origin, protocols, backend } }, info) => {
          await page.addInitScript(() =>
            localStorage.setItem(
              "ade.lan.device.v1",
              "synthetic-pairing-proof",
            ),
          );
          await expectQwenGuidance(
            page,
            backend,
            language,
            [390],
            soleAccount,
            (name) => info.outputPath(name),
            origin,
          );
          expect(protocols).toEqual(["ade-core.1", "ade-core.1"]);
        },
      );
    }
  });
}
