// ADE-114 (S5a-2): «Новый проект» on a stand-in core that offers
// `create_project` (projects.md, the answers of core-ipc's projects
// examples). The page stands in for the Tauri bridge; the core below plans
// from the wizard's answers, runs the five steps with events, and can fail a
// step once, change the plan once, hold the creation at its register step,
// cancel, dismiss and restore a registration. A team project at 320, 390 and
// 1440 px, then at 1440 px: a failed start with «Выбрать аккаунт» and the
// re-approved plan, a retry that ends done, a cancel that lists the folder
// left, `plan_changed` with the new plan, `registered_before` with «Открыть
// проект», the single agent, and keyboard-only use.
import {
  expect,
  test,
  type Locator,
  type Page,
  type TestInfo,
} from "@playwright/test";
import { addCoreBridge, shot, type FixtureBuild } from "./support/core-build";
import type {
  Common_Account,
  Common_AdapterRole,
  Common_Project,
  Common_ProjectCreateDraftArgs,
  Common_ProjectCreatePlan,
  Common_ProjectCreation,
  Common_Terminal,
} from "../src/ipc/wire.generated";

const at = "2026-12-11T09:00:00.000Z";
const epoch = "01a254bc-f780-7000-8000-5eed00000000";
const work = "01a254c3-1000-7003-8003-5eed00000a01";
const spare = "01a254c3-1000-7004-8004-5eed00000a02";

const account: Common_Account = {
  id: work,
  client: "claude_code",
  label: "Рабочий",
  kind: "subscription",
  overage: "none",
  limit_ceiling_percent: 90,
  home: {
    path: "/accounts/work",
    canonical_path: "/accounts/work",
    location: "ade",
    origin: "created",
    state: "ok",
  },
  is_default: true,
  sign_in: {
    state: "signed_in",
    source: "vendor_status",
    method: "claude.ai",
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

const legacy: Common_Project = {
  id: "01a254bc-f780-7001-8001-5eed00000001",
  key: "legacy",
  name: "Legacy",
  path: "/home/owner/project/legacy",
  canonical_path: "/home/owner/project/legacy",
  common_dir: "/home/owner/project/legacy/.git",
  default_branch: "main",
  state: "ok",
  summary: {
    worktrees: {
      total: 1,
      sibling: 0,
      external: 0,
      missing: 0,
      possible_survivors: 0,
    },
    terminals: { running: 0 },
  },
  added_at: at,
  agent_mode: "single",
};

interface Scenario {
  /** The first start fails: the account signed out (projects.md 7.3). */
  failStart?: boolean;
  /** The first register step fails: Git is unavailable (projects.md 7.2). */
  failRegister?: boolean;
  /** The first «Да» meets a folder that appeared empty (projects.md 6). */
  planChanged?: boolean;
  /** The creation waits at its register step until the test releases it. */
  hold?: boolean;
}

type Setup = FixtureBuild & {
  at: string;
  epoch: string;
  accounts: Common_Account[];
  legacy: Common_Project;
  scenario: Scenario;
};

interface Request {
  op: string;
  op_id?: string;
  args: Record<string, unknown>;
}

/** Runs in the page before its scripts: the desktop bridge and a core behind it. */
function coreBridge(setup: Setup) {
  const { at, epoch, accounts, legacy, scenario, build, desktop } = setup;
  const root = "/home/owner/project";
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
      schema_version: 7,
      path: "/state/ade.sqlite3",
      last_backup: null,
      last_backup_missing: false,
    },
    environment: { source: "inherited", warning: null, read_at: at },
    git: { available: true, version: null },
    projects_root: root,
  };
  const projects: Common_Project[] = [];
  const creations = new Map<string, Common_ProjectCreation>();
  const plans = new Map<string, Common_ProjectCreatePlan>();
  const roles: Common_AdapterRole[] = [];
  const terminals: Common_Terminal[] = [];
  const outcomes = new Map<string, { ok: boolean; body: object } | null>();
  const requests: Request[] = [];
  let found: "none" | "empty_dir" = "none";
  let failStart = Boolean(scenario.failStart);
  let failRegister = Boolean(scenario.failRegister);
  let planChanged = Boolean(scenario.planChanged);
  let hold = Boolean(scenario.hold);
  let release: (() => void) | null = null;
  let tick = 0;
  let serial = 0;
  const stamp = () => new Date(Date.parse(at) + ++tick * 1000).toISOString();
  const id = (part: string) =>
    `01a254c3-1000-7${part}-8${part}-${String(++serial).padStart(12, "0")}`;
  const clone = <T>(value: T): T => JSON.parse(JSON.stringify(value)) as T;
  const pause = (ms: number) => new Promise((done) => setTimeout(done, ms));

  const callbacks = new Map<number, (message: unknown) => void>();
  let channel: ((message: unknown) => void) | undefined;
  let index = 0;
  let ev = 1;
  const encoder = new TextEncoder();
  const decoder = new TextDecoder();
  const send = (frame: object) => {
    const payload = encoder.encode(JSON.stringify(frame));
    const message = new Uint8Array(payload.length + 1);
    message.set(payload, 1);
    channel?.({ index: index++, message });
  };
  const emit = (name: string, data: object) =>
    send({ t: "evt", sub: 1, ev: ++ev, name, data: clone(data) });
  const answer = (frameId: number, outcome: { ok: boolean; body: object }) =>
    send(
      outcome.ok
        ? { t: "res", id: frameId, ev, ok: true, result: outcome.body }
        : { t: "res", id: frameId, ev, ok: false, error: outcome.body },
    );
  const refusal = (code: string, details: object = {}) => ({
    ok: false,
    body: { code, message: code, retryable: false, admitted: false, details },
  });

  const hash = (plan: Common_ProjectCreatePlan) => {
    const { problems: _problems, ...rest } = plan;
    const text = JSON.stringify(rest);
    let value = 2166136261;
    for (let position = 0; position < text.length; position++) {
      value ^= text.charCodeAt(position);
      value = Math.imul(value, 16777619) >>> 0;
    }
    return value.toString(16).padStart(8, "0").repeat(8);
  };

  function planFor(
    args: Common_ProjectCreateDraftArgs,
    done: ReadonlySet<string> = new Set(),
  ): Common_ProjectCreatePlan {
    const kind = args.code.kind;
    const target =
      args.code.kind === "new"
        ? `${root}/${args.key}`
        : args.code.path.replace(/\/+$/, "");
    const planRoles = args.roles.map((role) => ({
      key: role.key,
      title: role.title,
      client: role.client,
      ...(role.model ? { model: role.model } : {}),
      account_id:
        role.account_id ??
        (role.start === "now"
          ? (accounts.find(
              (item) => item.client === role.client && item.is_default,
            )?.id ?? null)
          : null),
      start: role.start,
    }));
    const writes: Common_ProjectCreatePlan["writes"] = [];
    const write = (
      step: Common_ProjectCreatePlan["writes"][number]["step"],
      what: Common_ProjectCreatePlan["writes"][number]["what"],
      extra: object,
    ) =>
      writes.push({
        step,
        what,
        state: done.has(step) ? "done" : "pending",
        ...extra,
      });
    if (kind === "new") {
      write("folder", "dir", { path: target });
      write("repository", "git_init", { path: target });
      write("repository", "commit", {
        message: "Initial commit\n\nADE-Create: <creation id>",
      });
    }
    write("register", "register", { path: target });
    for (const role of planRoles) write("roles", "role", { key: role.key });
    for (const role of planRoles)
      if (role.start === "now") write("start", "start", { key: role.key });
    const problems: Common_ProjectCreatePlan["problems"] = [];
    if (!/^[a-z0-9]+(-[a-z0-9]+)*$/.test(args.key))
      problems.push({
        code: "invalid_argument",
        pointer: "/key",
        details: { reason: "trailing_hyphen" },
      });
    const taken = projects.find((project) => project.key === args.key);
    if (taken && done.size === 0)
      problems.push({
        code: "project_key_taken",
        pointer: "/key",
        details: { project_id: taken.id },
      });
    if (kind === "folder" && target === legacy.path)
      problems.push({
        code: "registered_before",
        details: { project_id: legacy.id, outcome: "restore" },
      });
    for (const [position, role] of planRoles.entries())
      if (role.start === "now" && !role.account_id)
        problems.push({
          code: "no_account",
          pointer: `/roles/${position}/account_id`,
          details: { client: role.client },
        });
    return {
      root: { display: root, canonical: root },
      target: { display: target, canonical: target },
      root_missing: false,
      kind,
      found: kind === "new" ? found : "repository",
      branch: "main",
      ...(kind === "new"
        ? { identity: { name: "ADE", email: "ade@example.invalid" } }
        : {
            repository: {
              top_level: target,
              top_level_file_id: "64769:1048577",
              common_dir: `${target}/.git`,
              common_dir_file_id: "64769:1048600",
              head: "9a9b4723066d43c690ea876f07f52ab2325f32c0",
            },
          }),
      key: args.key,
      name: args.name,
      agent_mode: args.agent_mode,
      roles: planRoles,
      writes,
      problems,
    };
  }

  /** The continue's plan: the stored one, its done steps marked (projects.md 7.2). */
  function continuePlan(creation: Common_ProjectCreation, choose?: object) {
    const stored = plans.get(creation.id)!;
    const done = new Set(
      creation.steps
        .filter((step) => step.state === "done")
        .map((step) => step.step),
    );
    const chosen = choose as { key: string; account_id: string } | undefined;
    const plan: Common_ProjectCreatePlan = {
      ...stored,
      found: "own_leftover",
      roles: stored.roles.map((role) =>
        chosen && role.key === chosen.key
          ? { ...role, account_id: chosen.account_id }
          : role,
      ),
      writes: stored.writes.map((write) => ({
        ...write,
        state: done.has(write.step) ? "done" : "pending",
      })),
      problems: [],
    };
    return plan;
  }

  function update(creation: Common_ProjectCreation) {
    creation.updated_at = stamp();
    emit("project.creation.updated", { creation });
  }

  function fail(
    creation: Common_ProjectCreation,
    step: Common_ProjectCreation["steps"][number]["step"],
    error: { code: string; message: string; details: object },
    next: NonNullable<Common_ProjectCreation["failure"]>["next"],
  ) {
    const failed = creation.steps.find((item) => item.step === step);
    if (failed) failed.state = "failed";
    const full = {
      code: error.code,
      message: error.message,
      retryable: false,
      admitted: true,
      details: { ...error.details, creation_id: creation.id, step },
    };
    creation.state = "failed";
    creation.failure = { step, error: full, next };
    update(creation);
    return { ok: false, body: full };
  }

  function registerProject(
    creation: Common_ProjectCreation,
    plan: Common_ProjectCreatePlan,
  ) {
    const project: Common_Project = {
      id: id("002"),
      key: plan.key,
      name: plan.name,
      path: plan.target.display,
      canonical_path: plan.target.canonical,
      common_dir: `${plan.target.canonical}/.git`,
      default_branch: "main",
      state: "ok",
      summary: {
        worktrees: {
          total: 1,
          sibling: 0,
          external: 0,
          missing: 0,
          possible_survivors: 0,
        },
        terminals: { running: 0 },
      },
      added_at: stamp(),
      agent_mode: plan.agent_mode,
      creation: { id: creation.id, state: "running", step: "register" },
    };
    projects.push(project);
    creation.project_id = project.id;
    emit("project.added", { project });
  }

  function writeRoles(
    creation: Common_ProjectCreation,
    plan: Common_ProjectCreatePlan,
  ) {
    for (const role of plan.roles)
      roles.push({
        id: id("005"),
        project_id: creation.project_id ?? "",
        key: role.key,
        title: role.title,
        client: role.client,
        model: role.model ?? null,
        effort: null,
        worktree_id: null,
        terminal_id: null,
        session: null,
        history: [],
        state: "never_started",
        created_at: stamp(),
        updated_at: stamp(),
        removed_at: null,
      });
  }

  function startRole(
    creation: Common_ProjectCreation,
    plan: Common_ProjectCreatePlan,
    key: string,
  ) {
    const role = roles.find(
      (item) => item.project_id === creation.project_id && item.key === key,
    );
    const project = projects.find((item) => item.id === creation.project_id);
    const planned = plan.roles.find((item) => item.key === key);
    if (!role || !project || !planned) return;
    const terminal: Common_Terminal = {
      id: id("006"),
      project_id: project.id,
      worktree_id: null,
      cwd: project.path,
      shell: { program: "/usr/bin/claude", args: [] },
      title: role.title,
      title_user: role.title,
      title_program: null,
      size: { cols: 80, rows: 24 },
      state: "running",
      generation: 1,
      process: { pid: 4242, started: at, boot: "fixture" },
      exit: null,
      survivors: "none",
      output_epoch: epoch,
      seq_head: 0,
      attached: 0,
      position: terminals.length,
      created_at: stamp(),
      accounts: planned.account_id
        ? [
            {
              client: role.client,
              account_id: planned.account_id,
              resolved_by: "explicit",
            },
          ]
        : [],
      agent: {
        role_id: role.id,
        client: role.client,
        session_mode: "new",
        model: role.model,
        effort: null,
        state: "running",
        state_since: at,
        session: {
          client: role.client,
          id: "7d1908e8-0f34-4ec7-9435-f6c3e4ccb37a",
          bound_by: "launch",
          verification: "verified",
          resumable: false,
        },
        last_error: null,
        idle_confirmed_at: null,
        limit: null,
        usage: {
          input_tokens: 0,
          output_tokens: 0,
          cache_read_tokens: 0,
          cache_write_tokens: 0,
          reasoning_tokens: null,
        },
        notes: [],
      },
    } as Common_Terminal;
    terminals.push(terminal);
    role.terminal_id = terminal.id;
    role.state = "running";
    project.summary.terminals.running += 1;
    emit("terminal.added", { terminal });
    emit("project.updated", { project });
  }

  async function run(
    creation: Common_ProjectCreation,
    plan: Common_ProjectCreatePlan,
  ) {
    creation.state = "running";
    creation.failure = null;
    update(creation);
    for (const step of creation.steps) {
      if (step.state === "done" || step.state === "skipped") continue;
      step.state = "running";
      update(creation);
      if (step.step === "register" && hold) {
        hold = false;
        await new Promise<void>((done) => (release = done));
      }
      await pause(60);
      if (step.step === "register") {
        if (failRegister) {
          failRegister = false;
          return fail(
            creation,
            "register",
            {
              code: "unavailable",
              message: "Git is not available",
              details: { dependency: "git" },
            },
            ["retry"],
          );
        }
        registerProject(creation, plan);
      }
      if (step.step === "roles") {
        writeRoles(creation, plan);
        for (const item of step.items ?? []) item.state = "done";
      }
      if (step.step === "start") {
        for (const item of step.items ?? []) {
          if (item.state === "started") continue;
          if (failStart) {
            failStart = false;
            item.state = "failed";
            const error = {
              code: "account_unusable",
              message: "The account is signed out",
              details: { reason: "signed_out" },
            };
            item.error = { ...error, retryable: false, admitted: false };
            return fail(creation, "start", error, [
              "choose_account",
              "sign_in",
              "retry",
            ]);
          }
          item.state = "started";
          item.error = undefined;
          startRole(creation, plan, item.key);
        }
      }
      step.state = "done";
      update(creation);
    }
    creation.state = "done";
    update(creation);
    const project = projects.find((item) => item.id === creation.project_id);
    if (project) {
      delete project.creation;
      emit("project.updated", { project });
    }
    return { ok: true, body: { creation: clone(creation), project } };
  }

  async function perform(frame: { op: string; op_id?: string; args: object }) {
    const args = frame.args as Record<string, unknown>;
    switch (frame.op) {
      case "project.create": {
        if ("continue" in args) {
          const creation = creations.get(String(args.continue));
          if (!creation) return refusal("not_found");
          const plan = continuePlan(creation);
          if (hash(plan) !== args.plan_hash)
            return refusal("plan_changed", { plan, plan_hash: hash(plan) });
          creation.op_id = frame.op_id ?? creation.op_id;
          return run(creation, plans.get(creation.id)!);
        }
        const draft = args.args as Common_ProjectCreateDraftArgs;
        if (planChanged) {
          planChanged = false;
          found = "empty_dir";
          const plan = planFor(draft);
          return refusal("plan_changed", { plan, plan_hash: hash(plan) });
        }
        const plan = planFor(draft);
        const [problem] = plan.problems;
        if (problem)
          return refusal(problem.code, {
            ...problem.details,
            plan,
            plan_hash: hash(plan),
          });
        if (hash(plan) !== args.plan_hash)
          return refusal("plan_changed", { plan, plan_hash: hash(plan) });
        const creationId = frame.op_id ?? id("011");
        const folder = plan.kind === "folder" ? "skipped" : "pending";
        const creation: Common_ProjectCreation = {
          id: creationId,
          op_id: creationId,
          name: plan.name,
          key: plan.key,
          kind: plan.kind,
          path: plan.target.display,
          agent_mode: plan.agent_mode,
          plan_hash: hash(plan),
          state: "running",
          steps: [
            { step: "folder", state: folder },
            { step: "repository", state: folder },
            { step: "register", state: "pending" },
            {
              step: "roles",
              state: "pending",
              items: plan.roles.map((role) => ({
                key: role.key,
                state: "pending",
              })),
            },
            {
              step: "start",
              state: "pending",
              items: plan.roles
                .filter((role) => role.start === "now")
                .map((role) => ({ key: role.key, state: "pending" })),
            },
          ],
          project_id: null,
          failure: null,
          left: [],
          created_at: stamp(),
          updated_at: stamp(),
        };
        creations.set(creationId, creation);
        plans.set(creationId, plan);
        emit("project.creation.added", { creation });
        return run(creation, plan);
      }
      case "project.create_choose_account": {
        const creation = creations.get(String(args.creation_id));
        if (!creation) return refusal("not_found");
        const choose = { key: args.key, account_id: args.account_id };
        const plan = continuePlan(creation, choose);
        if (hash(plan) !== args.plan_hash)
          return refusal("plan_changed", { plan, plan_hash: hash(plan) });
        const stored = plans.get(creation.id)!;
        plans.set(creation.id, { ...stored, roles: plan.roles });
        creation.op_id = frame.op_id ?? creation.op_id;
        return run(creation, plans.get(creation.id)!);
      }
      case "project.create_cancel": {
        const creation = creations.get(String(args.creation_id));
        if (!creation) return refusal("not_found");
        if (creation.project_id) {
          const at = projects.findIndex(
            (item) => item.id === creation.project_id,
          );
          if (at >= 0) projects.splice(at, 1);
          emit("project.removed", { project_id: creation.project_id });
        }
        creation.state = "cancelled";
        creation.failure = null;
        creation.left = creation.kind === "new" ? [creation.path] : [];
        update(creation);
        return { ok: true, body: { creation: clone(creation) } };
      }
      case "project.register": {
        const restored = { ...legacy, added_at: stamp() };
        projects.push(restored);
        emit("project.added", { project: restored });
        return {
          ok: true,
          body: { project: restored, outcome: "restored" },
        };
      }
      default:
        return refusal("unsupported");
    }
  }

  Object.assign(window, {
    isTauri: true,
    ADE_REQUESTS: requests,
    ADE_RELEASE: () => {
      release?.();
      release = null;
    },
    ADE_HELD: () => release !== null,
    __TAURI_INTERNALS__: {
      transformCallback(callback: (message: unknown) => void) {
        const next = callbacks.size + 1;
        callbacks.set(next, callback);
        return next;
      },
      unregisterCallback(callback: number) {
        callbacks.delete(callback);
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
              op_id?: string;
              args: Record<string, unknown>;
            };
            if (frame.t === "hello")
              send({
                t: "welcome",
                protocol: 1,
                core,
                features: ["agents", "accounts", "create_project"],
                limits,
                principal: { kind: "owner", via: "peer" },
                grants: [{ ops: ["*"], scope: { kind: "all" } }],
              });
            if (frame.t !== "req") return null;
            requests.push({
              op: frame.op,
              ...(frame.op_id ? { op_id: frame.op_id } : {}),
              args: frame.args,
            });
            const reply = (result: object) =>
              answer(frame.id, { ok: true, body: result });
            switch (frame.op) {
              case "core.status":
                reply({ ...status, limits });
                break;
              case "events.subscribe":
                reply({
                  sub: 1,
                  cursor: { epoch, ev },
                  snapshot: {
                    core: status,
                    projects,
                    terminals,
                    operations: [],
                    worktrees: [],
                    accounts,
                  },
                });
                break;
              case "project.list":
                reply({
                  root,
                  projects,
                  creations: [...creations.values()].filter(
                    (item) => item.state !== "done",
                  ),
                });
                break;
              case "project.plan": {
                if ("continue" in frame.args) {
                  const creation = creations.get(String(frame.args.continue));
                  if (!creation) {
                    answer(frame.id, refusal("not_found"));
                    break;
                  }
                  const plan = continuePlan(
                    creation,
                    frame.args.choose as object | undefined,
                  );
                  reply({ plan, plan_hash: hash(plan) });
                  break;
                }
                const plan = planFor(
                  frame.args.args as Common_ProjectCreateDraftArgs,
                );
                reply({ plan, plan_hash: hash(plan) });
                break;
              }
              case "project.creation_dismiss": {
                const creationId = String(frame.args.creation_id);
                creations.delete(creationId);
                emit("project.creation.removed", { creation_id: creationId });
                reply({ creation_id: creationId });
                break;
              }
              case "role.list":
                reply({
                  roles: roles.filter(
                    (role) =>
                      role.project_id === frame.args.project_id &&
                      role.removed_at === null,
                  ),
                });
                break;
              case "account.list":
                reply({ accounts });
                break;
              case "account.project.get":
                reply({
                  settings: {
                    project_id: frame.args.project_id,
                    auto_move: false,
                    allowed: [],
                  },
                });
                break;
              case "terminal.list":
                reply({ terminals });
                break;
              case "worktree.list":
                reply({ worktrees: [] });
                break;
              case "project.create":
              case "project.create_choose_account":
              case "project.create_cancel":
              case "project.register": {
                const key = frame.op_id ?? "";
                const known = outcomes.get(key);
                if (known) {
                  answer(frame.id, known);
                  break;
                }
                if (known === null) {
                  answer(frame.id, {
                    ok: false,
                    body: {
                      code: "op_in_progress",
                      message: "op_in_progress",
                      retryable: true,
                      admitted: false,
                      details: {},
                    },
                  });
                  break;
                }
                outcomes.set(key, null);
                void perform(frame).then((outcome) => {
                  outcomes.set(key, outcome);
                  answer(frame.id, outcome);
                });
                break;
              }
              default:
                answer(frame.id, refusal("unsupported"));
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

/** For content already on screen: a check that fails, fails fast. */
const quick = { timeout: 2_000 };

async function openCore(page: Page, width: number, scenario: Scenario = {}) {
  await page.setViewportSize({ width, height: width < 600 ? 844 : 900 });
  await addCoreBridge<Setup>(page, coreBridge, {
    at,
    epoch,
    accounts: [
      account,
      { ...account, id: spare, label: "Запасной", is_default: false },
    ],
    legacy,
    scenario,
  });
  await page.goto("/");
  await expect(page.locator("[data-ui-ready]")).toBeVisible();
}

function wizard(page: Page) {
  return page.getByRole("region", { name: "Новый проект", exact: true });
}

function requests(page: Page): Promise<Request[]> {
  return page.evaluate(
    () => (window as unknown as { ADE_REQUESTS: Request[] }).ADE_REQUESTS,
  );
}

async function sent(page: Page, op: string): Promise<Request[]> {
  return (await requests(page)).filter((request) => request.op === op);
}

/** The document and every scroll container wider than its box. */
function horizontalOverflow(page: Page): Promise<string[]> {
  const width = page.viewportSize()?.width ?? 0;
  return page.evaluate((viewport) => {
    const found: string[] = [];
    const root = document.documentElement;
    const widest = Math.max(root.scrollWidth, window.innerWidth);
    if (widest > viewport) found.push(`document ${widest} > ${viewport}`);
    for (const element of document.querySelectorAll<HTMLElement>("body *")) {
      const { overflowX } = getComputedStyle(element);
      if (overflowX !== "auto" && overflowX !== "scroll") continue;
      if (element.matches('[role="tablist"]')) continue;
      if (element.scrollWidth > element.clientWidth + 1)
        found.push(
          `${element.tagName.toLowerCase()}.${element.className} ${element.scrollWidth} > ${element.clientWidth}`,
        );
    }
    return found;
  }, width);
}

async function capture(page: Page, info: TestInfo, name: string) {
  // A full-page shot of a scrolled page draws the sticky top bar where the
  // view was; from the top it stays the top.
  await page.evaluate(async () => {
    await document.fonts.ready;
    document.scrollingElement?.scrollTo(0, 0);
  });
  const width = page.viewportSize()?.width ?? 0;
  expect
    .soft(await horizontalOverflow(page), `overflow at ${name}`)
    .toEqual([]);
  await shot(page, {
    path: info.outputPath(
      `${info.project.name}-${width}-new-project-${name}.png`,
    ),
    animations: "disabled",
    fullPage: true,
  });
}

async function start(page: Page) {
  await page.locator("[data-new-project]").click();
  await expect(wizard(page)).toBeVisible();
}

async function next(page: Page) {
  await wizard(page)
    .getByRole("button", { name: "Далее", exact: true })
    .click();
}

/** The first three steps with their answers, up to the plan. */
async function answer(
  page: Page,
  options: {
    title: string;
    folder?: string;
    mode?: "Команда" | "Один агент";
    shots?: TestInfo;
  },
) {
  const box = wizard(page);
  await box.getByLabel("Название", { exact: true }).fill(options.title);
  if (options.folder)
    await box
      .getByLabel("Имя папки латиницей", { exact: true })
      .fill(options.folder);
  if (options.shots) await capture(page, options.shots, "1-name");
  await next(page);
  await expect(
    box.getByRole("heading", { name: "Где лежит код?" }),
  ).toBeVisible();
  await expect(
    box.getByRole("radio", { name: /Клонировать по ссылке/ }),
  ).toBeDisabled();
  if (options.shots) await capture(page, options.shots, "2-code");
  if (options.folder === "nasledie") {
    await box.getByRole("radio", { name: /Уже есть репозиторий/ }).check();
    const path = box.getByLabel("Папка репозитория", { exact: true });
    await expect(path).toHaveValue("/home/owner/project/");
    await path.fill(legacy.path);
  }
  await next(page);
  await expect(
    box.getByRole("heading", { name: "Кто будет в команде?" }),
  ).toBeVisible();
  if (options.mode === "Один агент")
    await box.getByRole("radio", { name: /Один агент/ }).check();
  if (options.shots) await capture(page, options.shots, "3-agents");
  await next(page);
  await expect(
    box.getByRole("heading", { name: "Что сделает adehq" }),
  ).toBeVisible();
}

function agentsPanel(page: Page) {
  return page.getByRole("tabpanel", { name: "Агенты", exact: true });
}

async function teamCreated(page: Page) {
  const panel = agentsPanel(page);
  await expect(panel).toBeVisible();
  await expect(
    panel.getByRole("button", { name: "ПМ", exact: true }),
  ).toContainText("Работает");
  await expect(
    panel.getByRole("group", { name: "Разработка", exact: true }),
  ).toContainText("Ждёт запуска");
}

for (const width of [320, 390, 1440]) {
  test(`a team project through the four steps at ${width}px`, async ({
    page,
  }, info) => {
    await openCore(page, width, { hold: true });
    await start(page);
    await answer(page, { title: "Магазин", shots: info });
    const box = wizard(page);
    await expect(
      box.getByText("Создаст папку /home/owner/project/magazin"),
    ).toBeVisible();
    await expect(
      box.getByText(
        "Сделает пустой первый коммит от ADE <ade@example.invalid>",
      ),
    ).toBeVisible();
    await expect(
      box.getByText(
        /Роль «ПМ»: Claude Code, по умолчанию, Рабочий, запустится сразу/,
      ),
    ).toBeVisible();
    await expect(
      box.getByText(/Роль «Разработка»: .*ждёт запуска/),
    ).toBeVisible();
    await capture(page, info, "4-plan");
    await box.getByRole("button", { name: "Да, создать", exact: true }).click();
    await expect(
      box.getByRole("heading", { name: "Создаём проект" }),
    ).toBeVisible();
    await expect
      .poll(() =>
        page.evaluate(() =>
          (window as unknown as { ADE_HELD: () => boolean }).ADE_HELD(),
        ),
      )
      .toBe(true);
    // The op_id of «Да» is in the draft before the core answers (projects.md 6).
    const [create] = await sent(page, "project.create");
    expect(create?.op_id).toBeTruthy();
    expect(
      await page.evaluate(
        () =>
          (
            JSON.parse(sessionStorage.getItem("ade.newProject") ?? "{}") as {
              creation?: string;
            }
          ).creation,
      ),
    ).toBe(create?.op_id);
    await capture(page, info, "5-progress");
    await page.evaluate(() =>
      (window as unknown as { ADE_RELEASE: () => void }).ADE_RELEASE(),
    );
    await teamCreated(page);
    await capture(page, info, "6-agents");
    expect(
      await page.evaluate(() => sessionStorage.getItem("ade.newProject")),
    ).toBeNull();
  });
}

test("a failed start, another account and the plan approved again", async ({
  page,
}, info) => {
  await openCore(page, 1440, { failStart: true });
  await start(page);
  await answer(page, { title: "Склад" });
  const box = wizard(page);
  await box.getByRole("button", { name: "Да, создать", exact: true }).click();
  const failure = box.locator(".wizard-failure");
  await expect(failure).toContainText("«ПМ» не запущен");
  await expect(failure).toContainText("В аккаунте не выполнен вход", quick);
  await capture(page, info, "start-failed");
  await failure.getByRole("button", { name: "Выбрать аккаунт" }).click();
  const picker = box.getByRole("combobox", { name: "Аккаунт для «ПМ»" });
  await expect(picker).toBeFocused();
  await picker.click();
  await page.getByRole("option", { name: /Запасной/ }).click();
  await expect(box.getByText(/Роль «ПМ»: .*Запасной/)).toBeVisible();
  await expect(box.getByText("сделано").first()).toBeVisible();
  await capture(page, info, "start-choose");
  await box.getByRole("button", { name: "Да, запустить", exact: true }).click();
  await teamCreated(page);
  const [choose] = await sent(page, "project.create_choose_account");
  const [create] = await sent(page, "project.create");
  expect(choose?.args).toMatchObject({
    creation_id: create?.op_id,
    key: "pm",
    account_id: spare,
  });
  expect(choose?.op_id).not.toBe(create?.op_id);
});

test("a retry after a failed step ends done", async ({ page }, info) => {
  await openCore(page, 1440, { failRegister: true });
  await start(page);
  await answer(page, { title: "Почта" });
  const box = wizard(page);
  await box.getByRole("button", { name: "Да, создать", exact: true }).click();
  const failure = box.locator(".wizard-failure");
  await expect(failure).toContainText("Проект не добавлен в список");
  await expect(failure).toContainText("Нужная программа недоступна", quick);
  await failure.getByRole("button", { name: "Повторить", exact: true }).click();
  await expect(
    box.getByRole("heading", { name: "Что сделает adehq" }),
  ).toBeFocused();
  // The folder and the repository are done; the rest waits for «Да».
  await expect(box.locator('.wizard-writes li[data-state="done"]')).toHaveCount(
    3,
  );
  await capture(page, info, "retry-plan");
  await box
    .getByRole("button", { name: "Да, продолжить", exact: true })
    .click();
  await teamCreated(page);
  const creates = await sent(page, "project.create");
  expect(creates).toHaveLength(2);
  expect(creates[1]?.args).toMatchObject({ continue: creates[0]?.op_id });
});

test("a cancel lists the folder left, from the Projects row", async ({
  page,
}, info) => {
  await openCore(page, 1440, { failRegister: true });
  await start(page);
  await answer(page, { title: "Отмена" });
  const box = wizard(page);
  await box.getByRole("button", { name: "Да, создать", exact: true }).click();
  await expect(box.locator(".wizard-failure")).toContainText(
    "Проект не добавлен в список",
  );
  // Leaving the wizard keeps the creation: Projects shows its row.
  await box
    .getByRole("button", { name: "Отмена", exact: true })
    .first()
    .click();
  const rows = page.getByRole("region", { name: "Новые проекты" });
  const row = rows.getByRole("button", { name: /Отмена/ });
  await expect(row).toContainText("Остановилось: Проект в списке");
  await capture(page, info, "creation-row");
  await row.click();
  await expect(box.locator(".wizard-failure")).toBeVisible();
  await box
    .getByRole("button", { name: "Отменить создание", exact: true })
    .click();
  await expect(box.getByText("Создание отменено.")).toBeVisible();
  await expect(box.getByText("/home/owner/project/otmena")).toBeVisible();
  await capture(page, info, "cancelled");
  await box.getByRole("button", { name: "Скрыть", exact: true }).click();
  await expect(wizard(page)).toBeHidden();
  await expect(rows).toBeHidden();
  expect(await sent(page, "project.creation_dismiss")).toHaveLength(1);
});

test("a changed plan needs a new «Да»", async ({ page }, info) => {
  await openCore(page, 1440, { planChanged: true });
  await start(page);
  await answer(page, { title: "Пустая" });
  const box = wizard(page);
  await box.getByRole("button", { name: "Да, создать", exact: true }).click();
  await expect(
    box.getByText("План изменился. Проверьте новый план и подтвердите снова."),
  ).toBeVisible();
  await expect(
    box.getByText("Возьмёт пустую папку /home/owner/project/pustaya"),
  ).toBeVisible();
  await capture(page, info, "plan-changed");
  await box.getByRole("button", { name: "Да, создать", exact: true }).click();
  await teamCreated(page);
  const creates = await sent(page, "project.create");
  expect(creates).toHaveLength(2);
  expect(creates[1]?.op_id).not.toBe(creates[0]?.op_id);
  expect(creates[1]?.args.plan_hash).not.toBe(creates[0]?.args.plan_hash);
});

test("a folder registered before opens its project", async ({ page }, info) => {
  await openCore(page, 1440);
  await start(page);
  await answer(page, { title: "Наследие", folder: "nasledie" });
  const box = wizard(page);
  await expect(
    box.getByText("Эта папка уже была проектом в adehq"),
  ).toBeVisible();
  await expect(
    box.getByRole("button", { name: "Да, создать", exact: true }),
  ).toBeDisabled();
  await capture(page, info, "registered-before");
  await box
    .getByRole("button", { name: "Открыть проект", exact: true })
    .click();
  await expect(page.locator("#project-title")).toHaveText("Legacy");
  const [register] = await sent(page, "project.register");
  expect(register?.args).toEqual({ path: legacy.path });
  expect(await sent(page, "project.create")).toHaveLength(0);
});

test("one agent instead of a team", async ({ page }, info) => {
  await openCore(page, 1440);
  await start(page);
  await answer(page, { title: "Заметки", mode: "Один агент" });
  const box = wizard(page);
  await expect(
    box.getByText(
      /Роль «Агент»: Claude Code, по умолчанию, Рабочий, запустится сразу/,
    ),
  ).toBeVisible();
  await expect(box.getByText(/Разработка/)).toHaveCount(0);
  await capture(page, info, "single-plan");
  await box.getByRole("button", { name: "Да, создать", exact: true }).click();
  await expect(
    page.getByRole("tab", { name: "Обзор", selected: true }),
  ).toBeVisible();
  await expect(page.locator("#project-title")).toHaveText("Заметки");
  const [create] = await sent(page, "project.create");
  expect(create?.args).toMatchObject({
    args: {
      agent_mode: "single",
      roles: [{ key: "agent", start: "now", client: "claude_code" }],
    },
  });
});

/** Presses Tab until `target` has focus. */
async function tabTo(page: Page, target: Locator) {
  for (let presses = 0; presses < 60; presses++) {
    if (await target.evaluate((element) => element === document.activeElement))
      return;
    await page.keyboard.press("Tab");
  }
  await expect(target).toBeFocused(quick);
}

test("the keyboard alone creates a project", async ({ page }, info) => {
  await openCore(page, 1440);
  await page.locator("[data-new-project]").focus();
  await page.keyboard.press("Enter");
  const box = wizard(page);
  await expect(box).toBeVisible();
  await tabTo(page, box.getByLabel("Название", { exact: true }));
  await page.keyboard.type("Клавиши");
  await page.keyboard.press("Enter");
  await expect(
    box.getByRole("heading", { name: "Где лежит код?" }),
  ).toBeFocused();
  await tabTo(page, box.getByRole("button", { name: "Далее", exact: true }));
  await page.keyboard.press("Enter");
  await expect(
    box.getByRole("heading", { name: "Кто будет в команде?" }),
  ).toBeFocused();
  const configure = box.getByRole("button", { name: "Настроить: ПМ" });
  await tabTo(page, configure);
  await page.keyboard.press("Enter");
  await expect(configure).toHaveAttribute("aria-expanded", "true");
  await tabTo(page, box.getByRole("textbox", { name: "Модель" }).first());
  await page.keyboard.type("opus");
  await tabTo(page, box.getByRole("button", { name: "Далее", exact: true }));
  await page.keyboard.press("Enter");
  await expect(
    box.getByText(/Роль «ПМ»: Claude Code, opus, Рабочий/),
  ).toBeVisible();
  const yes = box.getByRole("button", { name: "Да, создать", exact: true });
  await expect(yes).toBeEnabled();
  await tabTo(page, yes);
  await capture(page, info, "keyboard-plan");
  await page.keyboard.press("Enter");
  await teamCreated(page);
});
