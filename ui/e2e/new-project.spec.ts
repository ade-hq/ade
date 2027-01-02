// ADE-114 (S5a-2): «Новый проект» on a stand-in core that offers
// `create_project` (projects.md, the answers of core-ipc's projects
// examples). The page stands in for the Tauri bridge; the core below plans
// from the wizard's answers, runs the five steps with events, and can fail a
// step once, change the plan once, hold a run at a step, drop the
// connection and replay its event journal to the window that resumes,
// answer `operation.get`, cancel a running or failed
// creation, dismiss it and restore a registration. A team project at 320,
// 390 and 1440 px, then at 1440 px: a failed start with «Выбрать аккаунт»
// and the re-approved plan, a missing client and «Повторить», a retry that
// ends done, a lost connection and the browser's back during a creation, a
// cancel while it runs and one from the Projects row, `plan_changed` with
// the new plan and the repository it changed, before admission and at the
// registration, a creation followed from Projects whose continue ends while
// the page reloads (the core keeps its state across the reload),
// `registered_before` with «Открыть проект», added standing roles with
// their keys, the single agent, and keyboard-only use. ADE-442: the first
// message of each kind of role, as it is, changed, emptied, long and in a
// repeated creation, with frames in both languages at four widths. ADE-451:
// the single agent's introduction with and without the `ade` commands, changed,
// emptied and left behind by a team, with frames in both languages at 390 and
// 1440 px.
import {
  expect,
  test,
  type Locator,
  type Page,
  type TestInfo,
} from "@playwright/test";
import { expectColumns } from "./support/columns";
import { addCoreBridge, shot, type FixtureBuild } from "./support/core-build";
import { introductions as english } from "../src/i18n/introductions/en";
import type {
  Common_Account,
  Common_AdapterRole,
  Common_Project,
  Common_ProjectCreateDraftArgs,
  Common_ProjectCreatePlan,
  Common_ProjectCreation,
  Common_Terminal,
  Common_Worktree,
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
  gitConfigProblem?: { file?: string; line?: number };
  noAccounts?: boolean;
  waitingSingle?: boolean;
  waitingPlan?: boolean;
  waitingPlanChoice?: "signed_out";
  /** The accounts of a new project are only full until then (projects.md 2.1). */
  fullUntil?: string;
  /** The core leaves an account that can charge extra to the person (accounts.md 3.4). */
  charges?: boolean;
  /** The core takes the account only when the person chooses it (accounts.md 3.4). */
  byHand?: boolean;
  /** The core's plan previews wait until the test answers them. */
  holdPreviews?: boolean;
  desktopFolder?: string;
  desktopFolderError?: boolean;
  desktopFrame?: boolean;
  /**
   * The first start fails: the account signed out (projects.md 7.3), or the
   * client is not installed.
   */
  failStart?: "signed_out" | "not_installed";
  /** The first register step fails: Git is unavailable (projects.md 7.2). */
  failRegister?: boolean;
  /** The clone reaches its overall deadline (projects.md 11). */
  cloneDeadline?: boolean;
  /**
   * The first «Да» meets a changed plan (projects.md 6): a new folder that
   * appeared empty, or an existing repository whose branch and HEAD moved.
   */
  planChanged?: boolean;
  /**
   * An existing repository's branch and HEAD move after the first «Да» was
   * admitted: its registration stops with `plan_changed` (run.rs
   * `check_folder_evidence`) and the plan as it is now.
   */
  moveAtRegister?: boolean;
  /** The `run`-th run of the steps waits at `step` until the test releases it. */
  holdAt?: { step: "repository" | "register" | "start"; run: number };
  /** The core offers role control (control.md 3.3), so roles are introduced. */
  control?: boolean;
  /** The first `project.register` finds the repository in the list already. */
  registered?: boolean;
  /** Every `project.register` of the wizard waits until the test releases it. */
  slowRegister?: boolean;
  /** OpenCode 2 is installed here, and no account of it has a model list. */
  openCode?: boolean;
  /** The saved single agent is on OpenCode 2: with this model, or with none. */
  openCodeWaiting?: boolean | string;
}

type Setup = FixtureBuild & {
  at: string;
  epoch: string;
  accounts: Common_Account[];
  accountTemplate: Common_Account;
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
  const {
    at,
    epoch,
    accounts,
    accountTemplate,
    legacy,
    scenario,
    build,
    desktop,
  } = setup;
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
  // A real core keeps a row of the main folder for every project (ADE-851). The snapshot,
  // `worktree.list` and the events of a new project send this one.
  const mainFolder = (project: Common_Project): Common_Worktree => ({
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
  });
  const creations = new Map<string, Common_ProjectCreation>();
  const plans = new Map<string, Common_ProjectCreatePlan>();
  const roles: Common_AdapterRole[] = [];
  const terminals: Common_Terminal[] = [];
  const outcomes = new Map<string, { ok: boolean; body: object } | null>();
  /** The operation and admission time of each `op_id`, for `operation.get`. */
  const admitted = new Map<string, { op: string; at: string }>();
  /** A cancel of a running creation waits until its run stops. */
  const stopped = new Map<string, () => void>();
  const requests: Request[] = [];
  let found: "none" | "empty_dir" = "none";
  let folderChoice = scenario.desktopFolder ?? null;
  let failStart = scenario.failStart ?? null;
  let failRegister = Boolean(scenario.failRegister);
  let planChanged = Boolean(scenario.planChanged);
  let moveAtRegister = Boolean(scenario.moveAtRegister);
  let headMoved = false;
  let runs = 0;
  let release: (() => void) | null = null;
  /** `core_open` fails while set, as with a core that is not reachable. */
  let offline = false;
  let tick = 0;
  let serial = 0;
  const stamp = () => new Date(Date.parse(at) + ++tick * 1000).toISOString();
  const id = (part: string) =>
    `01a254c3-1000-7${part}-8${part}-${String(++serial).padStart(12, "0")}`;
  const clone = <T>(value: T): T => JSON.parse(JSON.stringify(value)) as T;
  const pause = (ms: number) => new Promise((done) => setTimeout(done, ms));
  let ev = 1;

  // A reload keeps the core: `ADE_SAVE` left its state for the next page.
  const savedKey = "ade.standin";
  interface Saved {
    projects: Common_Project[];
    creations: [string, Common_ProjectCreation][];
    plans: [string, Common_ProjectCreatePlan][];
    roles: Common_AdapterRole[];
    terminals: Common_Terminal[];
    outcomes: [string, { ok: boolean; body: object } | null][];
    admitted: [string, { op: string; at: string }][];
    requests: Request[];
    flags: {
      found: "none" | "empty_dir";
      failStart: NonNullable<Scenario["failStart"]> | null;
      failRegister: boolean;
      planChanged: boolean;
      moveAtRegister: boolean;
      headMoved: boolean;
      runs: number;
      tick: number;
      serial: number;
      ev: number;
    };
  }
  let saved: string | null = null;
  try {
    saved = sessionStorage.getItem(savedKey);
    sessionStorage.removeItem(savedKey);
  } catch {
    // A document without storage (the first blank page) starts afresh.
  }
  if (saved) {
    const state = JSON.parse(saved) as Saved;
    projects.push(...state.projects);
    for (const [key, value] of state.creations) creations.set(key, value);
    for (const [key, value] of state.plans) plans.set(key, value);
    roles.push(...state.roles);
    terminals.push(...state.terminals);
    for (const [key, value] of state.outcomes) outcomes.set(key, value);
    for (const [key, value] of state.admitted) admitted.set(key, value);
    requests.push(...state.requests);
    ({
      found,
      failStart,
      failRegister,
      planChanged,
      moveAtRegister,
      headMoved,
      runs,
      tick,
      serial,
      ev,
    } = state.flags);
  }
  function save() {
    const state: Saved = {
      projects,
      creations: [...creations],
      plans: [...plans],
      roles,
      terminals,
      outcomes: [...outcomes],
      admitted: [...admitted],
      requests,
      flags: {
        found,
        failStart,
        failRegister,
        planChanged,
        moveAtRegister,
        headMoved,
        runs,
        tick,
        serial,
        ev,
      },
    };
    sessionStorage.setItem(savedKey, JSON.stringify(state));
  }

  const callbacks = new Map<number, (message: unknown) => void>();
  let channel: ((message: unknown) => void) | undefined;
  let index = 0;
  const encoder = new TextEncoder();
  const decoder = new TextDecoder();
  const send = (frame: object) => {
    const payload = encoder.encode(JSON.stringify(frame));
    const message = new Uint8Array(payload.length + 1);
    message.set(payload, 1);
    channel?.({ index: index++, message });
  };
  /**
   * The event journal (core-ipc 7.3): a window that reconnects to the same
   * core resumes from its cursor and gets the events it missed.
   */
  const journal: {
    t: "evt";
    sub: number;
    ev: number;
    name: string;
    data: object;
  }[] = [];
  /** A resume from before this event gets `cursor_expired` (core-ipc 7.3). */
  let journalFrom = 0;
  const emit = (name: string, data: object) => {
    const event = {
      t: "evt" as const,
      sub: 1,
      ev: ++ev,
      name,
      data: clone(data),
    };
    journal.push(event);
    send(event);
  };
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

  /** An existing repository's plan with its branch and HEAD as they are now. */
  function checkedOut(
    plan: Common_ProjectCreatePlan,
  ): Common_ProjectCreatePlan {
    if (plan.kind !== "folder" || !plan.repository) return plan;
    return {
      ...plan,
      branch: headMoved ? "feature" : "main",
      repository: {
        ...plan.repository,
        head: headMoved
          ? "1c2d3e4f5a6b7c8d9e0f1a2b3c4d5e6f7a8b9c0d"
          : "9a9b4723066d43c690ea876f07f52ab2325f32c0",
      },
    };
  }

  /** A key the core takes on every OS (platform `check_slug`). */
  const devices = new Set(["con", "prn", "aux", "nul"]);
  for (let n = 1; n <= 9; n++) devices.add(`com${n}`).add(`lpt${n}`);
  /** The core starts a subscription there only when the person names it (accounts.md 3.4). */
  const byToken = (item: Common_Account) =>
    item.sign_in.method === "oauth_token";
  const leaves = (item: Common_Account) =>
    item.overage === "possible" || byToken(item);
  const leftFor = (item: Common_Account) =>
    byToken(item) && item.overage === "none" ? "billing_unverified" : "metered";
  const goodKey = (key: string) =>
    /^[a-z0-9]+(-[a-z0-9]+)*$/.test(key) &&
    key.length <= 64 &&
    !devices.has(key);

  function planFor(
    args: Common_ProjectCreateDraftArgs,
    done: ReadonlySet<string> = new Set(),
  ): Common_ProjectCreatePlan {
    const kind = args.code.kind;
    const target =
      args.code.kind === "folder"
        ? args.code.path.replace(/\/+$/, "")
        : `${root}/${args.key}`;
    const planRoles = args.roles.map((role) => ({
      key: role.key,
      title: role.title,
      client: role.client,
      ...(role.model ? { model: role.model } : {}),
      account_id:
        role.account_id ??
        (role.start === "now" && !scenario.fullUntil && !scenario.byHand
          ? (accounts.find(
              (item) =>
                item.client === role.client &&
                (scenario.charges ? !leaves(item) : item.is_default),
            )?.id ?? null)
          : null),
      start: role.start,
      ...(role.standing ? { standing: role.standing } : {}),
      ...(role.prompt ? { prompt_sha256: "5eed".repeat(16) } : {}),
      ...(role.introduction ? { introduction_sha256: "1ead".repeat(16) } : {}),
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
    if (kind !== "folder") {
      write("folder", "dir", { path: target });
    }
    if (kind === "clone") {
      write("repository", "clone", { path: target });
    }
    if (kind === "new") {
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
    if (scenario.gitConfigProblem && kind === "new")
      problems.push({
        code: "git_failed",
        details: {
          reason: "git_config_unreadable",
          ...scenario.gitConfigProblem,
        },
      });
    if (!/^[a-z0-9]+(-[a-z0-9]+)*$/.test(args.key))
      problems.push({
        code: "invalid_argument",
        pointer: "/key",
        details: { reason: "trailing_hyphen" },
      });
    for (const [position, role] of planRoles.entries())
      if (!goodKey(role.key))
        problems.push({
          code: "invalid_argument",
          pointer: `/roles/${position}/key`,
          details: {
            pointer: `/roles/${position}/key`,
            reason: devices.has(role.key) ? "reserved_name" : "bad_char",
          },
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
          details: {
            client: role.client,
            ...(scenario.fullUntil
              ? {
                  reason: "no_eligible_option",
                  retry_at: scenario.fullUntil,
                  candidates: [
                    {
                      account_id: accounts[0]?.id ?? null,
                      client: role.client,
                      model: "sonnet",
                      effort: null,
                      reasons: ["vendor_limit_reached"],
                    },
                  ],
                }
              : scenario.charges
                ? {
                    reason: "no_eligible_option",
                    retry_at: null,
                    candidates: accounts.map((item) => ({
                      account_id: item.id,
                      client: item.client,
                      model: "sonnet",
                      effort: null,
                      reasons: [leftFor(item)],
                    })),
                  }
                : scenario.byHand
                  ? {
                      reason: "no_eligible_option",
                      retry_at: null,
                      by_hand: accounts[0]?.id,
                      candidates: accounts.map((item) => ({
                        account_id: item.id,
                        client: item.client,
                        model: "sonnet",
                        effort: null,
                        reasons: ["billing_unverified"],
                      })),
                    }
                  : {}),
          },
        });
    return checkedOut({
      root: { display: root, canonical: root },
      target: { display: target, canonical: target },
      root_missing: false,
      kind,
      found: kind === "folder" ? "repository" : found,
      branch: kind === "clone" ? null : "main",
      ...(kind === "new"
        ? {
            identity: scenario.gitConfigProblem
              ? undefined
              : { name: "ADE", email: "ade@example.invalid" },
          }
        : args.code.kind === "clone"
          ? { clone_url: args.code.url }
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
    });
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
      ...checkedOut(stored),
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
    emit("worktree.added", { worktree: mainFolder(project) });
  }

  function writeRoles(
    creation: Common_ProjectCreation,
    plan: Common_ProjectCreatePlan,
  ) {
    for (const planned of plan.roles) {
      const role: Common_AdapterRole = {
        id: id("005"),
        project_id: creation.project_id ?? "",
        key: planned.key,
        title: planned.title,
        client: planned.client,
        model: planned.model ?? null,
        effort: null,
        worktree_id: null,
        terminal_id: null,
        session: null,
        history: [],
        state: "never_started",
        created_at: stamp(),
        updated_at: stamp(),
        removed_at: null,
      };
      roles.push(role);
      if (scenario.control) emit("role.added", { role });
    }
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
    if (scenario.control) emit("role.updated", { role });
    project.summary.terminals.running += 1;
    emit("terminal.added", { terminal });
    emit("project.updated", { project });
  }

  /** The undo of a cancel (projects.md 7.4): the registration goes, the folder stays. */
  function undo(creation: Common_ProjectCreation) {
    if (creation.project_id) {
      const at = projects.findIndex((item) => item.id === creation.project_id);
      if (at >= 0) projects.splice(at, 1);
      emit("project.removed", { project_id: creation.project_id });
    }
    creation.state = "cancelled";
    creation.failure = null;
    creation.left = creation.kind === "folder" ? [] : [creation.path];
    update(creation);
  }

  /** A cancel committed while the run was waiting (a call, so it is read again). */
  const cancelling = (creation: Common_ProjectCreation) =>
    creation.state === "cancelling";

  /** A run that sees `cancelling` stops there and answers `creation_cancelled`. */
  function cancelled(creation: Common_ProjectCreation) {
    undo(creation);
    stopped.get(creation.id)?.();
    stopped.delete(creation.id);
    return {
      ok: false,
      body: {
        code: "creation_cancelled",
        message: "creation_cancelled",
        retryable: false,
        admitted: true,
        details: { creation_id: creation.id },
      },
    };
  }

  async function run(
    creation: Common_ProjectCreation,
    plan: Common_ProjectCreatePlan,
  ) {
    const turn = ++runs;
    creation.state = "running";
    creation.failure = null;
    update(creation);
    for (const step of creation.steps) {
      if (step.state === "done" || step.state === "skipped") continue;
      step.state = "running";
      update(creation);
      const hold = scenario.holdAt;
      if (hold && hold.step === step.step && hold.run === turn)
        await new Promise<void>((done) => (release = done));
      await pause(60);
      if (cancelling(creation)) return cancelled(creation);
      if (
        step.step === "repository" &&
        plan.kind === "clone" &&
        scenario.cloneDeadline
      ) {
        return fail(
          creation,
          "repository",
          {
            code: "timeout",
            message: "The clone reached its deadline",
            details: { what: "git", after_ms: 3_600_000, phase: "clone" },
          },
          ["retry", "open_as_folder"],
        );
      }
      if (step.step === "register") {
        if (moveAtRegister && plan.kind === "folder") {
          moveAtRegister = false;
          headMoved = true;
          const fresh = checkedOut(plan);
          return fail(
            creation,
            "register",
            {
              code: "plan_changed",
              message: "The plan changed since you approved it",
              details: { plan: fresh, plan_hash: hash(fresh) },
            },
            ["retry"],
          );
        }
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
            // The core's next actions for these refusals (run.rs `next_for`).
            const missing = failStart === "not_installed";
            failStart = null;
            item.state = "failed";
            const error = missing
              ? {
                  code: "client_not_installed",
                  message: "The client is not installed",
                  details: { client: "claude_code" },
                }
              : {
                  code: "account_unusable",
                  message: "The account is signed out",
                  details: { reason: "signed_out" },
                };
            item.error = { ...error, retryable: false, admitted: false };
            return fail(
              creation,
              "start",
              error,
              missing ? ["install_client"] : ["choose_account", "sign_in"],
            );
          }
          item.state = "started";
          item.error = undefined;
          startRole(creation, plan, item.key);
        }
      }
      step.state = "done";
      update(creation);
    }
    if (cancelling(creation)) return cancelled(creation);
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
      case "agent.start": {
        if (!scenario.noAccounts) return refusal("unsupported");
        const key = (args.role as { key: string }).key;
        const creation = [...creations.values()].find(
          (item) => item.project_id === args.project_id,
        );
        const plan = creation && plans.get(creation.id);
        if (!creation || !plan) return refusal("not_found");
        startRole(
          creation,
          {
            ...plan,
            roles: plan.roles.map((role) =>
              role.key === key
                ? { ...role, account_id: String(args.account_id) }
                : role,
            ),
          },
          key,
        );
        return {
          ok: true,
          body: {
            role: roles.find(
              (role) => role.project_id === args.project_id && role.key === key,
            ),
            terminal: terminals.at(-1),
          },
        };
      }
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
          if (draft.code.kind === "folder") headMoved = true;
          else found = "empty_dir";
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
              state: plan.roles.some((role) => role.start === "now")
                ? "pending"
                : "skipped",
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
        if (creation.state === "done") return refusal("creation_finished");
        if (creation.state === "running") {
          // Committed `cancelling`; the run stops at its next check (7.4).
          creation.state = "cancelling";
          update(creation);
          await new Promise<void>((done) => stopped.set(creation.id, done));
        } else if (creation.state === "failed") undo(creation);
        return { ok: true, body: { creation: clone(creation) } };
      }
      case "project.register": {
        if (scenario.slowRegister)
          await new Promise<void>((done) => (release = done));
        if (scenario.registered) {
          scenario.registered = false;
          return refusal("already_exists", { kind: "project", id: legacy.id });
        }
        // A folder that was no project before takes the name and key it is given.
        const named =
          typeof args.key === "string"
            ? {
                id: "01a254bc-f780-7001-8001-5eed00000549",
                key: args.key,
                name: String(args.name),
                path: String(args.path),
                canonical_path: String(args.path),
                common_dir: `${String(args.path)}/.git`,
              }
            : {};
        const restored = { ...legacy, ...named, added_at: stamp() };
        projects.push(restored);
        emit("project.added", { project: restored });
        emit("worktree.added", { worktree: mainFolder(restored) });
        return {
          ok: true,
          body: { project: restored, outcome: "restored" },
        };
      }
      default:
        return refusal("unsupported");
    }
  }

  const waitingDraft: Common_ProjectCreateDraftArgs = {
    key: "waiting",
    name: "Waiting",
    code: { kind: "new" },
    agent_mode: "single",
    roles: [
      {
        key: "agent",
        title: "Agent",
        ...(scenario.openCodeWaiting
          ? {
              client: "open_code2" as const,
              ...(typeof scenario.openCodeWaiting === "string"
                ? { model: scenario.openCodeWaiting }
                : {}),
            }
          : { client: "claude_code" as const, model: "sonnet" }),
        start: "later",
      },
    ],
  };
  const seeded = scenario.waitingSingle
    ? perform({
        op: "project.create",
        args: { args: waitingDraft, plan_hash: hash(planFor(waitingDraft)) },
      })
    : undefined;
  let heldPreviews: (() => void)[] | null = scenario.holdPreviews ? [] : null;
  let holdGitPlan = false;
  let heldGitPlan: (() => void)[] = [];
  /** What the plan's next answers give in place of its own account and model. */
  let planNext: { account_id?: string; model?: string } = {};
  function publishAccount(account: Common_Account) {
    const existing = accounts.findIndex((item) => item.id === account.id);
    if (existing === -1) {
      accounts.push(account);
      emit("account.added", { account });
    } else {
      accounts[existing] = account;
      emit("account.updated", { account });
    }
  }

  Object.assign(window, {
    isTauri: true,
    ...(scenario.desktopFolder ||
    scenario.desktopFolderError ||
    scenario.desktopFrame
      ? {
          __ADE_DESKTOP__: {
            locale: "ru-RU",
            ownFrame: true,
            editorSupported: true,
          },
        }
      : {}),
    ADE_REQUESTS: requests,
    ADE_ADD_ACCOUNT: publishAccount,
    ADE_CLOSE_SIGN_IN: () => {
      for (const tab of terminals.filter((item) => item.project_id === null)) {
        terminals.splice(terminals.indexOf(tab), 1);
        emit("terminal.removed", { terminal_id: tab.id });
      }
    },
    ADE_END_SIGN_IN: () => {
      for (const tab of terminals) {
        if (tab.project_id !== null || tab.state !== "running") continue;
        tab.state = "exited";
        emit("terminal.updated", { terminal: tab });
      }
    },
    ADE_CLEAR_GIT_CONFIG: () => {
      delete scenario.gitConfigProblem;
    },
    ADE_HOLD_GIT_PLAN: () => {
      holdGitPlan = true;
    },
    ADE_RELEASE_GIT_PLAN: () => {
      holdGitPlan = false;
      const waiting = heldGitPlan;
      heldGitPlan = [];
      for (const respond of waiting) respond();
    },
    ADE_PLAN_NEXT: (next: typeof planNext) => {
      planNext = next;
    },
    ADE_ANSWER_PREVIEWS: () => {
      const waiting = heldPreviews ?? [];
      heldPreviews = null;
      for (const respond of waiting) respond();
    },
    ADE_RELEASE: () => {
      release?.();
      release = null;
    },
    ADE_HELD: () => release !== null,
    /** Keeps the core's state for the page a reload brings. */
    ADE_SAVE: save,
    ADE_OFFLINE: (on: boolean) => {
      offline = on;
    },
    /** The journal no longer reaches the window's cursor: it gets a snapshot. */
    ADE_EXPIRE: () => {
      journalFrom = ev + 1;
    },
    /** How an operation stands in the core, or null when it never came. */
    ADE_OUTCOME: (opId: string) => {
      if (!admitted.has(opId)) return null;
      const outcome = outcomes.get(opId);
      return outcome ? (outcome.ok ? "succeeded" : "failed") : "running";
    },
    /** The connection ends as a dropped socket would; the window reconnects. */
    ADE_DROP: () => {
      const end = encoder.encode(
        JSON.stringify({ reason: "io", detail: "dropped by the test" }),
      );
      const message = new Uint8Array(end.length + 1);
      message[0] = 0xff;
      message.set(end, 1);
      channel?.({ index: index++, message });
      channel = undefined;
    },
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
          case "plugin:dialog|open": {
            if (scenario.desktopFolderError) throw new Error("dialog failed");
            const path = folderChoice;
            folderChoice = null;
            return path;
          }
          case "core_open":
            await seeded;
            if (offline) throw new Error("the core is not reachable");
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
                features: [
                  "agents",
                  "accounts",
                  "account_model_catalog",
                  "create_project",
                  ...(scenario.waitingPlan ? ["account_plan"] : []),
                  ...(scenario.control ? ["control"] : []),
                ],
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
              case "events.subscribe": {
                // A resume replays the journal after the cursor and sends no
                // snapshot; `result.cursor` is the request's (core-ipc 4.2, 7.3).
                const resume = frame.args.cursor as
                  { epoch: string; ev: number } | undefined;
                if (resume) {
                  if (resume.epoch !== epoch || resume.ev < journalFrom) {
                    answer(frame.id, refusal("cursor_expired"));
                    break;
                  }
                  reply({ sub: 1, cursor: resume });
                  for (const event of journal)
                    if (event.ev > resume.ev) send(event);
                  break;
                }
                reply({
                  sub: 1,
                  cursor: { epoch, ev },
                  snapshot: {
                    core: status,
                    projects,
                    terminals,
                    operations: [],
                    worktrees: projects.map(mainFolder),
                    accounts,
                  },
                });
                break;
              }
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
                const respond = () => {
                  const plan = planFor(
                    frame.args.args as Common_ProjectCreateDraftArgs,
                  );
                  reply({ plan, plan_hash: hash(plan) });
                };
                if (holdGitPlan) heldGitPlan.push(respond);
                else respond();
                break;
              }
              case "operation.get": {
                const opId = String(frame.args.op_id);
                const known = admitted.get(opId);
                if (!known) {
                  answer(frame.id, refusal("not_found"));
                  break;
                }
                const outcome = outcomes.get(opId);
                reply({
                  operation: {
                    op_id: opId,
                    op: known.op,
                    state: outcome
                      ? outcome.ok
                        ? "succeeded"
                        : "failed"
                      : "running",
                    phase: null,
                    ...(outcome
                      ? outcome.ok
                        ? { result: outcome.body }
                        : { error: outcome.body }
                      : {}),
                    created_at: known.at,
                    updated_at: known.at,
                  },
                });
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
                      (!frame.args.project_id ||
                        role.project_id === frame.args.project_id) &&
                      role.removed_at === null,
                  ),
                });
                break;
              case "account.model_options":
                if (frame.args.client === "open_code2") {
                  reply({
                    default_model: null,
                    models: [],
                    efforts: [],
                    catalog: {
                      account_id: frame.args.account_id ?? null,
                      account_kind: "subscription",
                      source: null,
                      fetched_at: null,
                      stale_at: null,
                      published_on: null,
                      refreshable: false,
                      status: "unavailable",
                      error: "unsupported",
                    },
                  });
                  break;
                }
                reply({
                  default_model: "claude-opus-5-5",
                  models: [
                    {
                      id: "opus",
                      output_micros_per_mtok: 40_000_000,
                      efforts: null,
                    },
                    {
                      id: "sonnet",
                      output_micros_per_mtok: 10_000_000,
                      efforts: null,
                    },
                    {
                      id: "claude-opus-5-5",
                      output_micros_per_mtok: 20_000_000,
                      efforts: null,
                    },
                    {
                      id: "equal-fixture",
                      output_micros_per_mtok: 20_000_000,
                      efforts: null,
                    },
                    {
                      id: "near-fixture",
                      output_micros_per_mtok: 21_000_000,
                      efforts: null,
                    },
                  ],
                  efforts: ["low", "high"],
                  catalog: {
                    account_id: frame.args.account_id ?? null,
                    account_kind: "subscription",
                    source: "configured",
                    fetched_at: null,
                    stale_at: null,
                    published_on: null,
                    refreshable: false,
                    status: "ready",
                    error: null,
                  },
                });
                break;
              case "account.list":
                reply({ accounts });
                break;
              case "account.sign_in": {
                const tab: Common_Terminal = {
                  id: id("006"),
                  project_id: null,
                  worktree_id: null,
                  cwd: accountTemplate.home.path,
                  shell: {
                    program: "/usr/bin/claude",
                    args: ["auth", "login"],
                  },
                  title: "Sign in",
                  title_user: null,
                  title_program: null,
                  size: { cols: 80, rows: 24 },
                  state: "running",
                  generation: 1,
                  process: { pid: 4243, started: at, boot: "fixture" },
                  exit: null,
                  survivors: "none",
                  output_epoch: epoch,
                  seq_head: 0,
                  attached: 0,
                  position: 0,
                  created_at: stamp(),
                  accounts: [
                    {
                      client: "claude_code",
                      account_id: String(frame.args.account_id),
                      resolved_by: "explicit",
                    },
                  ],
                };
                terminals.push(tab);
                emit("terminal.added", { terminal: tab });
                reply({ terminal_id: tab.id });
                break;
              }
              case "account.create": {
                const created: Common_Account = {
                  ...accountTemplate,
                  label:
                    typeof frame.args.label === "string" && frame.args.label
                      ? frame.args.label
                      : accountTemplate.label,
                  sign_in: {
                    ...accountTemplate.sign_in,
                    state: "unknown",
                    source: "none",
                    method: null,
                    checked_at: null,
                  },
                };
                publishAccount(created);
                reply({ account: created, outcome: "created" });
                break;
              }
              case "account.detect":
                if (scenario.noAccounts) {
                  reply({
                    clients: [
                      {
                        client: "claude_code",
                        installed: true,
                        program: "/usr/bin/claude",
                        version: null,
                        home_variable: "CLAUDE_CONFIG_DIR",
                        default_home: "/home/owner/.claude",
                        multi_account: true,
                        checked_at: at,
                      },
                      ...(scenario.openCode
                        ? [
                            {
                              client: "open_code2",
                              installed: true,
                              program: "/usr/bin/opencode2",
                              version: null,
                              home_variable: null,
                              default_home: "/home/owner/.config/opencode",
                              multi_account: true,
                              checked_at: at,
                            },
                          ]
                        : []),
                    ],
                    candidates: [],
                  });
                } else answer(frame.id, refusal("unsupported"));
                break;
              case "account.resolve": {
                const named = scenario.fullUntil && frame.args.account_id;
                if (!scenario.noAccounts && !named) {
                  answer(frame.id, refusal("unsupported"));
                  break;
                }
                const account = accounts.find(
                  (item) =>
                    item.client === frame.args.client &&
                    (!frame.args.account_id ||
                      item.id === frame.args.account_id),
                );
                if (!account)
                  answer(
                    frame.id,
                    refusal("no_account", { client: frame.args.client }),
                  );
                else
                  reply({
                    account,
                    binding: {
                      client: account.client,
                      account_id: account.id,
                      resolved_by: "client_default",
                    },
                  });
                break;
              }
              case "account.update": {
                const saved = accounts.find(
                  (item) => item.id === frame.args.account_id,
                )!;
                const overage = frame.args.overage as Common_Account["overage"];
                publishAccount({ ...saved, overage });
                reply({
                  account: accounts.find((item) => item.id === saved.id)!,
                });
                break;
              }
              case "account.plan.get":
                reply({
                  revision: 1,
                  mode: "managed",
                  plan: { auto_move: true, allowed: [], overflow: [] },
                  roles: [],
                  limits: [],
                });
                break;
              case "account.plan.preview": {
                const respond = () => {
                  const full = scenario.fullUntil && !planNext.account_id;
                  const planned = accounts.find((item) =>
                    planNext.account_id
                      ? item.id === planNext.account_id
                      : scenario.charges
                        ? !leaves(item)
                        : !full && !item.is_default,
                  );
                  const choice =
                    planned && scenario.waitingPlanChoice
                      ? {
                          account_id: planned.id,
                          client: planned.client,
                          applies: true,
                          reason: scenario.waitingPlanChoice,
                          retry_at: null,
                        }
                      : undefined;
                  reply({
                    outcome: null,
                    active: null,
                    ...(choice ? { choice } : {}),
                    next:
                      planned && !choice
                        ? {
                            account_id: planned.id,
                            client: planned.client,
                            model: planNext.model ?? "sonnet",
                            transition: "start",
                          }
                        : null,
                    reason: planned
                      ? null
                      : full
                        ? "vendor_limit_reached"
                        : scenario.charges
                          ? "metered"
                          : "no_account_in_plan",
                    retry_at: full ? scenario.fullUntil : null,
                    limits: [],
                    auto_move: true,
                    skipped:
                      scenario.charges && !planned
                        ? accounts.map((item) => ({
                            account_id: item.id,
                            reason: leftFor(item),
                          }))
                        : [],
                  });
                };
                if (heldPreviews) heldPreviews.push(respond);
                else respond();
                break;
              }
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
                reply({
                  worktrees: projects
                    .filter((item) => item.id === frame.args.project_id)
                    .map(mainFolder),
                });
                break;
              case "project.create":
              case "agent.start":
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
                admitted.set(key, { op: frame.op, at: stamp() });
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
    accountTemplate: account,
    accounts: scenario.noAccounts
      ? []
      : [
          account,
          { ...account, id: spare, label: "Запасной", is_default: false },
        ],
    legacy,
    scenario,
  });
  await page.goto("/");
  await expect(page.locator("[data-ui-ready]")).toBeVisible();
}

function wizard(page: Page, language: "ru" | "en" = "ru") {
  const name = language === "ru" ? "Новый проект" : "New project";
  return page.getByRole("region", { name, exact: true });
}

function requests(page: Page): Promise<Request[]> {
  return page.evaluate(
    () => (window as unknown as { ADE_REQUESTS: Request[] }).ADE_REQUESTS,
  );
}

async function sent(page: Page, op: string): Promise<Request[]> {
  return (await requests(page)).filter((request) => request.op === op);
}

/** The stand-in holds a run at the scenario's step. */
async function held(page: Page) {
  await expect
    .poll(() =>
      page.evaluate(() =>
        (window as unknown as { ADE_HELD: () => boolean }).ADE_HELD(),
      ),
    )
    .toBe(true);
}

async function release(page: Page) {
  await page.evaluate(() =>
    (window as unknown as { ADE_RELEASE: () => void }).ADE_RELEASE(),
  );
}

async function drop(page: Page) {
  await page.evaluate(() =>
    (window as unknown as { ADE_DROP: () => void }).ADE_DROP(),
  );
}

/** The core is out of reach while `on`: the window's reconnects fail. */
async function offline(page: Page, on: boolean) {
  await page.evaluate(
    (value) =>
      (window as unknown as { ADE_OFFLINE: (on: boolean) => void }).ADE_OFFLINE(
        value,
      ),
    on,
  );
}

/** The window was away longer than the core's journal reaches (core-ipc 7.3). */
async function expire(page: Page) {
  await page.evaluate(() =>
    (window as unknown as { ADE_EXPIRE: () => void }).ADE_EXPIRE(),
  );
}

/** How the stand-in core holds an operation: running, succeeded or failed. */
function outcome(page: Page, opId: string): Promise<string | null> {
  return page.evaluate(
    (id) =>
      (
        window as unknown as { ADE_OUTCOME: (opId: string) => string | null }
      ).ADE_OUTCOME(id),
    opId,
  );
}

/** A reload that keeps the stand-in core as it is, like the real one would. */
async function reloadKeepingCore(page: Page) {
  await page.evaluate(() =>
    (window as unknown as { ADE_SAVE: () => void }).ADE_SAVE(),
  );
  await page.reload();
}

interface KeptDraft {
  creation?: string | null;
  approval?: { op: string; opId: string; args: unknown } | null;
  latest?: { creation: string; opId: string; approval: unknown } | null;
}

/** The wizard's draft as `sessionStorage` keeps it. */
function kept(page: Page): Promise<KeptDraft> {
  return page.evaluate(
    () =>
      JSON.parse(sessionStorage.getItem("ade.newProject") ?? "{}") as KeptDraft,
  );
}

/** The kept «Да» is exactly the request sent: its operation, id and arguments. */
async function keptAs(page: Page, request: Request | undefined) {
  expect(request?.op_id).toBeTruthy();
  const { approval } = await kept(page);
  expect(approval).toMatchObject({
    op: request?.op,
    opId: request?.op_id,
    args: request?.args,
  });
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

async function start(page: Page, language: "ru" | "en" = "ru") {
  await page.locator("[data-new-project]").click();
  await expect(wizard(page, language)).toBeVisible();
}

/** Moves inside the app, as its own links do, so the core's state stays. */
async function go(page: Page, address: string) {
  await page.evaluate((to) => {
    history.pushState(null, "", to);
    window.dispatchEvent(new PopStateEvent("popstate"));
  }, address);
}

async function next(page: Page) {
  await wizard(page)
    .getByRole("button", { name: "Далее", exact: true })
    .click();
}

async function deferCreation(box: Locator) {
  const defer = box.getByRole("button", {
    name: "Создать без запуска агента",
    exact: true,
  });
  await expect(defer).toBeEnabled();
  await defer.click();
  const create = box.getByRole("button", { name: "Да, создать", exact: true });
  await expect(create).toBeEnabled();
  await expect(box.getByText(/^Запустит «/)).toHaveCount(0);
  await create.click();
}

test("@chromium a single-agent project can be made before adding an account", async ({
  page,
}) => {
  const { button, box, field, words } = await openSingleAgent(
    page,
    "ru",
    1440,
    false,
    { noAccounts: true },
  );
  await field.fill("Start from the release notes.");
  await button(words.next).click();
  await deferCreation(box);
  await expect(page.locator("#project-title")).toHaveText("Shop");
  await expect(
    page
      .getByRole("list", { name: "Список проектов" })
      .getByRole("link", { name: "Shop", exact: true }),
  ).toBeVisible();
  expect(await createdRoles(page)).toEqual([
    expect.objectContaining({
      key: "agent",
      client: "claude_code",
      start: "later",
      introduction: "Start from the release notes.",
    }),
  ]);
  await expect(page.locator(".single-agent-card")).toContainText(
    "Ждёт запуска",
  );
  await expect(
    page.getByRole("heading", { name: "Лимиты агента", exact: true }),
  ).toHaveCount(0);
  expect(await sent(page, "agent.start")).toHaveLength(0);
});

test("@chromium a team created without an account still defers starts after Continue", async ({
  page,
}) => {
  await openCore(page, 1440, { noAccounts: true, failRegister: true });
  await start(page);
  await answer(page, { title: "Склад" });
  const box = wizard(page);
  await deferCreation(box);
  await box.getByRole("button", { name: "Повторить", exact: true }).click();
  await expect(box.getByText(/^Запустит «/)).toHaveCount(0);
  await box
    .getByRole("button", { name: "Да, продолжить", exact: true })
    .click();
  await expect(page.locator("#project-title")).toHaveText("Склад");
  const [first, continued] = await sent(page, "project.create");
  expect(first?.args.args).toMatchObject({
    roles: [
      { key: "pm", start: "later" },
      { key: "lead", start: "later" },
    ],
  });
  expect(continued?.args.continue).toBe(first?.op_id);
  for (const name of ["PM", "Development"])
    await expect(
      agentsPanel(page).getByRole("group", { name, exact: true }),
    ).toContainText("Ждёт запуска");
  for (const name of ["PM", "Development"]) {
    const row = agentsPanel(page).getByRole("group", { name, exact: true });
    await expect(
      row.getByRole("button", { name: "Добавить аккаунт", exact: true }),
    ).toBeVisible();
    await expect(row.getByRole("button", { name: /^Запустить/ })).toHaveCount(
      0,
    );
  }
  expect(await sent(page, "agent.start")).toHaveLength(0);
  await addFixtureAccount(page);
  await agentsPanel(page)
    .getByRole("button", { name: "Запустить «PM»", exact: true })
    .click();
  await expect
    .poll(async () => (await sent(page, "agent.start"))[0]?.args)
    .toMatchObject({
      role: { key: "pm", title: "PM" },
      client: "claude_code",
    });
  expect((await sent(page, "agent.start"))[0]?.args).not.toHaveProperty(
    "account_id",
  );
});

async function addFixtureAccount(page: Page, addedAccount = account) {
  await page.evaluate((added) => {
    (
      window as unknown as {
        ADE_ADD_ACCOUNT: (account: Common_Account) => void;
      }
    ).ADE_ADD_ACCOUNT(added);
  }, addedAccount);
}

/** The accounts of new projects are only full, and one outside of them is a paid key. */
const fullAccounts: Scenario = {
  waitingPlan: true,
  fullUntil: "2027-01-04T02:00:00.000Z",
};

test("@chromium a full list offers another account in the wizard and chooses none", async ({
  page,
}) => {
  await openCore(page, 1440, fullAccounts);
  await addFixtureAccount(page, {
    ...account,
    id: "01a254c3-1000-7005-8005-5eed00000a09",
    label: "Ключ",
    kind: "api_key",
    is_default: false,
  });
  await start(page);
  await answer(page, { title: "Склад" });
  const problems = wizard(page).locator(".wizard-problems");
  await expect(problems).toContainText(
    "PM сейчас не запустится: лимит аккаунтов для новых проектов закончился.",
  );
  const choice = problems.getByRole("combobox");
  await expect(choice).toContainText("Выберите аккаунт");
  await choice.click();
  await expect(problems.getByRole("option", { name: /Ключ/ })).toContainText(
    "Ключ API, оплата по использованию",
  );
  await problems.getByRole("option", { name: /Запасной/ }).click();
  await expect(problems).toHaveCount(0);
  await wizard(page)
    .getByRole("button", { name: "Да, создать", exact: true })
    .click();
  await expect(page.locator("#project-title")).toHaveText("Склад");
  expect((await createdRoles(page))[0]).toMatchObject({
    key: "pm",
    start: "now",
    account_id: spare,
  });
});

test("@chromium a project made while its accounts are full says so and starts its PM later", async ({
  page,
}) => {
  await page.clock.install({ time: new Date("2027-01-04T01:30:00.000Z") });
  await openCore(page, 1440, fullAccounts);
  await start(page);
  await answer(page, { title: "Склад" });
  await expect(wizard(page).locator(".wizard-defer")).toContainText(
    /Запустите PM на странице проекта после .+\./,
  );
  await deferCreation(wizard(page));
  await expect(page.locator("#project-title")).toHaveText("Склад");
  const row = agentsPanel(page).getByRole("group", { name: "PM", exact: true });
  await expect(row).toContainText(
    /PM не запущен: лимит аккаунтов проекта закончился\. Запустить можно после .+\./,
  );
  const press = row.getByRole("button", { name: "Запустить «PM»" });
  const choice = row.getByRole("combobox", {
    name: "Выберите аккаунт",
    exact: true,
  });
  await expect(choice).toHaveText("По порядку запуска");
  await expect(press).toBeDisabled();

  // An account of the person's own choice starts, whatever the plan says.
  await choice.click();
  await row.getByRole("option", { name: "Запасной", exact: true }).click();
  await expect(press).toBeEnabled();
  await expect(row).not.toContainText("Выберем при запуске");
  await choice.click();
  await row
    .getByRole("option", { name: "По порядку запуска", exact: true })
    .click();
  await expect(press).toBeDisabled();

  // The limit has reset: the card asks by itself, and names the account.
  await page.evaluate((id) => {
    (
      window as unknown as {
        ADE_PLAN_NEXT: (next: { account_id: string }) => void;
      }
    ).ADE_PLAN_NEXT({ account_id: id });
  }, spare);
  await page.clock.fastForward(31 * 60_000);
  await expect(row).toContainText("Аккаунт: Запасной");
  await expect(row).not.toContainText("лимит аккаунтов проекта закончился");
  await expect(row).not.toContainText("Выберем при запуске");
  expect(await sent(page, "agent.start")).toHaveLength(0);
  await press.click();
  await expect
    .poll(async () => (await sent(page, "agent.start"))[0]?.args)
    .toMatchObject({ role: { key: "pm" }, expect_account_id: spare });
});

/** An account that adehq leaves to the person. */
const charging: Common_Account = {
  ...account,
  label: "Claude 1",
  overage: "possible",
  sign_in: { ...account.sign_in, identity: "person@example.com" },
};
const tokenLine =
  "Аккаунт «Claude 1» подключён по токену, и adehq не видит, чья это подписка, поэтому не выбирает его сам. Можно запустить на нём.";
const chargeLine =
  "На аккаунте «Claude 1» возможна доплата сверх подписки, поэтому adehq не выбирает его сам. Можно запустить на нём или сначала проверить доплату.";

test("@chromium the wizard names the only account that can charge extra and starts there when asked", async ({
  page,
}) => {
  await openCore(page, 1440, {
    noAccounts: true,
    waitingPlan: true,
    charges: true,
  });
  await addFixtureAccount(page, charging);
  await start(page);
  await answer(page, { title: "Склад" });
  const problems = wizard(page).locator(".wizard-problems");
  await expect(problems).toContainText(chargeLine);
  await expect(problems).not.toContainText("нет доступного");
  await expect(problems.locator(".wizard-defer")).toContainText(
    "Запустите PM на странице проекта.",
  );
  await expect(
    problems.getByRole("button", { name: "Проверить", exact: true }),
  ).toBeVisible();
  await problems
    .getByRole("button", { name: "Запустить на «Claude 1»", exact: true })
    .click();
  await expect(problems).toHaveCount(0);
  await wizard(page)
    .getByRole("button", { name: "Да, создать", exact: true })
    .click();
  await expect(page.locator("#project-title")).toHaveText("Склад");
  expect((await createdRoles(page))[0]).toMatchObject({
    key: "pm",
    start: "now",
    account_id: work,
  });
});

for (const width of [390, 1200])
  test(
    `the wizard names the account on a token and starts there, ${width}`,
    {
      tag: "@webkit",
      annotation: {
        type: "why-widths",
        description: "the sentence wraps on the phone, and the PM reads both",
      },
    },
    async ({ page }, info) => {
      await openCore(page, width, {
        noAccounts: true,
        waitingPlan: true,
        byHand: true,
      });
      await addFixtureAccount(page, {
        ...account,
        label: "Claude 1",
        sign_in: { ...account.sign_in, method: "oauth_token" },
      });
      await start(page);
      await answer(page, { title: "Склад" });
      const problems = wizard(page).locator(".wizard-problems");
      await expect(
        problems.getByText(tokenLine, { exact: true }),
      ).toBeVisible();
      await expect(
        problems.getByRole("button", { name: "Проверить", exact: true }),
      ).toHaveCount(0);
      await capture(page, info, "token");
      await problems
        .getByRole("button", { name: "Запустить на «Claude 1»", exact: true })
        .click();
      await expect(problems).toHaveCount(0);
      await wizard(page)
        .getByRole("button", { name: "Да, создать", exact: true })
        .click();
      await expect(page.locator("#project-title")).toHaveText("Склад");
      expect((await createdRoles(page))[0]).toMatchObject({
        key: "pm",
        account_id: work,
      });
    },
  );

// An answer about extra charges does not make adehq take a token, so the card says the same after it.
for (const overage of ["unknown", "none"] as const)
  test(`@chromium a waiting PM starts on the only account by its token, extra charges ${overage}`, async ({
    page,
  }, info) => {
    await openCore(page, 1200, {
      noAccounts: true,
      waitingPlan: true,
      charges: true,
    });
    await addFixtureAccount(page, {
      ...account,
      label: "Claude 1",
      overage,
      sign_in: { ...account.sign_in, method: "oauth_token" },
    });
    await start(page);
    await answer(page, { title: "Склад" });
    // The wizard is its own case, so what it says does not hide the card.
    await expect
      .soft(wizard(page).locator(".wizard-problems"))
      .toContainText(tokenLine);
    await capture(page, info, `token-wizard-${overage}`);
    await deferCreation(wizard(page));
    await expect(page.locator("#project-title")).toHaveText("Склад");
    const row = agentsPanel(page).getByRole("group", {
      name: "PM",
      exact: true,
    });
    await expect(row.getByText(tokenLine, { exact: true })).toBeVisible();
    await expect(
      row.getByRole("button", { name: "Проверить", exact: true }),
    ).toHaveCount(0);
    await capture(page, info, `token-card-${overage}`);
    await row
      .getByRole("button", { name: "Запустить на «Claude 1»", exact: true })
      .click();
    await expect
      .poll(async () => (await sent(page, "agent.start"))[0]?.args)
      .toMatchObject({ role: { key: "pm" }, account_id: work });
  });

test("@chromium a waiting PM starts on the account that can charge extra only by its name", async ({
  page,
}) => {
  await openCore(page, 1440, {
    noAccounts: true,
    waitingPlan: true,
    charges: true,
  });
  await addFixtureAccount(page, charging);
  await start(page);
  await answer(page, { title: "Склад" });
  await deferCreation(wizard(page));
  await expect(page.locator("#project-title")).toHaveText("Склад");
  const row = agentsPanel(page).getByRole("group", { name: "PM", exact: true });
  await expect(row).toContainText(chargeLine);
  await expect(
    row.getByRole("button", { name: "Запустить «PM»", exact: true }),
  ).toHaveCount(0);

  // With a second one the person chooses by name, and nothing is chosen for them.
  await addFixtureAccount(page, {
    ...charging,
    id: spare,
    label: "Claude 2",
    is_default: false,
  });
  await expect(row).toContainText(
    "На аккаунтах «Claude 1» и «Claude 2» возможна доплата",
  );
  const startOn = row.getByRole("button", { name: /^Запустить на/ });
  await expect(startOn).toHaveCount(0);
  await row
    .getByRole("combobox", { name: "Выберите аккаунт", exact: true })
    .click();
  await row.getByRole("option", { name: "Claude 2", exact: true }).click();
  await expect(startOn).toHaveText("Запустить на «Claude 2»");
  await startOn.click();
  await expect
    .poll(async () => (await sent(page, "agent.start"))[0]?.args)
    .toMatchObject({ role: { key: "pm" }, account_id: spare });
});

test("@chromium a start form says whose account it is to start, not that none has room", async ({
  page,
}) => {
  await openCore(page, 1440, {
    noAccounts: true,
    waitingPlan: true,
    charges: true,
  });
  await addFixtureAccount(page, charging);
  await start(page);
  await answer(page, { title: "Склад" });
  await deferCreation(wizard(page));
  await expect(page.locator("#project-title")).toHaveText("Склад");
  await agentsPanel(page)
    .getByRole("button", { name: "Добавить роль", exact: true })
    .click();
  const form = page.locator(".core-role-form");
  const field = form.getByRole("combobox", { name: "Аккаунт", exact: true });
  await expect(field).toHaveText("Выберите аккаунт");
  await expect(form).toContainText(
    "На аккаунте «Claude 1» возможна доплата сверх подписки, поэтому adehq не выбирает его сам.",
  );
  await expect(form).not.toContainText("нет аккаунта с запасом");

  // Without a choice the press says at the field what is missing, and starts nobody.
  await form.getByRole("radio", { name: "Разработка", exact: true }).check();
  const press = form.getByRole("button", { name: "Запустить", exact: true });
  await press.click();
  const missing = form.getByRole("alert");
  await expect(missing).toHaveText("Выберите аккаунт.");
  await expect(field).toHaveAttribute("aria-invalid", "true");
  await expect(field).toBeFocused();
  expect(await sent(page, "agent.start")).toHaveLength(0);

  await field.click();
  await form.getByRole("option", { name: /Claude 1/ }).click();
  await expect(missing).toHaveCount(0);
  await press.click();
  await expect
    .poll(async () => (await sent(page, "agent.start"))[0]?.args)
    .toMatchObject({ account_id: work });
});

test("@chromium the check of extra charges answers for the account and frees the start", async ({
  page,
}) => {
  await openCore(page, 1440, {
    noAccounts: true,
    waitingPlan: true,
    charges: true,
  });
  await addFixtureAccount(page, charging);
  await start(page);
  await answer(page, { title: "Склад" });
  await deferCreation(wizard(page));
  await expect(page.locator("#project-title")).toHaveText("Склад");
  const row = agentsPanel(page).getByRole("group", { name: "PM", exact: true });
  const check = row.getByRole("button", { name: "Проверить", exact: true });
  const dialog = page.getByRole("dialog", {
    name: "Возможна ли доплата после лимита?",
    exact: true,
  });
  await check.click();
  await expect(
    dialog.getByRole("link", { name: "claude.ai/settings/usage" }),
  ).toHaveAttribute("href", "https://claude.ai/settings/usage");
  await expect(dialog).toContainText("person@example.com");
  const answers = dialog.getByRole("group", { name: "Claude 1", exact: true });
  await expect(answers.getByRole("radio", { name: "Возможна" })).toBeChecked();

  // Put off, nothing is saved and the focus is back where it was.
  await dialog.getByRole("button", { name: "Не сейчас", exact: true }).click();
  await expect(dialog).toHaveCount(0);
  await expect(check).toBeFocused();
  expect(await sent(page, "account.update")).toHaveLength(0);

  await check.click();
  await answers.getByRole("radio", { name: "Доплаты нет" }).check();
  await dialog
    .getByRole("button", { name: "Сохранить ответы", exact: true })
    .click();
  await expect(dialog).toHaveCount(0);
  expect((await sent(page, "account.update")).map(({ args }) => args)).toEqual([
    { account_id: work, overage: "none" },
  ]);
  await expect(row).not.toContainText("возможна доплата");
  await row
    .getByRole("button", { name: "Запустить «PM»", exact: true })
    .click();
  await expect
    .poll(async () => (await sent(page, "agent.start"))[0]?.args)
    .toMatchObject({ role: { key: "pm" }, expect_account_id: work });
});

test("@chromium a saved single agent starts from its project after adding an account", async ({
  page,
}) => {
  await openCore(page, 1440, { noAccounts: true, waitingSingle: true });
  await page
    .getByRole("list", { name: "Список проектов" })
    .getByRole("link", { name: "Waiting", exact: true })
    .click();
  const card = page.locator(".single-agent-card");
  const addAccount = card.getByRole("button", {
    name: "Добавить аккаунт",
    exact: true,
  });
  await expect(addAccount).toBeVisible();
  await expect(card).toContainText("Sonnet");
  await addAccount.click();
  await expect(card.locator(".wizard-setup")).toBeVisible();
  await addFixtureAccount(page);
  await expect(card.locator(".wizard-setup")).toHaveCount(0);
  await card
    .getByRole("button", { name: "Запустить «Agent»", exact: true })
    .click();
  await expect
    .poll(async () => (await sent(page, "agent.start")).length)
    .toBe(1);
  const [launch] = await sent(page, "agent.start");
  expect(launch?.args).toMatchObject({
    role: { key: "agent", title: "Agent" },
    client: "claude_code",
    model: "sonnet",
  });
  expect(launch?.args).not.toHaveProperty("account_id");
  expect(launch?.args).not.toHaveProperty("prompt");
});

for (const launch of ["default", "picked", "plan"] as const) {
  test(`@chromium the saved agent's ${launch} account keeps its launch semantics`, async ({
    page,
  }) => {
    await openCore(page, 1440, {
      noAccounts: true,
      waitingSingle: true,
      waitingPlan: launch === "plan",
    });
    await page
      .getByRole("list", { name: "Список проектов" })
      .getByRole("link", { name: "Waiting", exact: true })
      .click();
    await addFixtureAccount(page);
    if (launch !== "default")
      await addFixtureAccount(page, {
        ...account,
        id: spare,
        label: "Запасной",
        is_default: false,
      });
    const card = page.locator(".single-agent-card");
    if (launch === "picked") {
      const choice = card.getByRole("combobox", {
        name: "Выберите аккаунт",
        exact: true,
      });
      await expect(choice).toBeVisible();
      await choice.click();
      await card.getByRole("option", { name: "Запасной", exact: true }).click();
    }
    if (launch !== "plan")
      await expect(card.locator(".saved-role-start")).toContainText(
        `Начнётся на «${launch === "picked" ? "Запасной" : account.label}»`,
      );
    await card
      .getByRole("button", { name: "Запустить «Agent»", exact: true })
      .click();
    await expect
      .poll(async () => (await sent(page, "agent.start")).length)
      .toBe(1);
    const [started] = await sent(page, "agent.start");
    if (launch === "plan") {
      expect(started?.args.expect_account_id).toBe(spare);
      expect(started?.args).not.toHaveProperty("account_id");
    } else if (launch === "picked") {
      expect(started?.args.account_id).toBe(spare);
      expect(started?.args.expect_account_id).toBe(spare);
    } else {
      expect(started?.args).not.toHaveProperty("account_id");
      expect(started?.args.expect_account_id).toBe(account.id);
    }
  });
}

async function openWaitingAgent(
  page: Page,
  width: number,
  scenario: Scenario = {},
) {
  await openCore(page, width, {
    noAccounts: true,
    waitingSingle: true,
    ...scenario,
  });
  await page
    .getByRole("list", { name: "Список проектов" })
    .getByRole("link", { name: "Waiting", exact: true })
    .click();
  return page.locator(".single-agent-card");
}

async function createWaitingAccount(page: Page, width: number) {
  const card = await openWaitingAgent(page, width);
  await card
    .getByRole("button", { name: "Добавить аккаунт", exact: true })
    .click();
  const setup = card.getByRole("region", { name: "Аккаунты Claude Code" });
  await setup
    .getByRole("button", { name: "Новый аккаунт", exact: true })
    .click();
  await setup.getByRole("button", { name: "Создать", exact: true }).click();
  // Wait for the account resolution after the core has published account.added.
  const start = card.getByRole("button", {
    name: "Запустить «Agent»",
    exact: true,
  });
  await expect(
    card
      .locator(".saved-role-start")
      .getByText("Остался вход в аккаунт.", { exact: true })
      .first(),
  ).toBeVisible();
  await expect(start).toHaveCount(0);
  return { setup, start };
}

test("@chromium a newly created account keeps sign-in open until the core confirms it", async ({
  page,
}) => {
  const { setup, start } = await createWaitingAccount(page, 1440);
  expect(await sent(page, "account.create")).toHaveLength(1);
  await expect(
    setup.getByRole("button", { name: "Войти", exact: true }),
  ).toBeVisible();
  await addFixtureAccount(page);
  await expect(setup).toHaveCount(0);
  await expect(start).toBeEnabled();
});

test("@chromium an account just added for a waiting role is signed in before it starts", async ({
  page,
}) => {
  await openCore(page, 1440, { noAccounts: true });
  await start(page);
  await answer(page, { title: "Склад" });
  await deferCreation(wizard(page));
  await expect(page.locator("#project-title")).toHaveText("Склад");
  const role = (name: string) =>
    agentsPanel(page).getByRole("group", { name, exact: true });
  const setup = role("Development").locator(".wizard-setup");
  await role("Development")
    .getByRole("button", { name: "Добавить аккаунт", exact: true })
    .click();
  await setup
    .getByRole("button", { name: "Новый аккаунт", exact: true })
    .click();
  await setup.getByRole("button", { name: "Создать", exact: true }).click();
  const asksToSignIn = async () => {
    for (const name of ["PM", "Development"]) {
      const card = role(name).locator(".saved-role-start");
      await expect(card.locator(":scope > p")).toHaveText(
        "Остался вход в аккаунт.",
      );
      await expect(card.locator(":scope > button")).toHaveText("Войти");
      await expect(
        role(name).getByRole("button", { name: /^Запустить/ }),
      ).toHaveCount(0);
    }
  };
  await asksToSignIn();
  await setup.getByRole("button", { name: "Закрыть", exact: true }).click();
  await expect(setup).toHaveCount(0);
  await asksToSignIn();
  // The card's own button leads back to the sign-in.
  await role("PM")
    .locator(".saved-role-start")
    .getByRole("button", { name: "Войти", exact: true })
    .click();
  await expect(role("PM").locator(".wizard-setup")).toBeVisible();
  await addFixtureAccount(page);
  for (const name of ["PM", "Development"])
    await expect(
      role(name).getByRole("button", {
        name: `Запустить «${name}»`,
        exact: true,
      }),
    ).toBeEnabled();
});

test("@chromium a sign-in that ends with no answer gives the start back", async ({
  page,
}) => {
  const { setup, start } = await createWaitingAccount(page, 1440);
  await setup.getByRole("button", { name: "Войти", exact: true }).click();
  await expect
    .poll(async () => (await sent(page, "account.sign_in")).length)
    .toBe(1);
  await expect(start).toHaveCount(0);
  // The tab ends and the client says nothing: the account stays unchecked.
  await page.evaluate(() =>
    (window as unknown as { ADE_END_SIGN_IN: () => void }).ADE_END_SIGN_IN(),
  );
  await expect(start).toBeEnabled();
  await setup.getByRole("button", { name: "Закрыть", exact: true }).click();
  await expect(start).toBeEnabled();
});

test("@chromium a closed sign-in tab gives the start back while the client is silent", async ({
  page,
}) => {
  const { setup, start } = await createWaitingAccount(page, 1440);
  await setup.getByRole("button", { name: "Войти", exact: true }).click();
  // The page's list has the tab: the panel shows its terminal.
  const tab = setup.getByRole("heading", { name: /^Терминал входа: / });
  await expect(tab).toBeVisible();
  await expect(start).toHaveCount(0);
  await page.evaluate(() =>
    (
      window as unknown as { ADE_CLOSE_SIGN_IN: () => void }
    ).ADE_CLOSE_SIGN_IN(),
  );
  await expect(tab).toHaveCount(0);
  await expect(start).toBeEnabled();
});

test("@chromium a confirmed sign-out keeps the sign-in after its tab has ended", async ({
  page,
}) => {
  const { setup, start } = await createWaitingAccount(page, 1440);
  await setup.getByRole("button", { name: "Войти", exact: true }).click();
  const running = setup.getByText("Завершите вход в браузере.", {
    exact: true,
  });
  await expect(running).toBeVisible();
  await addFixtureAccount(page, {
    ...account,
    sign_in: { ...account.sign_in, state: "signed_out" },
  });
  await page.evaluate(() =>
    (window as unknown as { ADE_END_SIGN_IN: () => void }).ADE_END_SIGN_IN(),
  );
  await expect(running).toHaveCount(0);
  await expect(page.locator(".saved-role-start > button")).toHaveText("Войти");
  await expect(start).toHaveCount(0);
});

test(
  "ADE-913 a saved role offers one action through sign-out and sign-in",
  { tag: "@nightly-webkit" },
  async ({ page }) => {
    const { setup, start } = await createWaitingAccount(page, 1440);
    const card = page.locator(".single-agent-card .saved-role-start");
    const action = card.locator(":scope > button");
    await card.evaluate((card) => {
      const duplicates: string[][] = [];
      const observer = new MutationObserver(() => {
        const labels = Array.from(
          card.querySelectorAll(":scope > button"),
          (button) => button.textContent ?? "",
        );
        if (labels.length > 1) duplicates.push(labels);
      });
      observer.observe(card, { childList: true, subtree: true });
      Reflect.set(window, "ADE_913_DUPLICATES", duplicates);
    });
    const onlyAction = async (label: string) => {
      await expect(action).toHaveCount(1);
      await expect(action).toHaveText(label);
      expect(
        await page.evaluate(() => Reflect.get(window, "ADE_913_DUPLICATES")),
      ).toEqual([]);
    };
    await onlyAction("Войти");
    await setup.getByRole("button", { name: "Войти", exact: true }).click();
    const running = setup.getByText("Завершите вход в браузере.", {
      exact: true,
    });
    await expect(running).toBeVisible();
    await onlyAction("Войти");
    await addFixtureAccount(page, {
      ...account,
      sign_in: { ...account.sign_in, state: "signed_out" },
    });
    await onlyAction("Войти");
    await page.evaluate(() =>
      (window as unknown as { ADE_END_SIGN_IN: () => void }).ADE_END_SIGN_IN(),
    );
    await expect(running).toHaveCount(0);
    await onlyAction("Войти");
    await addFixtureAccount(page);
    await expect(start).toBeEnabled();
    await onlyAction("Запустить");
  },
);

for (const device of ["mouse", "touch"] as const) {
  test(
    `ADE-913 a ${device} press on Sign in does not Start when the account becomes ready`,
    { tag: device === "mouse" ? "@nightly-webkit" : "@chromium" },
    async ({ browserName, page }) => {
      // Chromium also delivers a real click at the end of the CDP touch gesture.
      const { setup, start } = await createWaitingAccount(page, 1440);
      const action = page.locator(
        ".single-agent-card .saved-role-start > button",
      );
      await expect(action).toHaveText("Войти");
      await action.scrollIntoViewIfNeeded();
      const point = await action.evaluate((button) => {
        const card = button.closest(".saved-role-start")!;
        const layout = getComputedStyle(card);
        const control = getComputedStyle(button);
        if (layout.display !== "grid" || control.visibility !== "visible")
          throw new Error("The saved card action is not visible in its grid");
        const { x, y, width, height } = button.getBoundingClientRect();
        window.addEventListener(
          "pointerup",
          () => Reflect.set(window, "ADE_913_SIGN_IN_POINTER_UP", true),
          { capture: true, once: true },
        );
        button.addEventListener(
          "click",
          () => Reflect.set(window, "ADE_913_SIGN_IN_CLICK", true),
          { once: true },
        );
        return { x: Math.round(x + width / 2), y: Math.round(y + height / 2) };
      });
      const touch =
        device === "touch"
          ? await page.context().newCDPSession(page)
          : undefined;
      if (touch)
        await touch.send("Input.dispatchTouchEvent", {
          type: "touchStart",
          touchPoints: [point],
        });
      else {
        await page.mouse.move(point.x, point.y);
        await page.mouse.down();
      }
      await addFixtureAccount(page);
      await expect(setup).toHaveCount(0);
      if (touch)
        await touch.send("Input.dispatchTouchEvent", {
          type: "touchEnd",
          touchPoints: [],
        });
      else await page.mouse.up();
      await expect
        .poll(() =>
          page.evaluate(() =>
            Reflect.get(window, "ADE_913_SIGN_IN_POINTER_UP"),
          ),
        )
        .toBe(true);
      if (browserName === "chromium")
        await expect
          .poll(() =>
            page.evaluate(() => Reflect.get(window, "ADE_913_SIGN_IN_CLICK")),
          )
          .toBe(true);
      expect(await sent(page, "agent.start")).toEqual([]);
      await expect(start).toBeEnabled();
      expect(await sent(page, "agent.start")).toEqual([]);
    },
  );
}

test("@chromium an account nobody has checked starts as before", async ({
  page,
}) => {
  const card = await openWaitingAgent(page, 1440);
  await card
    .getByRole("button", { name: "Добавить аккаунт", exact: true })
    .click();
  const setup = card.getByRole("region", { name: "Аккаунты Claude Code" });
  await setup.getByRole("button", { name: "Закрыть", exact: true }).click();
  await expect(setup).toHaveCount(0);
  // Added elsewhere, not from this card's panel.
  await addFixtureAccount(page, {
    ...account,
    sign_in: {
      ...account.sign_in,
      state: "unknown",
      source: "none",
      method: null,
      checked_at: null,
    },
  });
  await expect(
    card.getByRole("button", { name: "Запустить «Agent»", exact: true }),
  ).toBeEnabled();
});

test("@chromium a blocked saved account in the plan asks for sign-in", async ({
  page,
}) => {
  const card = await openWaitingAgent(page, 1440, {
    waitingPlan: true,
    waitingPlanChoice: "signed_out",
  });
  await addFixtureAccount(page);
  await addFixtureAccount(page, {
    ...account,
    id: spare,
    label: "Запасной",
    is_default: false,
    sign_in: { ...account.sign_in, state: "signed_out" },
  });
  await expect(card).toContainText("В аккаунте не выполнен вход");
  await expect(
    card.getByRole("button", { name: "Запустить «Agent»", exact: true }),
  ).toHaveCount(0);
  await card.getByRole("button", { name: "Войти", exact: true }).click();
  await expect(
    card.getByRole("region", { name: "Аккаунты Claude Code" }),
  ).toBeVisible();
});

test("@chromium an empty account plan lets the person pick the only account", async ({
  page,
}) => {
  const card = await openWaitingAgent(page, 1440, { waitingPlan: true });
  await addFixtureAccount(page);
  await card
    .getByRole("combobox", { name: "Выберите аккаунт", exact: true })
    .click();
  await card.getByRole("option", { name: account.label, exact: true }).click();
  await card
    .getByRole("button", { name: "Запустить «Agent»", exact: true })
    .click();
  await expect
    .poll(async () => (await sent(page, "agent.start"))[0]?.args.account_id)
    .toBe(work);
});

test("@chromium each waiting role of a team asks for a missing account, then starts", async ({
  page,
}) => {
  await openCore(page, 1440, { noAccounts: true });
  await start(page);
  await answer(page, { title: "Склад" });
  await deferCreation(wizard(page));
  await expect(page.locator("#project-title")).toHaveText("Склад");
  const role = (name: string) =>
    agentsPanel(page).getByRole("group", { name, exact: true });
  const add = (name: string) =>
    role(name).getByRole("button", { name: "Добавить аккаунт", exact: true });
  for (const name of ["PM", "Development"]) {
    await expect(add(name)).toBeVisible();
    await expect(
      role(name).getByRole("button", { name: /^Запустить/ }),
    ).toHaveCount(0);
  }
  const setup = role("Development").locator(".wizard-setup");
  await add("Development").click();
  await expect(setup).toBeVisible();
  await addFixtureAccount(page);
  await expect(setup).toHaveCount(0);
  for (const name of ["PM", "Development"])
    await expect(
      role(name).getByRole("button", {
        name: `Запустить «${name}»`,
        exact: true,
      }),
    ).toBeEnabled();
  await role("Development")
    .getByRole("button", { name: "Запустить «Development»", exact: true })
    .click();
  await expect
    .poll(async () => (await sent(page, "agent.start"))[0]?.args)
    .toMatchObject({
      role: { key: "lead", title: "Development" },
      client: "claude_code",
    });
  expect((await sent(page, "agent.start"))[0]?.args).not.toHaveProperty(
    "account_id",
  );
});

test("@chromium a waiting role the plan gives another client's account keeps its start", async ({
  page,
}) => {
  await openCore(page, 1440, { noAccounts: true, waitingPlan: true });
  // The stand-in plan names the account that is not a default, of any client.
  await addFixtureAccount(page, {
    ...account,
    id: spare,
    client: "codex",
    sign_in: { ...account.sign_in, method: "chatgpt" },
    label: "Codex из плана",
    is_default: false,
  });
  await start(page);
  await answer(page, { title: "Склад" });
  await deferCreation(wizard(page));
  await expect(page.locator("#project-title")).toHaveText("Склад");
  const lead = agentsPanel(page).getByRole("group", {
    name: "Development",
    exact: true,
  });
  await expect(lead).toContainText("Codex из плана");
  await expect(
    lead.getByRole("button", { name: "Запустить «Development»", exact: true }),
  ).toBeEnabled();
  await expect(
    lead.getByRole("button", { name: "Добавить аккаунт", exact: true }),
  ).toHaveCount(0);
});

test("@chromium no account list is offered before the plan has answered", async ({
  page,
}) => {
  const card = await openWaitingAgent(page, 1440, {
    waitingPlan: true,
    holdPreviews: true,
  });
  const add = card.getByRole("button", {
    name: "Добавить аккаунт",
    exact: true,
  });
  await expect(add).toBeVisible();
  await addFixtureAccount(page);
  // The card has the account once it no longer asks for one.
  await expect(add).toHaveCount(0);
  await expect
    .poll(async () => (await sent(page, "account.plan.preview")).length)
    .toBeGreaterThan(0);
  const list = card.getByRole("combobox", {
    name: "Выберите аккаунт",
    exact: true,
  });
  await expect(list).toHaveCount(0);
  await page.evaluate(() =>
    (
      window as unknown as { ADE_ANSWER_PREVIEWS: () => void }
    ).ADE_ANSWER_PREVIEWS(),
  );
  await expect(list).toBeVisible();
});

test("@webkit the repositories card's hide button holds its word", async ({
  context,
}) => {
  // The heading beside it wraps by the language and the window's width.
  for (const { width, height, language } of [
    { width: 800, height: 600, language: "ru" },
    { width: 800, height: 600, language: "en" },
    { width: 1440, height: 900, language: "ru" },
    { width: 1440, height: 900, language: "en" },
  ] as const) {
    const page = await context.newPage();
    const { button, words } = await openSingleAgent(
      page,
      language,
      width,
      false,
      { noAccounts: true, desktopFrame: width === 800 },
    );
    await page.setViewportSize({ width, height });
    await button(words.next).click();
    await button(
      language === "ru"
        ? "Создать без запуска агента"
        : "Create without starting the agent",
    ).click();
    await button(words.create).click();
    await expect(page.locator("#project-title")).toHaveText("Shop");
    const hide = page.locator(".first-run-heading button");
    await expect(hide).toHaveText(language === "ru" ? "Скрыть" : "Hide");
    // How far the word reaches into the button's padding or past it.
    const spill = await hide.evaluate(async (element) => {
      await document.fonts.ready;
      const range = document.createRange();
      range.selectNodeContents(element);
      const word = range.getBoundingClientRect();
      const box = element.getBoundingClientRect();
      const style = getComputedStyle(element);
      return Math.max(
        box.left + parseFloat(style.paddingLeft) - word.left,
        word.right - (box.right - parseFloat(style.paddingRight)),
      );
    });
    expect.soft(spill, `${language} ${width}x${height}`).toBeLessThan(2);
    await page.close();
  }
});

test("@chromium browser Back from a deferred plan lets the new agent start at creation", async ({
  page,
}) => {
  const { button, words, chooseClient } = await openSingleAgent(
    page,
    "ru",
    1440,
    false,
    { noAccounts: true },
  );
  await addFixtureAccount(page, {
    ...account,
    client: "codex",
    sign_in: { ...account.sign_in, method: "chatgpt" },
    label: "Codex",
  });
  await button(words.next).click();
  await button("Создать без запуска агента").click();
  await expect(button(words.create)).toBeEnabled();
  await page.goBack();
  await button(words.setUp(agentWords.ru.agent)).click();
  await chooseClient("Codex");
  await button(words.next).click();
  await button(words.create).click();
  await expect(page.locator("#project-title")).toHaveText("Shop");
  expect(await createdRoles(page)).toMatchObject([
    { client: "codex", start: "now" },
  ]);
});

test("@chromium the wizard chooses an existing folder and keeps it when the dialog is closed", async ({
  page,
}) => {
  const folder = "/home/owner/project/Keep this folder";
  await openCore(page, 1440, { desktopFolder: folder });
  await start(page);
  const box = wizard(page);
  await box.getByLabel("Название", { exact: true }).fill("Keep this folder");
  await next(page);
  await box.getByRole("radio", { name: /Уже есть репозиторий/ }).check();
  const choose = box.getByRole("button", { name: "Выбрать…", exact: true });
  const path = box.getByLabel("Папка репозитория", { exact: true });
  await choose.click();
  await expect(path).toHaveValue(folder);
  await choose.click();
  await expect(path).toHaveValue(folder);
  await path.fill("/home/owner/project/typed");
  await next(page);
  await next(page);
  await expect
    .poll(async () => (await sent(page, "project.plan")).at(-1)?.args.args)
    .toMatchObject({
      code: { kind: "folder", path: "/home/owner/project/typed" },
    });
});

test("@chromium a folder dialog error stays beside the typed path", async ({
  page,
}) => {
  await openCore(page, 1440, { desktopFolderError: true });
  await start(page);
  const box = wizard(page);
  await box.getByLabel("Название", { exact: true }).fill("Typed folder");
  await next(page);
  await box.getByRole("radio", { name: /Уже есть репозиторий/ }).check();
  const path = box.getByLabel("Папка репозитория", { exact: true });
  await path.fill("/home/owner/project/typed");
  await box.getByRole("button", { name: "Выбрать…", exact: true }).click();
  const error = "Не удалось открыть окно выбора файла.";
  await expect(box.getByRole("alert").filter({ hasText: error })).toBeVisible();
  await expect(path).toHaveValue("/home/owner/project/typed");
  await expect(path).toHaveAccessibleDescription(error);
  await path.fill("/home/owner/project/new-path");
  await expect(box.getByText(error, { exact: true })).toHaveCount(0);
});

// The PM needs the same state at these sizes and in both interface languages.
for (const { width, height, language, desktopFrame } of [
  { width: 1440, height: 900, language: "ru", desktopFrame: false },
  { width: 390, height: 844, language: "ru", desktopFrame: false },
  { width: 800, height: 600, language: "ru", desktopFrame: true },
  { width: 1440, height: 900, language: "en", desktopFrame: false },
] as const) {
  test(`@webkit the deferred plan can be reviewed from the keyboard and fits the project frames, ${language} at ${width}x${height}`, async ({
    context,
  }, info) => {
    const page = await context.newPage();
    const { button, box, words } = await openSingleAgent(
      page,
      language,
      width,
      false,
      { noAccounts: true, desktopFrame },
    );
    await page.setViewportSize({ width, height });
    const defer = button(
      language === "ru"
        ? "Создать без запуска агента"
        : "Create without starting the agent",
    );
    const frame = async (stage: string) => {
      await page.evaluate(async () => {
        await document.fonts.ready;
      });
      expect
        .soft(
          await horizontalOverflow(page),
          `${stage} ${language} ${width}x${height}`,
        )
        .toEqual([]);
      await shot(page, {
        path: info.outputPath(
          `ade-767-${language}-${width}x${height}-${stage}.png`,
        ),
        animations: "disabled",
      });
    };
    await button(words.next).click();
    await expect(defer).toBeVisible();
    await box.locator(".wizard-problems").scrollIntoViewIfNeeded();
    await expect(box.locator(".wizard-defer p")).toBeInViewport({ ratio: 1 });
    await frame("plan");
    await defer.press("Enter");
    const create = button(language === "ru" ? "Да, создать" : "Yes, create");
    await expect(create).toBeEnabled();
    await expect(box.locator(".wizard-writes h4")).toBeFocused();
    await create.click();
    await expect(page.locator("#project-title")).toHaveText("Shop");
    const setup = page.locator(".single-agent-card").getByRole("button", {
      name: language === "ru" ? "Добавить аккаунт" : "Add an account",
      exact: true,
    });
    await expect(setup).toBeVisible();
    await setup.scrollIntoViewIfNeeded();
    await frame("project");
    await page.close();
  });
}

/** The first three steps with their answers, up to the plan. */
async function answer(
  page: Page,
  options: {
    title: string;
    folder?: string;
    mode?: "Команда" | "Один агент";
    /** A repository folder for «Уже есть репозиторий». */
    existing?: string;
    cloneUrl?: string;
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
  ).toBeEnabled();
  if (options.shots && !options.cloneUrl)
    await capture(page, options.shots, "2-code");
  const existing =
    options.folder === "nasledie" ? legacy.path : options.existing;
  if (existing) {
    await box.getByRole("radio", { name: /Уже есть репозиторий/ }).check();
    const path = box.getByLabel("Папка репозитория", { exact: true });
    await expect(path).toHaveValue("/home/owner/project/");
    await path.fill(existing);
  }
  if (options.cloneUrl) {
    await box.getByRole("radio", { name: /Клонировать по ссылке/ }).check();
    await box
      .getByLabel("Ссылка на репозиторий", { exact: true })
      .fill(options.cloneUrl);
    expect(
      await page.evaluate(() => sessionStorage.getItem("ade.newProject")),
    ).not.toContain(options.cloneUrl);
    if (options.shots) await capture(page, options.shots, "clone-2-code");
  }
  await next(page);
  await expect(
    box.getByRole("heading", { name: "Кто будет в команде?" }),
  ).toBeVisible();
  if (options.mode === "Один агент")
    await box.getByRole("radio", { name: /Один агент/ }).check();
  if (options.shots && !options.cloneUrl)
    await capture(page, options.shots, "3-agents");
  await next(page);
  await expect(
    box.getByRole("heading", { name: "Что сделает adehq" }),
  ).toBeVisible();
}

for (const width of [390, 1440]) {
  test(`a project cloned from a URL at ${width}px`, async ({ page }, info) => {
    await openCore(page, width, { holdAt: { step: "repository", run: 1 } });
    await start(page);
    const url = "https://git.example.org/team/sample.git";
    await answer(page, { title: "Каталог", cloneUrl: url, shots: info });
    const box = wizard(page);
    await expect(
      box.getByText(`Клонирует ${url} в /home/owner/project/katalog`, {
        exact: true,
      }),
    ).toBeVisible();
    await expect(box.getByText(/Сделает пустой первый коммит/)).toHaveCount(0);
    await capture(page, info, "clone-4-plan");
    await box.getByRole("button", { name: "Да, создать", exact: true }).click();
    await held(page);
    const [create] = await sent(page, "project.create");
    expect(create?.args).toMatchObject({
      args: { key: "katalog", code: { kind: "clone", url } },
    });
    await keptAs(page, create);
    await expect(
      box.getByText("Клонирование репозитория", { exact: true }),
    ).toBeVisible();
    await capture(page, info, "clone-5-progress");
    await release(page);
    await teamCreated(page);
    await capture(page, info, "clone-6-agents");
  });
}

test("a timed-out clone offers a terminal hint and folder recovery", async ({
  page,
}) => {
  await openCore(page, 390, { cloneDeadline: true });
  await start(page);
  await answer(page, {
    title: "Каталог",
    cloneUrl: "https://git.example.org/team/sample.git",
  });
  const box = wizard(page);
  await box.getByRole("button", { name: "Да, создать", exact: true }).click();
  const failure = box.locator(".wizard-failure");
  await expect(failure).toContainText(
    "Клонируйте репозиторий во вкладке терминала, затем выберите его папку.",
  );
  await expect(
    failure.getByRole("button", { name: "Повторить", exact: true }),
  ).toBeVisible();
  await expect(
    failure.getByRole("button", {
      name: "Открыть как существующую папку",
      exact: true,
    }),
  ).toBeVisible();
});

function agentsPanel(page: Page) {
  return page.getByRole("tabpanel", { name: "Агенты", exact: true });
}

async function teamCreated(page: Page) {
  const panel = agentsPanel(page);
  await expect(panel).toBeVisible();
  await expect(
    panel.getByRole("button", { name: "PM", exact: true }),
  ).toContainText("Работает");
  await expect(
    panel.getByRole("group", { name: "Development", exact: true }),
  ).toContainText("Ждёт запуска");
}

for (const width of [320, 390, 1440]) {
  test(`a team project through the four steps at ${width}px`, async ({
    page,
  }, info) => {
    await openCore(page, width, { holdAt: { step: "register", run: 1 } });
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
        /PM: Claude Code, модель по умолчанию, Рабочий, запустится сразу/,
      ),
    ).toBeVisible();
    await expect(box.getByText(/Development: .*ждёт запуска/)).toBeVisible();
    await capture(page, info, "4-plan");
    await box.getByRole("button", { name: "Да, создать", exact: true }).click();
    await expect(
      box.getByRole("heading", { name: "Создаём проект" }),
    ).toBeVisible();
    await held(page);
    // «Да» is in the draft as sent before the core answers (projects.md 6).
    const [create] = await sent(page, "project.create");
    await keptAs(page, create);
    expect((await kept(page)).creation).toBe(create?.op_id);
    // The creation can be cancelled while it runs (projects.md 7.4).
    await expect(
      box.getByRole("button", { name: "Отменить создание", exact: true }),
    ).toBeEnabled();
    await capture(page, info, "5-progress");
    await release(page);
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
  await openCore(page, 1440, {
    failStart: "signed_out",
    holdAt: { step: "start", run: 2 },
  });
  await start(page);
  await answer(page, { title: "Склад" });
  const box = wizard(page);
  await box.getByRole("button", { name: "Да, создать", exact: true }).click();
  const failure = box.locator(".wizard-failure");
  await expect(failure).toContainText("«PM» не запущен");
  await expect(failure).toContainText("В аккаунте не выполнен вход", quick);
  // After signing in from Settings, «Повторить» continues (projects.md 7.2).
  await expect(
    failure.getByRole("button", { name: "Повторить", exact: true }),
  ).toBeVisible(quick);
  await capture(page, info, "start-failed");
  await failure.getByRole("button", { name: "Выбрать аккаунт" }).click();
  const picker = box.getByRole("combobox", { name: "Аккаунт для «PM»" });
  await expect(picker).toBeFocused();
  await picker.click();
  await page.getByRole("option", { name: /Запасной/ }).click();
  await expect(box.getByText(/PM: .*Запасной/)).toBeVisible();
  await expect(box.getByText("сделано").first()).toBeVisible();
  await capture(page, info, "start-choose");
  await box.getByRole("button", { name: "Да, запустить", exact: true }).click();
  await held(page);
  const [choose] = await sent(page, "project.create_choose_account");
  await keptAs(page, choose);
  await release(page);
  await teamCreated(page);
  const [create] = await sent(page, "project.create");
  expect(choose?.args).toMatchObject({
    creation_id: create?.op_id,
    key: "pm",
    account_id: spare,
  });
  expect(choose?.op_id).not.toBe(create?.op_id);
});

test("a retry after a failed step ends done, its answer lost with the connection", async ({
  page,
}, info) => {
  await openCore(page, 1440, {
    failRegister: true,
    holdAt: { step: "register", run: 2 },
  });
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
  await held(page);
  const [first, approved] = await sent(page, "project.create");
  expect(approved?.args).toMatchObject({ continue: first?.op_id });
  await keptAs(page, approved);
  // The connection drops before the answer, and the continue ends meanwhile:
  // after the reconnect the kept «Да» goes again and gets its stored outcome.
  await drop(page);
  await release(page);
  await teamCreated(page);
  const creates = await sent(page, "project.create");
  expect(creates.length).toBeGreaterThanOrEqual(3);
  for (const again of creates.slice(2)) {
    expect(again.op_id).toBe(approved?.op_id);
    expect(again.args).toEqual(approved?.args);
  }
  expect((await kept(page)).approval ?? null).toBeNull();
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
      /Agent: Claude Code, модель по умолчанию, Рабочий, запустится сразу/,
    ),
  ).toBeVisible();
  await expect(box.getByText(/Development/)).toHaveCount(0);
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

test("the browser's back and a lost connection keep the approved creation", async ({
  page,
}, info) => {
  await openCore(page, 1440, { holdAt: { step: "register", run: 1 } });
  await start(page);
  await answer(page, { title: "Связь" });
  const box = wizard(page);
  await box.getByRole("button", { name: "Да, создать", exact: true }).click();
  await held(page);
  const [create] = await sent(page, "project.create");
  await keptAs(page, create);
  // Back to «Агенты» while the creation runs shows its progress instead:
  // the answers it was approved with cannot be edited (projects.md 6).
  await page.goBack();
  await expect(
    box.getByRole("heading", { name: "Создаём проект" }),
  ).toBeVisible();
  await expect(
    box.getByRole("heading", { name: "Кто будет в команде?" }),
  ).toHaveCount(0);
  await expect(box.getByRole("button", { name: "Настроить: PM" })).toHaveCount(
    0,
  );
  await capture(page, info, "back-during-run");
  // The answer is lost with the connection and the creation ends meanwhile.
  await drop(page);
  await release(page);
  await teamCreated(page);
  const creates = await sent(page, "project.create");
  expect(creates.length).toBeGreaterThanOrEqual(2);
  for (const again of creates) {
    expect(again.op_id).toBe(create?.op_id);
    expect(again.args).toEqual(create?.args);
  }
});

test("a creation opened from the Projects row learns its end from the core once its journal has moved on", async ({
  page,
}) => {
  await openCore(page, 1440, { holdAt: { step: "register", run: 1 } });
  await start(page);
  await answer(page, { title: "Ряд" });
  const box = wizard(page);
  await box.getByRole("button", { name: "Да, создать", exact: true }).click();
  await held(page);
  const [create] = await sent(page, "project.create");
  // Leaving the wizard keeps the creation running; its row opens it again,
  // with no «Да» of this window to send.
  await box
    .getByRole("button", { name: "Отмена", exact: true })
    .first()
    .click();
  const row = page
    .getByRole("region", { name: "Новые проекты" })
    .getByRole("button", { name: /Ряд/ });
  await expect(row).toContainText("Создаётся");
  await row.click();
  await expect(
    box.getByRole("heading", { name: "Создаём проект" }),
  ).toBeVisible();
  expect((await kept(page)).approval ?? null).toBeNull();
  // It ends while the core is out of reach, and the window stays away longer
  // than the journal reaches: the resume gets a snapshot, the list sent
  // again leaves the creation out, and the core's stored outcome of its
  // operation opens the project.
  await offline(page, true);
  await drop(page);
  await release(page);
  await expect.poll(() => outcome(page, create?.op_id ?? "")).toBe("succeeded");
  await expire(page);
  const beforeReconnect = (await requests(page)).length;
  await offline(page, false);
  await teamCreated(page);
  const reconnected = (await requests(page)).slice(beforeReconnect);
  const subscriptions = reconnected.filter(
    ({ op }) => op === "events.subscribe",
  );
  expect(subscriptions.map(({ args }) => args)).toEqual([
    expect.objectContaining({ cursor: expect.objectContaining({ epoch }) }),
    expect.objectContaining({ snapshot: true }),
  ]);
  const asked = reconnected.filter(({ op }) => op === "operation.get");
  expect(asked.map((request) => request.args)).toContainEqual({
    op_id: create?.op_id,
  });
});

test("a creation opened from Projects during its second operation ends right after a reload", async ({
  page,
}) => {
  await openCore(page, 1440, {
    failRegister: true,
    holdAt: { step: "register", run: 2 },
  });
  await start(page);
  await answer(page, { title: "Склад" });
  const box = wizard(page);
  await box.getByRole("button", { name: "Да, создать", exact: true }).click();
  const failure = box.locator(".wizard-failure");
  await expect(failure).toContainText("Проект не добавлен в список");
  await failure.getByRole("button", { name: "Повторить", exact: true }).click();
  await box
    .getByRole("button", { name: "Да, продолжить", exact: true })
    .click();
  await held(page);
  const [first, resumed] = await sent(page, "project.create");
  expect(resumed?.op_id).toBeTruthy();
  expect(resumed?.op_id).not.toBe(first?.op_id);
  // Leaving the wizard keeps the continue running; the creation's row opens
  // it again, and the draft keeps the operation the core's record names.
  await box
    .getByRole("button", { name: "Отмена", exact: true })
    .first()
    .click();
  const row = page
    .getByRole("region", { name: "Новые проекты" })
    .getByRole("button", { name: /Склад/ });
  await expect(row).toContainText("Создаётся");
  await row.click();
  await expect(
    box.getByRole("heading", { name: "Создаём проект" }),
  ).toBeVisible();
  await expect
    .poll(async () => (await kept(page)).latest)
    .toEqual({
      creation: first?.op_id,
      opId: resumed?.op_id,
      approval: null,
    });
  // The core goes out of reach, the continue ends there, and the page
  // reloads before the window is back: the list leaves the done creation
  // out, and the continue's stored outcome opens the project.
  await offline(page, true);
  await drop(page);
  await release(page);
  await expect
    .poll(() => outcome(page, resumed?.op_id ?? ""))
    .toBe("succeeded");
  await reloadKeepingCore(page);
  await teamCreated(page);
  const asked = await sent(page, "operation.get");
  expect(asked.map((request) => request.args)).toContainEqual({
    op_id: resumed?.op_id,
  });
});

test("a repository that moves after «Да» stops the creation, and «Повторить» shows what moved", async ({
  page,
}, info) => {
  await openCore(page, 1440, { moveAtRegister: true });
  await start(page);
  await answer(page, {
    title: "Склад кода",
    folder: "sklad-koda",
    existing: "/home/owner/project/sklad-koda",
  });
  const box = wizard(page);
  await expect(
    box.getByText("Репозиторий: ветка main, коммит 9a9b472"),
  ).toBeVisible();
  await box.getByRole("button", { name: "Да, создать", exact: true }).click();
  // Admitted, then stopped at the registration with the plan as it is now.
  const failure = box.locator(".wizard-failure");
  await expect(failure).toContainText("Проект не добавлен в список");
  await expect(failure).toContainText(
    "План изменился, нужно подтвердить его снова",
  );
  const moved = failure.getByRole("list", { name: "Что изменилось" });
  await expect(moved).toContainText("Ветка: main → feature");
  await expect(moved).toContainText("Коммит: 9a9b472 → 1c2d3e4");
  await capture(page, info, "repository-moved");
  await failure.getByRole("button", { name: "Повторить", exact: true }).click();
  // The plan to approve again, against the one approved before.
  const changed = box.locator(".wizard-changed");
  await expect(changed).toContainText(
    "План изменился. Проверьте новый план и подтвердите снова.",
  );
  const list = changed.getByRole("list", { name: "Что изменилось" });
  await expect(list).toContainText("Ветка: main → feature");
  await expect(list).toContainText("Коммит: 9a9b472 → 1c2d3e4");
  await expect(
    box.getByText("Репозиторий: ветка feature, коммит 1c2d3e4"),
  ).toBeVisible();
  await capture(page, info, "repository-moved-retry");
  await box
    .getByRole("button", { name: "Да, продолжить", exact: true })
    .click();
  await teamCreated(page);
  const creates = await sent(page, "project.create");
  expect(creates).toHaveLength(2);
  expect(creates[1]?.args).toMatchObject({ continue: creates[0]?.op_id });
});

test("roles named in another script or by a device name get keys the core takes", async ({
  page,
}) => {
  await openCore(page, 1440);
  await start(page);
  const box = wizard(page);
  await box.getByLabel("Название", { exact: true }).fill("Ключи");
  await next(page);
  await next(page);
  await expect(
    box.getByRole("heading", { name: "Кто будет в команде?" }),
  ).toBeVisible();
  // `aux` is a Windows device name and «Σχέδιο» has no Latin letters: both
  // are good titles, and neither makes a key (platform `check_slug`).
  for (const title of ["Aux", "Σχέδιο"]) {
    await box
      .getByRole("button", { name: "Добавить роль", exact: true })
      .click();
    const form = box.getByRole("region", { name: "Добавить роль" });
    await form.getByRole("combobox", { name: "Область" }).click();
    await page.getByRole("option", { name: /^Другая/ }).click();
    await form.getByLabel("Название роли", { exact: true }).fill(title);
    await form
      .getByRole("combobox", { name: "Почему роль постоянная" })
      .click();
    await page.getByRole("option", { name: /Согласования с вами/ }).click();
    await form
      .getByRole("button", { name: "Да, добавить роль", exact: true })
      .click();
    await expect(
      box.getByRole("list", { name: "Команда" }).getByText(title, {
        exact: true,
      }),
    ).toBeVisible();
  }
  await next(page);
  await expect(box.getByText(/^Aux: /)).toBeVisible();
  await expect(box.getByText(/^Σχέδιο: /)).toBeVisible();
  await expect(box.locator(".wizard-problems")).toHaveCount(0);
  await box.getByRole("button", { name: "Да, создать", exact: true }).click();
  await teamCreated(page);
  await expect(
    agentsPanel(page).getByRole("group", { name: "Σχέδιο", exact: true }),
  ).toContainText("Ждёт запуска");
  const [create] = await sent(page, "project.create");
  expect(create?.args).toMatchObject({
    args: {
      roles: [
        { key: "pm" },
        { key: "lead" },
        { key: "role-1", title: "Aux", standing: { area: "other" } },
        { key: "role-2", title: "Σχέδιο", standing: { area: "other" } },
      ],
    },
  });
});

test("a client installed after a failed start, then «Повторить»", async ({
  page,
}, info) => {
  await openCore(page, 1440, { failStart: "not_installed" });
  await start(page);
  await answer(page, { title: "Клиент" });
  const box = wizard(page);
  await box.getByRole("button", { name: "Да, создать", exact: true }).click();
  const failure = box.locator(".wizard-failure");
  await expect(failure).toContainText("«PM» не запущен");
  await expect(failure).toContainText(
    "Установите программу агента в «Настройках» и повторите попытку.",
  );
  await expect(
    failure.getByRole("button", { name: "Выбрать аккаунт" }),
  ).toHaveCount(0);
  await capture(page, info, "client-missing");
  await failure.getByRole("button", { name: "Повторить", exact: true }).click();
  await expect(
    box.getByRole("heading", { name: "Что сделает adehq" }),
  ).toBeFocused();
  await box
    .getByRole("button", { name: "Да, продолжить", exact: true })
    .click();
  await teamCreated(page);
  const creates = await sent(page, "project.create");
  expect(creates).toHaveLength(2);
  expect(creates[1]?.args).toMatchObject({ continue: creates[0]?.op_id });
});

test("«Отменить создание» works while the creation runs", async ({
  page,
}, info) => {
  await openCore(page, 1440, { holdAt: { step: "register", run: 1 } });
  await start(page);
  await answer(page, { title: "Стоп" });
  const box = wizard(page);
  await box.getByRole("button", { name: "Да, создать", exact: true }).click();
  await held(page);
  const cancel = box.getByRole("button", { name: "Отменить создание" });
  await expect(cancel).toBeEnabled();
  await cancel.click();
  // The core commits `cancelling`; the run stops at its next check.
  await expect(
    box.getByRole("button", { name: "Отменяем…", exact: true }),
  ).toBeDisabled();
  await release(page);
  await expect(box.getByText("Создание отменено.")).toBeVisible();
  await expect(box.getByText("/home/owner/project/stop")).toBeVisible();
  await capture(page, info, "cancelled-while-running");
  const [create] = await sent(page, "project.create");
  expect(await sent(page, "project.create_cancel")).toEqual([
    expect.objectContaining({ args: { creation_id: create?.op_id } }),
  ]);
  await box.getByRole("button", { name: "Скрыть", exact: true }).click();
  await expect(wizard(page)).toBeHidden();
});

test("an existing repository's branch and HEAD are on the plan, and their change", async ({
  page,
}, info) => {
  await openCore(page, 1440, { planChanged: true });
  await start(page);
  await answer(page, {
    title: "Код",
    folder: "kod",
    existing: "/home/owner/project/kod",
  });
  const box = wizard(page);
  await expect(
    box.getByText("Репозиторий: ветка main, коммит 9a9b472"),
  ).toBeVisible();
  await capture(page, info, "repository-plan");
  await box.getByRole("button", { name: "Да, создать", exact: true }).click();
  const changed = box.locator(".wizard-changed");
  await expect(changed).toContainText(
    "План изменился. Проверьте новый план и подтвердите снова.",
  );
  await expect(
    changed.getByRole("list", { name: "Что изменилось" }),
  ).toContainText("Ветка: main → feature");
  await expect(
    changed.getByRole("list", { name: "Что изменилось" }),
  ).toContainText("Коммит: 9a9b472 → 1c2d3e4");
  await expect(
    box.getByText("Репозиторий: ветка feature, коммит 1c2d3e4"),
  ).toBeVisible();
  await capture(page, info, "repository-changed");
  await box.getByRole("button", { name: "Да, создать", exact: true }).click();
  await teamCreated(page);
  const creates = await sent(page, "project.create");
  expect(creates).toHaveLength(2);
  expect(creates[1]?.args).toMatchObject({
    args: { code: { kind: "folder", path: "/home/owner/project/kod" } },
  });
});

for (const width of [390, 1440]) {
  test(`a standing role added to the team waits for its start at ${width}px`, async ({
    page,
  }, info) => {
    await openCore(page, width);
    await start(page);
    const box = wizard(page);
    await box.getByLabel("Название", { exact: true }).fill("Витрина");
    await next(page);
    await next(page);
    await expect(
      box.getByRole("heading", { name: "Кто будет в команде?" }),
    ).toBeVisible();
    await box
      .getByRole("button", { name: "Добавить роль", exact: true })
      .click();
    const form = box.getByRole("region", { name: "Добавить роль" });
    await expect(
      form.getByRole("heading", { name: "Добавить роль" }),
    ).toBeFocused();
    // A role needs its reason to stand (projects.md 1).
    await form
      .getByRole("button", { name: "Да, добавить роль", exact: true })
      .click();
    await expect(form.getByRole("alert")).toHaveText(
      "Выберите, почему роль постоянная.",
    );
    await form
      .getByRole("combobox", { name: "Почему роль постоянная" })
      .click();
    await page.getByRole("option", { name: /Согласования с вами/ }).click();
    await form
      .getByLabel("Первое задание", { exact: true })
      .fill("Собери макет главной");
    await capture(page, info, "role-form");
    await form
      .getByRole("button", { name: "Да, добавить роль", exact: true })
      .click();
    const team = box.getByRole("list", { name: "Команда" });
    const added = team.locator('[data-agent="added-0"]');
    await expect(added).toContainText("Design");
    await expect(added).toContainText("постоянная: согласования с вами");
    await expect(added).toContainText("ждёт запуска");
    await expect(
      box.getByRole("button", { name: "Добавить роль", exact: true }),
    ).toBeFocused();
    await capture(page, info, "role-added");
    await next(page);
    await expect(
      box.getByText(
        "Design: Claude Code, модель по умолчанию, аккаунт выберем при запуске, ждёт запуска; постоянная: согласования с вами; с первым заданием",
      ),
    ).toBeVisible();
    await capture(page, info, "role-plan");
    await box.getByRole("button", { name: "Да, создать", exact: true }).click();
    await teamCreated(page);
    await expect(
      agentsPanel(page).getByRole("group", { name: "Design", exact: true }),
    ).toContainText("Ждёт запуска");
    const [create] = await sent(page, "project.create");
    expect(create?.args).toMatchObject({
      args: {
        roles: [
          { key: "pm", start: "now" },
          { key: "lead", start: "later" },
          {
            key: "design",
            title: "Design",
            client: "claude_code",
            start: "later",
            standing: { area: "design", reason: "approval" },
            prompt: "Собери макет главной",
          },
        ],
      },
    });
  });
}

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
  const configure = box.getByRole("button", { name: "Настроить: PM" });
  await tabTo(page, configure);
  await page.keyboard.press("Enter");
  await expect(configure).toHaveAttribute("aria-expanded", "true");
  const model = box
    .getByRole("combobox", { name: "Модель", exact: true })
    .first();
  await tabTo(page, model);
  await expect(model).toHaveText("По умолчанию · Claude Opus 5.5");
  const source = box.locator(".model-catalog-details summary");
  await tabTo(page, source);
  await page.keyboard.press("Enter");
  await expect(
    box.getByText("Из настроек Claude Code", { exact: true }),
  ).toBeVisible();
  await page.keyboard.press("Enter");
  await page.keyboard.press("Shift+Tab");
  await expect(model).toBeFocused();
  await expect(box.getByText(/Список adehq от|Список на/)).toHaveCount(0);
  await page.keyboard.press("Enter");
  const opus = box.getByRole("option", {
    name: /^Claude Opus.*В 2 раза дороже/,
  });
  await expect(opus).toBeVisible();
  await expect(opus).toHaveAttribute("title", "opus");
  await expect(opus).not.toContainText("токенов");
  await expect(
    box.getByRole("option", { name: /^Claude Sonnet.*В 2 раза дешевле/ }),
  ).toBeVisible();
  await expect(
    box.getByRole("option", { name: /^equal-fixture.*Та же цена/ }),
  ).toBeVisible();
  await expect(
    box.getByRole("option", { name: /^near-fixture.*Чуть дороже/ }),
  ).toBeVisible();
  await expect(
    box.getByRole("option", { name: "Claude Opus 5.5", exact: true }),
  ).toHaveAttribute("title", "claude-opus-5-5");
  await expect(
    box.getByRole("option", { name: "Claude Opus 5.5", exact: true }),
  ).toBeVisible();
  await page.keyboard.press("ArrowDown");
  await page.keyboard.press("Enter");
  await expect(model).toHaveText("Claude Opus");
  await expect(model).toHaveAttribute("title", "opus");
  await tabTo(page, box.getByRole("button", { name: "Далее", exact: true }));
  await page.keyboard.press("Enter");
  await expect(
    box.getByText(/PM: Claude Code, Claude Opus, Рабочий/),
  ).toBeVisible();
  const yes = box.getByRole("button", { name: "Да, создать", exact: true });
  await expect(yes).toBeEnabled();
  await tabTo(page, yes);
  await capture(page, info, "keyboard-plan");
  await page.keyboard.press("Enter");
  await teamCreated(page);
  const [create] = await sent(page, "project.create");
  expect(create?.args).toMatchObject({
    args: {
      roles: expect.arrayContaining([
        expect.objectContaining({ key: "pm", model: "opus" }),
      ]),
    },
  });
});

// ADE-442: what each role is told at its first start (projects.md 1.1).
const roleWords = {
  ru: {
    introductions: english,
    name: "Название",
    next: "Далее",
    back: "Назад",
    create: "Да, создать",
    setUp: (role: string) => `Настроить: ${role}`,
    lead: "Development",
    pm: "PM",
    add: "Добавить роль",
    confirm: "Да, добавить роль",
    area: "Область",
    other: /^Другая/,
    roleName: "Название роли",
    reason: "Почему роль постоянная",
    approval: /Согласования с вами/,
    introduction: "Вводная",
    reviewer: "Reviewer",
    worker: "Worker",
    designLine: "Design:",
    model: "Модель",
    task: "Первое задание",
    withTask: "с первым заданием",
    usesLimit:
      "PM прочитает этот текст сразу после создания проекта и ответит. Это расходует лимит аккаунта. Текст можно изменить или очистить.",
    waitsForYou: "PM запустится без сообщения и будет ждать, пока вы напишете.",
    waitingHint:
      "Агент получит этот текст первым заданием. Его можно изменить или очистить.",
  },
  en: {
    introductions: english,
    name: "Project name",
    next: "Next",
    back: "Back",
    create: "Yes, create",
    setUp: (role: string) => `Set up: ${role}`,
    lead: "Development",
    pm: "PM",
    add: "Add role",
    confirm: "Yes, add role",
    area: "Area",
    other: /^Other/,
    roleName: "Role name",
    reason: "Why this role is ongoing",
    approval: /Your approval for/,
    introduction: "Introduction",
    reviewer: "Reviewer",
    worker: "Worker",
    designLine: "Design:",
    model: "Model",
    task: "First assignment",
    withTask: "with a first task",
    usesLimit:
      "The PM reads this text and answers it as soon as the project is created. This uses the account's limit. You can edit the text or clear it.",
    waitsForYou: "The PM starts without a message and waits for you to write.",
    waitingHint:
      "The agent receives this as its first task. You can edit or clear it.",
  },
} as const;
type RoleLanguage = keyof typeof roleWords;

/** The wizard in `language`, answered up to its agents step. */
async function openAgentsStep(
  page: Page,
  language: RoleLanguage,
  width: number,
  scenario: Scenario = {},
) {
  await page.addInitScript(
    (value) => localStorage.setItem("ade.ui.language.v1", value),
    language,
  );
  await openCore(page, width, { control: true, ...scenario });
  await start(page, language);
  const words = roleWords[language];
  const box = wizard(page, language);
  const button = (name: string) =>
    box.getByRole("button", { name, exact: true });
  await box.getByLabel(words.name, { exact: true }).fill("Shop");
  await button(words.next).click();
  await expect(box.getByRole("radio").first()).toBeVisible();
  await button(words.next).click();
  await expect(box.locator('[data-agent="pm"]')).toBeVisible();
  /** The first message of a role that is already in the list. */
  const task = (agent: string) =>
    box
      .locator(`[data-agent="${agent}"]`)
      .getByLabel(words.task, { exact: true });
  const form = box.getByRole("region", { name: words.add, exact: true });
  return { words, box, button, task, form };
}

/** Fills the open form of a standing role, apart from its first message. */
async function fillRole(
  page: Page,
  form: Locator,
  words: (typeof roleWords)[RoleLanguage],
  title?: string,
) {
  if (title) {
    await form.getByRole("combobox", { name: words.area }).click();
    await page.getByRole("option", { name: words.other }).click();
    await form.getByLabel(words.roleName, { exact: true }).fill(title);
  }
  await form.getByRole("combobox", { name: words.reason }).click();
  await page.getByRole("option", { name: words.approval }).click();
}

test(
  "an added role keeps its edited name when its area changes",
  { tag: "@nightly-webkit" },
  async ({ page }) => {
    const { words, box, button, form } = await openAgentsStep(page, "ru", 390);
    await button(words.add).click();
    const name = form.getByLabel(words.roleName, { exact: true });
    const area = form.getByRole("combobox", { name: words.area });
    const chooseArea = async (label: RegExp) => {
      await area.click();
      await page.getByRole("option", { name: label }).click();
    };
    await expect(name).toHaveValue("Design");
    await chooseArea(/^Разработка/);
    await expect(name).toHaveValue("Development 2");
    await name.fill("Интеграции");
    await chooseArea(/^Дизайн/);
    await expect(name).toHaveValue("Интеграции");
    await fillRole(page, form, words);
    await form
      .getByRole("button", { name: words.confirm, exact: true })
      .click();
    await expect(box.locator('[data-agent="added-0"]')).toContainText(
      "Интеграции",
    );
  },
);

/** The first message under a role's line of the plan. */
function plannedTask(box: Locator, line: RegExp | string) {
  return box
    .locator(".wizard-writes li")
    .filter({ hasText: line })
    .locator(".wizard-first-task");
}

async function chooseReviewer(
  page: Page,
  form: Locator,
  words: (typeof roleWords)[RoleLanguage],
) {
  await form.getByRole("combobox", { name: words.introduction }).click();
  await page.getByRole("option", { name: words.reviewer, exact: true }).click();
}

test("each kind of role gets its introduction, seen before the start", async ({
  page,
}) => {
  const { words, box, button, task, form } = await openAgentsStep(
    page,
    "ru",
    1440,
  );
  const texts = words.introductions;
  for (const [agent, role] of [
    ["pm", words.pm],
    ["lead", words.lead],
  ] as const) {
    await button(words.setUp(role)).click();
    await expect(task(agent)).toHaveValue(texts[agent]);
  }
  await button(words.add).click();
  const field = form.getByLabel(words.task, { exact: true });
  await expect(field).toHaveValue(texts.worker);
  await fillRole(page, form, words);
  await button(words.confirm).click();
  await button(words.add).click();
  await chooseReviewer(page, form, words);
  await expect(field).toHaveValue(texts.reviewer);
  await fillRole(page, form, words, "Проверка");
  await button(words.confirm).click();
  await button(words.next).click();
  for (const [line, text] of [
    [/^PM:/, texts.pm],
    [/^Development:/, texts.lead],
    [/^Design:/, texts.worker],
    [/^Проверка:/, texts.reviewer],
  ] as const) {
    const planned = plannedTask(box, line);
    await planned.locator("summary").click();
    await expect(planned.locator("p")).toBeVisible();
    expect(await planned.locator("p").textContent()).toBe(text);
  }
  await button(words.create).click();
  await teamCreated(page);
  const [create, ...more] = await sent(page, "project.create");
  expect(more).toEqual([]);
  expect(create?.args).toMatchObject({
    args: {
      roles: [
        { key: "pm", start: "now", prompt: texts.pm },
        { key: "lead", start: "later", prompt: texts.lead },
        { key: "design", start: "later", prompt: texts.worker },
        { start: "later", prompt: texts.reviewer },
      ],
    },
  });
  // The core sends the texts; the window has no second way to do it.
  expect(await sent(page, "agent.start")).toEqual([]);
});

for (const language of ["ru", "en"] as const) {
  test(`only a role that starts at once says that its first message uses the limit, in ${language}`, async ({
    page,
  }) => {
    const { words, button, task, form } = await openAgentsStep(
      page,
      language,
      1440,
    );
    await button(words.setUp(words.pm)).click();
    await expect(task("pm")).toHaveAccessibleDescription(words.usesLimit);
    // Cleared, or only blank: nothing is sent, so nothing is used.
    for (const empty of ["", " \n "]) {
      await task("pm").fill(empty);
      await expect(task("pm")).toHaveAccessibleDescription(words.waitsForYou);
    }
    await task("pm").fill("Plan");
    await expect(task("pm")).toHaveAccessibleDescription(words.usesLimit);
    // The lead and an added role wait, so their hint names no limit.
    await button(words.setUp(words.lead)).click();
    await expect(task("lead")).toHaveAccessibleDescription(words.waitingHint);
    await button(words.add).click();
    await expect(
      form.getByLabel(words.task, { exact: true }),
    ).toHaveAccessibleDescription(words.waitingHint);
  });
}

test("a changed first message is sent as it is and an emptied one is not sent", async ({
  page,
}) => {
  const { words, box, button, task } = await openAgentsStep(page, "ru", 1440);
  await button(words.setUp(words.pm)).click();
  await task("pm").fill("Веди список задач и пиши мне по-русски.");
  await button(words.setUp(words.lead)).click();
  await task("lead").fill("");
  await button(words.next).click();
  const lead = box
    .locator(".wizard-writes li")
    .filter({ hasText: /^Development:/ });
  await expect(lead).toBeVisible();
  await expect(lead).not.toContainText(words.withTask);
  await expect(lead.locator(".wizard-first-task")).toHaveCount(0);
  // The texts are still there after a look back at the agents.
  await button(words.back).click();
  await button(words.setUp(words.pm)).click();
  await expect(task("pm")).toHaveValue(
    "Веди список задач и пиши мне по-русски.",
  );
  await button(words.setUp(words.lead)).click();
  await expect(task("lead")).toHaveValue("");
  await button(words.next).click();
  await button(words.create).click();
  await teamCreated(page);
  const [create] = await sent(page, "project.create");
  const args = create?.args.args as Common_ProjectCreateDraftArgs | undefined;
  expect(args?.roles[0]?.prompt).toBe(
    "Веди список задач и пиши мне по-русски.",
  );
  expect(args?.roles[1]).toMatchObject({ key: "lead", start: "later" });
  expect(args?.roles[1]).not.toHaveProperty("prompt");
});

for (const [name, empty] of [
  ["cleared", ""],
  ["with only spaces", "   "],
] as const) {
  test(`a PM whose first message is ${name} starts at once without one`, async ({
    page,
  }) => {
    const { words, box, button, task } = await openAgentsStep(page, "ru", 1440);
    await button(words.setUp(words.pm)).click();
    await task("pm").fill(empty);
    await expect(task("pm")).toHaveValue(empty);
    await button(words.next).click();
    // The lead's text is on the plan, the PM's is not.
    await expect(plannedTask(box, /^Development:/)).toHaveCount(1);
    await expect(plannedTask(box, /^PM:/)).toHaveCount(0);
    await button(words.create).click();
    await teamCreated(page);
    const [create] = await sent(page, "project.create");
    const args = create?.args.args as Common_ProjectCreateDraftArgs | undefined;
    expect(args?.roles[0]).toMatchObject({ key: "pm", start: "now" });
    expect(args?.roles[0]).not.toHaveProperty("prompt");
  });
}

test("the person's own text and a cleared field survive a change of the introduction", async ({
  page,
}) => {
  const { words, button, form } = await openAgentsStep(page, "ru", 1440);
  await button(words.add).click();
  const field = form.getByLabel(words.task, { exact: true });
  const kind = form.getByRole("combobox", { name: words.introduction });
  const choose = async (name: string) => {
    await kind.click();
    await page.getByRole("option", { name, exact: true }).click();
    await expect(kind).toHaveText(name);
  };
  // Untouched, the text follows the choice.
  await choose(words.reviewer);
  await expect(field).toHaveValue(words.introductions.reviewer);
  await field.fill("Собери макет главной");
  await choose(words.worker);
  await expect(field).toHaveValue("Собери макет главной");
  await field.fill("");
  await choose(words.reviewer);
  await expect(field).toHaveValue("");
});

test("a core without role control introduces no role, and the person's text still goes", async ({
  page,
}) => {
  const { words, box, button, task, form } = await openAgentsStep(
    page,
    "ru",
    1440,
    { control: false },
  );
  await button(words.setUp(words.pm)).click();
  await expect(task("pm")).toHaveValue("");
  await expect(task("pm")).toHaveAccessibleDescription(words.waitsForYou);
  await button(words.setUp(words.lead)).click();
  await expect(task("lead")).toHaveValue("");
  await button(words.add).click();
  await expect(form.getByLabel(words.task, { exact: true })).toHaveValue("");
  // Both introductions are empty, so there is nothing to choose.
  await expect(
    form.getByRole("combobox", { name: words.introduction }),
  ).toHaveCount(0);
  await fillRole(page, form, words);
  await button(words.confirm).click();
  await task("pm").fill("Осмотри проект и жди");
  await expect(task("pm")).toHaveAccessibleDescription(words.usesLimit);
  await button(words.next).click();
  await expect(plannedTask(box, /^PM:/)).toHaveCount(1);
  await expect(box.locator(".wizard-first-task")).toHaveCount(1);
  await button(words.create).click();
  await teamCreated(page);
  const [create] = await sent(page, "project.create");
  const args = create?.args.args as Common_ProjectCreateDraftArgs | undefined;
  expect(args?.roles.map(({ key, prompt }) => [key, prompt])).toEqual([
    ["pm", "Осмотри проект и жди"],
    ["lead", undefined],
    ["design", undefined],
  ]);
});

test("a dropped connection on the way to the plan leaves the introductions as they were", async ({
  page,
}) => {
  const { words, box, button, task } = await openAgentsStep(page, "ru", 1440);
  const texts = words.introductions;
  await expect(task("pm")).toHaveValue(texts.pm);
  // The hint of an empty field, should it be drawn at any moment.
  await page.evaluate((hint) => {
    const seen = window as unknown as { ADE_EMPTIED: boolean };
    seen.ADE_EMPTIED = false;
    new MutationObserver(() => {
      if (document.body.textContent?.includes(hint)) seen.ADE_EMPTIED = true;
    }).observe(document.body, {
      childList: true,
      characterData: true,
      subtree: true,
    });
  }, words.waitsForYou);
  const comeBack = async () => {
    const before = (await sent(page, "events.subscribe")).length;
    await drop(page);
    await expect
      .poll(async () => (await sent(page, "events.subscribe")).length)
      .toBeGreaterThan(before);
  };
  await comeBack();
  await expect(task("pm")).toHaveValue(texts.pm);
  await button(words.next).click();
  await expect(plannedTask(box, /^PM:/)).toHaveCount(1);
  await comeBack();
  const planned = plannedTask(box, /^PM:/).locator("p");
  await expect(planned).toHaveCount(1);
  expect(await planned.textContent()).toBe(texts.pm);
  await button(words.create).click();
  await teamCreated(page);
  expect(
    await page.evaluate(
      () => (window as unknown as { ADE_EMPTIED: boolean }).ADE_EMPTIED,
    ),
  ).toBe(false);
  const asked = [
    ...(await sent(page, "project.plan")),
    ...(await sent(page, "project.create")),
  ];
  for (const { args } of asked)
    expect(args).toMatchObject({
      args: { roles: [{ prompt: texts.pm }, { prompt: texts.lead }] },
    });
  expect(await sent(page, "project.create")).toHaveLength(1);
});

test("a repeated creation sends the first messages under the same operation", async ({
  page,
}) => {
  const { words, button } = await openAgentsStep(page, "ru", 1440, {
    holdAt: { step: "register", run: 1 },
  });
  await button(words.next).click();
  await button(words.create).click();
  await held(page);
  await drop(page);
  await expect
    .poll(async () => (await sent(page, "project.create")).length)
    .toBeGreaterThanOrEqual(2);
  await release(page);
  await teamCreated(page);
  const [create, ...again] = await sent(page, "project.create");
  expect(create?.args).toMatchObject({
    args: { roles: [{ prompt: words.introductions.pm }, { key: "lead" }] },
  });
  for (const request of again) {
    expect(request.op_id).toBe(create?.op_id);
    expect(request.args).toEqual(create?.args);
  }
  expect(await sent(page, "agent.start")).toEqual([]);
});

for (const language of ["ru", "en"] as const) {
  for (const width of [390, 1024, 1200, 1440]) {
    test(`the first messages fit the wizard in ${language} at ${width}px`, async ({
      page,
    }, info) => {
      const { words, box, button, task, form } = await openAgentsStep(
        page,
        language,
        width,
      );
      const frame = async (view: string, name: string) => {
        await page.evaluate(async () => {
          await document.fonts.ready;
          document.scrollingElement?.scrollTo(0, 0);
        });
        expect(await horizontalOverflow(page), `${view} ${name}`).toEqual([]);
        await expectColumns(page);
        await shot(page, {
          path: info.outputPath(
            `ade-442-${view}-${name}-${language}-${width}.png`,
          ),
          animations: "disabled",
          fullPage: true,
        });
      };

      await button(words.setUp(words.pm)).click();
      await expect(task("pm")).toHaveValue(words.introductions.pm);
      // The account's models have arrived: the settings are drawn in full.
      const model = (agent: string) =>
        box
          .locator(`[data-agent="${agent}"]`)
          .getByRole("combobox", { name: words.model, exact: true });
      await expect(model("pm")).toContainText("Claude Opus 5.5");
      const pmHint = box.getByText(words.usesLimit, { exact: true });
      await expect(pmHint).toBeVisible();
      await frame("agents", "pm");
      await task("pm").fill("");
      await expect(pmHint).toHaveCount(0);
      await frame("agents", "pm-emptied");
      await task("pm").fill(words.introductions.pm);
      await expect(pmHint).toBeVisible();
      await button(words.setUp(words.pm)).click();
      await button(words.setUp(words.lead)).click();
      await expect(task("lead")).toHaveValue(words.introductions.lead);
      await expect(model("lead")).toContainText("Claude Opus 5.5");
      await frame("agents", "lead");
      await task("lead").fill("");
      await frame("agents", "emptied");
      await button(words.setUp(words.lead)).click();

      await button(words.add).click();
      const field = form.getByLabel(words.task, { exact: true });
      await fillRole(page, form, words);
      await expect(field).toHaveValue(words.introductions.worker);
      await frame("add-role", "worker");
      await chooseReviewer(page, form, words);
      await expect(field).toHaveValue(words.introductions.reviewer);
      await frame("add-role", "reviewer");
      const long = `${`${words.introductions.reviewer}\n\n`.repeat(8)}${"x".repeat(200)}`;
      if (width === 390) {
        await field.fill(long);
        await expect(field).toHaveValue(long);
        await frame("add-role", "long");
      }
      await button(words.confirm).click();

      await button(words.next).click();
      const planned = box.locator(".wizard-first-task");
      // The PM's and the added role's; the lead's was emptied.
      await expect(planned).toHaveCount(2);
      await frame("plan", "folded");
      await planned.first().locator("summary").click();
      const text = planned.first().locator("p");
      await expect(text).toBeVisible();
      const split = await text.evaluate((element) => {
        const broken: string[] = [];
        const range = document.createRange();
        const node = element.firstChild;
        if (!node) return broken;
        for (const word of (node.textContent ?? "").matchAll(/\p{L}{2,}/gu)) {
          range.setStart(node, word.index);
          range.setEnd(node, word.index + word[0].length);
          if (range.getClientRects().length > 1) broken.push(word[0]);
        }
        return broken;
      });
      expect(split, "words broken across lines").toEqual([]);
      await frame("plan", "pm");
      if (width === 390) {
        const design = plannedTask(box, words.designLine);
        await design.locator("summary").click();
        await expect(design.locator("p")).toBeVisible();
        expect(await design.locator("p").textContent()).toBe(long);
        await frame("plan", "long");
      }
    });
  }
}

// ADE-453: the fields of a row start at its top, whatever hint stands under one
// of them, so their names and their boxes are on one line.
const rowFields = {
  ru: {
    role: ["CLI агента", "Аккаунт", "Модель", "Усилие"],
    "add-role": [
      "Область",
      "Название роли",
      "Почему роль постоянная",
      "Вводная",
    ],
  },
  en: {
    role: ["Agent CLI", "Account", "Model", "Effort"],
    "add-role": [
      "Area",
      "Role name",
      "Why this role is ongoing",
      "Introduction",
    ],
  },
} as const;

/** The columns of the grid of fields, and where each field's parts start. */
async function measuredFields(part: Locator) {
  return part.locator(".wizard-agent-fields").evaluate((grid) => {
    const tracks = getComputedStyle(grid).gridTemplateColumns.split(" ");
    return {
      columns: tracks.filter((track) => parseFloat(track) > 0).length,
      fields: [
        ...grid.querySelectorAll(
          ".single-agent-field:not(.wizard-first-task-field)",
        ),
      ].map((field) => {
        const label = field.querySelector("label")!;
        const box = field.querySelector('[role="combobox"], input')!;
        return {
          name: label.textContent,
          label: label.getBoundingClientRect().top,
          box: box.getBoundingClientRect().top,
        };
      }),
    };
  });
}

for (const language of ["ru", "en"] as const) {
  for (const width of [390, 1440]) {
    test(`the wizard's fields line up at the top in ${language} at ${width}px`, async ({
      page,
    }, info) => {
      const { words, box, button, form } = await openAgentsStep(
        page,
        language,
        width,
      );
      const frame = async (name: "role" | "add-role", part: Locator) => {
        await page.evaluate(async () => {
          await document.fonts.ready;
          document.scrollingElement?.scrollTo(0, 0);
        });
        const names = rowFields[language][name];
        const { columns, fields } = await measuredFields(part);
        expect(fields.map((field) => field.name)).toEqual(names);
        if (width === 1440) expect(columns).toBeGreaterThanOrEqual(3);
        // The grid fills its rows in this order, so each row is known by name.
        for (let first = 0; first < names.length; first += columns) {
          const row = fields.slice(first, first + columns);
          for (const { name, label, box } of row) {
            expect(Math.abs(label - row[0]!.label), name!).toBeLessThan(2);
            expect(Math.abs(box - row[0]!.box), name!).toBeLessThan(2);
          }
        }
        expect(await horizontalOverflow(page)).toEqual([]);
        await shot(page, {
          path: info.outputPath(`ade-453-5-${name}-${language}-${width}.png`),
          animations: "disabled",
          fullPage: true,
        });
      };

      await button(words.setUp(words.pm)).click();
      const pm = box.locator('[data-agent="pm"]');
      // The list's line under «Модель» comes with the account's models.
      await expect(pm.locator(".model-catalog-footer")).toContainText(
        language === "ru"
          ? "Из настроек Claude Code"
          : "From Claude Code settings",
      );
      await frame("role", pm);
      await button(words.setUp(words.pm)).click();

      await button(words.add).click();
      await fillRole(page, form, words, "Support");
      await expect(
        form.getByRole("combobox", { name: words.introduction }),
      ).toBeVisible();
      await frame("add-role", form);
    });
  }
}

// ADE-451: what a project's one agent is told with the person's first message
// (projects.md 1.2).
const agentWords = {
  ru: {
    single: /^Один агент/,
    team: /^Команда/,
    agent: "Agent",
    line: "Agent:",
    field: "Вводная для агента",
    client: "CLI агента",
    overview: "Обзор",
    reads:
      "Агент прочитает этот текст вместе с вашим первым сообщением. До него агент ничего не делает и не тратит лимит. Текст можно изменить или очистить.",
    unchecked:
      "Мы ещё не проверили, читает ли Antigravity эту вводную. Важное напишите агенту первым сообщением.",
  },
  en: {
    single: /^One agent/,
    team: /^Team/,
    agent: "Agent",
    line: "Agent:",
    field: "Introduction for the agent",
    client: "Agent CLI",
    overview: "Overview",
    reads:
      "The agent reads this text with your first message. Until then it does nothing and uses none of your limit. You can edit the text or clear it.",
    unchecked:
      "We have not yet checked whether Antigravity reads this introduction. Put anything important in your first message.",
  },
} as const;

/** The agents step with one agent chosen and its settings open. */
async function openSingleAgent(
  page: Page,
  language: RoleLanguage,
  width: number,
  control: boolean,
  scenario: Scenario = {},
) {
  const step = await openAgentsStep(page, language, width, {
    control,
    ...scenario,
  });
  const own = agentWords[language];
  const { box, button, words } = step;
  await box.getByRole("radio", { name: own.single }).check();
  await button(words.setUp(own.agent)).click();
  const field = box.getByLabel(own.field, { exact: true });
  await expect(field).toBeVisible();
  const client = box
    .locator('[data-agent="agent"]')
    .getByRole("combobox", { name: own.client, exact: true });
  const chooseClient = async (name: string) => {
    await client.click();
    await page.getByRole("option", { name, exact: true }).click();
    await expect(client).toHaveText(name);
  };
  return { ...step, own, field, chooseClient };
}

/** The roles of the one `project.create` the wizard sent. */
async function createdRoles(page: Page) {
  const created = await sent(page, "project.create");
  expect(created).toHaveLength(1);
  const args = created[0]?.args.args as
    Common_ProjectCreateDraftArgs | undefined;
  return args?.roles ?? [];
}

/** Words of a text that break across lines. */
function brokenWords(text: Locator): Promise<string[]> {
  return text.evaluate((element) => {
    const broken: string[] = [];
    const range = document.createRange();
    const node = element.firstChild;
    if (!node) return ["no text"];
    for (const word of (node.textContent ?? "").matchAll(/\p{L}{2,}/gu)) {
      range.setStart(node, word.index);
      range.setEnd(node, word.index + word[0].length);
      if (range.getClientRects().length > 1) broken.push(word[0]);
    }
    return broken;
  });
}

for (const control of [true, false]) {
  const variant = control ? "with-commands" : "without-commands";
  for (const language of ["ru", "en"] as const) {
    for (const width of [390, 1440]) {
      test(`the single agent's introduction ${variant} in ${language} at ${width}px`, async ({
        page,
      }, info) => {
        const { words, own, box, button, field, chooseClient } =
          await openSingleAgent(page, language, width, control);
        const frame = async (name: string) => {
          await page.evaluate(async () => {
            await document.fonts.ready;
            document.scrollingElement?.scrollTo(0, 0);
          });
          expect(await horizontalOverflow(page), name).toEqual([]);
          await shot(page, {
            path: info.outputPath(
              `ade-451-${name}-${variant}-${language}-${width}.png`,
            ),
            animations: "disabled",
            fullPage: true,
          });
        };
        const { agent, agentPlain } = words.introductions;
        const text = control ? agent : agentPlain;
        await expect(field).toHaveValue(text);
        await expect(field).toHaveAccessibleDescription(own.reads);
        await expect(field).toHaveAttribute("maxlength", "4000");
        // A single agent has no first message: that would be a turn of its own.
        await expect(box.getByLabel(words.task, { exact: true })).toHaveCount(
          0,
        );
        // The account's models have arrived: the settings are drawn in full.
        await expect(
          box.getByRole("combobox", { name: words.model, exact: true }),
        ).toContainText("Claude Opus 5.5");
        await frame("agents");

        await chooseClient("Antigravity");
        await expect(field).toHaveValue(text);
        await expect(field).toHaveAccessibleDescription(own.unchecked);
        await expect(box.getByText(own.reads, { exact: true })).toHaveCount(0);
        await frame("antigravity");
        await chooseClient("Claude Code");
        await expect(field).toHaveAccessibleDescription(own.reads);

        await button(words.next).click();
        const planned = plannedTask(box, own.line);
        await expect(planned).toHaveCount(1);
        await expect(planned.locator("summary")).toHaveText(own.field);
        await planned.locator("summary").click();
        await expect(planned.locator("p")).toBeVisible();
        expect(await planned.locator("p").textContent()).toBe(text);
        expect(await brokenWords(planned.locator("p"))).toEqual([]);
        await frame("plan");

        await button(words.create).click();
        await expect(
          page.getByRole("tabpanel", { name: own.overview, exact: true }),
        ).toBeVisible();
        const roles = await createdRoles(page);
        expect(
          roles.map(({ key, prompt, introduction }) => ({
            key,
            prompt,
            introduction,
          })),
        ).toEqual([{ key: "agent", prompt: undefined, introduction: text }]);
      });
    }
  }
}

test("the single agent's own introduction is sent as the person wrote it", async ({
  page,
}) => {
  const { words, own, box, button, field } = await openSingleAgent(
    page,
    "ru",
    1440,
    true,
  );
  await field.fill("Отвечай коротко");
  await button(words.next).click();
  const planned = plannedTask(box, own.line);
  await expect(planned).toHaveCount(1);
  expect(await planned.locator("p").textContent()).toBe("Отвечай коротко");
  await button(words.create).click();
  await expect(
    page.getByRole("tabpanel", { name: own.overview, exact: true }),
  ).toBeVisible();
  const [role] = await createdRoles(page);
  expect(role?.introduction).toBe("Отвечай коротко");
});

test("an emptied introduction of the single agent sends nothing", async ({
  page,
}) => {
  const { words, own, box, button, field } = await openSingleAgent(
    page,
    "ru",
    1440,
    true,
  );
  await field.fill(" ");
  await button(words.next).click();
  await expect(button(words.create)).toBeEnabled();
  await expect(box.locator(".wizard-first-task")).toHaveCount(0);
  await button(words.create).click();
  await expect(
    page.getByRole("tabpanel", { name: own.overview, exact: true }),
  ).toBeVisible();
  const [role] = await createdRoles(page);
  expect(role?.key).toBe("agent");
  expect(role).not.toHaveProperty("introduction");
});

test("a team chosen after the single agent leaves its introduction behind", async ({
  page,
}) => {
  const { words, own, box, button, field } = await openSingleAgent(
    page,
    "ru",
    1440,
    true,
  );
  await field.fill("Отвечай коротко");
  await box.getByRole("radio", { name: own.team }).check();
  await expect(field).toHaveCount(0);
  await button(words.next).click();
  await expect(plannedTask(box, /^PM:/)).toHaveCount(1);
  await button(words.create).click();
  await teamCreated(page);
  const roles = await createdRoles(page);
  expect(roles.map((role) => role.key)).toEqual(["pm", "lead"]);
  for (const role of roles) expect(role).not.toHaveProperty("introduction");
});

// ADE-549: a folder that exists can join the list while nobody starts in it.
const joining = {
  ru: {
    name: "Название",
    folder: "Имя папки латиницей",
    next: "Далее",
    existing: /^Уже есть репозиторий/,
    fresh: /^Новый репозиторий/,
    path: "Папка репозитория",
    list: "Команда",
    nobody: /^Пока никого не запускать/,
    hint: "Проект появится в списке, агентов можно добавить потом.",
    single: /^Один агент/,
    add: "Добавить",
    refused: "Этот проект уже в списке",
    command: "Добавить существующий проект",
    search: "Добавить существ",
    palette: "Палитра команд",
    overview: "Обзор",
    line: "main · агент не запущен",
    idle: "Агент не запущен",
  },
  en: {
    name: "Project name",
    folder: "Folder name in Latin characters",
    next: "Next",
    existing: /^Existing repository/,
    fresh: /^New repository/,
    path: "Repository folder",
    list: "Team",
    nobody: /^Start nobody for now/,
    hint: "The project joins the list; you can add agents later.",
    single: /^One agent/,
    add: "Add",
    refused: "This project is already in the list",
    command: "Add an existing project",
    search: "Add an exist",
    palette: "Command palette",
    overview: "Overview",
    line: "main · no agent running",
    idle: "Agent not started",
  },
} as const;

for (const [language, width] of [
  ["ru", 390],
  ["ru", 1440],
  ["en", 390],
] as const)
  test(`an existing folder joins the list and nobody starts, ${language}-${width}`, async ({
    page,
  }, info) => {
    const text = joining[language];
    const source = "/home/owner/project/warehouse";
    await page.addInitScript(
      (value) => localStorage.setItem("ade.ui.language.v1", value),
      language,
    );
    await openCore(page, width, { registered: true });
    // The palette finds it by its first letters.
    await page.keyboard.press("Control+K");
    await page
      .getByRole("dialog", { name: text.palette, exact: true })
      .getByRole("combobox")
      .fill(text.search);
    const command = page.getByRole("option", {
      name: text.command,
      exact: true,
    });
    await expect(command).toBeVisible();
    await capture(page, info, `549-palette-${language}`);
    await command.click();

    const box = wizard(page, language);
    const button = (name: string) =>
      box.getByRole("button", { name, exact: true });
    const choice = (name: RegExp) => box.getByRole("radio", { name });
    await box.getByLabel(text.name, { exact: true }).fill("Warehouse 2");
    await box.getByLabel(text.folder, { exact: true }).fill("warehouse");
    await button(text.next).click();
    // The choice that the command stands for is made already.
    await expect(choice(text.existing)).toBeChecked();
    const path = box.getByLabel(text.path, { exact: true });
    await expect(path).toHaveValue("/home/owner/project/");
    await path.fill(source);
    await button(text.next).click();

    const team = box.getByRole("list", { name: text.list, exact: true });
    await expect(team).toBeVisible();
    await expect(choice(text.nobody)).not.toBeChecked();
    await choice(text.nobody).check();
    await expect(box.getByText(text.hint, { exact: true })).toBeVisible();
    await expect(team).toHaveCount(0);
    await expect(button(text.next)).toHaveCount(0);
    await capture(page, info, `549-nobody-${language}`);
    // Another choice brings the agents back.
    await choice(text.single).check();
    await expect(team).toBeVisible();
    await expect(button(text.next)).toBeVisible();
    await choice(text.nobody).check();

    // The answer of the core stays in the wizard, and the second try is a new one.
    await button(text.add).click();
    await expect(box.getByText(text.refused)).toBeVisible();
    await capture(page, info, `549-refused-${language}`);
    await button(text.add).click();
    await expect(page.locator("#project-title")).toHaveText("Warehouse 2");
    await expect(
      page.getByRole("tab", { name: text.overview, selected: true }),
    ).toBeVisible();
    await expect(box).toHaveCount(0);
    await capture(page, info, `549-added-${language}`);

    const asked = await sent(page, "project.register");
    expect(asked.map(({ args }) => args)).toEqual(
      Array(2).fill({ path: source, name: "Warehouse 2", key: "warehouse" }),
    );
    expect(asked[0]?.op_id).not.toBe(asked[1]?.op_id);
    for (const op of ["project.plan", "project.create", "agent.start"])
      expect(await sent(page, op), op).toEqual([]);
    expect(
      await page.evaluate(() => sessionStorage.getItem("ade.newProject")),
    ).toBeNull();

    // It stands in the list, and no role was made for it.
    await go(page, "/");
    const card = page.locator(".project-list .project-item");
    await expect(card).toHaveCount(1);
    await expect(card).toHaveAccessibleName("Warehouse 2");
    await expect(card.locator(".project-item-line")).toHaveText(text.line);
    await go(page, "/?section=agents");
    const without = page.locator(".global-roster-teamless [data-project]");
    await expect(without).toHaveCount(1);
    await expect(without).toContainText("Warehouse 2");
    await expect(without).toContainText(text.idle);
    await expect(page.locator(".global-roster .agent-row")).toHaveCount(0);
  });

test("while the project is being added its answers wait, and a refusal frees them", async ({
  page,
}) => {
  const text = joining.ru;
  await openCore(page, 1440, { registered: true, slowRegister: true });
  await start(page);
  const box = wizard(page);
  const button = (name: string) =>
    box.getByRole("button", { name, exact: true });
  const choice = (name: RegExp) => box.getByRole("radio", { name });
  await box.getByLabel(text.name, { exact: true }).fill("Warehouse 2");
  await box.getByLabel(text.folder, { exact: true }).fill("warehouse");
  await next(page);
  await choice(text.existing).check();
  await box
    .getByLabel(text.path, { exact: true })
    .fill("/home/owner/project/warehouse");
  await next(page);
  await choice(text.nobody).check();

  const answers = [
    choice(/^Команда/),
    choice(text.single),
    choice(text.nobody),
    button("Назад"),
    button(text.add),
  ];
  await button(text.add).click();
  await held(page);
  for (const answer of answers) await expect(answer).toBeDisabled();
  await expect(choice(text.nobody)).toBeChecked();

  await release(page);
  await expect(box.getByText(text.refused)).toBeVisible();
  for (const answer of answers) await expect(answer).toBeEnabled();
  // Another answer counts again.
  await choice(text.single).check();
  await expect(button(text.next)).toBeVisible();
  await choice(text.nobody).check();

  await button(text.add).click();
  await held(page);
  for (const answer of answers) await expect(answer).toBeDisabled();
  await release(page);
  await expect(page.locator("#project-title")).toHaveText("Warehouse 2");
  await expect(box).toHaveCount(0);
});

test("«Пока никого не запускать» stands only for a folder that exists", async ({
  page,
}) => {
  const text = joining.ru;
  await openCore(page, 1440);
  await start(page);
  const box = wizard(page);
  const choice = (name: RegExp) => box.getByRole("radio", { name });
  await box.getByLabel(text.name, { exact: true }).fill("Склад");
  await next(page);
  await expect(choice(text.fresh)).toBeChecked();
  await next(page);
  await expect(choice(text.single)).toBeVisible();
  await expect(choice(text.nobody)).toHaveCount(0);

  await page.goBack();
  await choice(text.existing).check();
  await box
    .getByLabel(text.path, { exact: true })
    .fill("/home/owner/project/warehouse");
  await next(page);
  await choice(text.nobody).check();
  // A plan opened by its address has nothing to approve.
  await page.evaluate(() => {
    const url = new URL(location.href);
    url.searchParams.set("new", "plan");
    history.pushState(null, "", url);
    window.dispatchEvent(new PopStateEvent("popstate"));
  });
  await expect(choice(text.nobody)).toBeChecked();
  expect(await sent(page, "project.plan")).toEqual([]);

  // A new repository takes the team that was chosen before.
  await box.getByRole("button", { name: "Назад", exact: true }).click();
  await choice(text.fresh).check();
  await next(page);
  await expect(choice(/^Команда/)).toBeChecked();
  await expect(
    box.getByRole("button", { name: text.next, exact: true }),
  ).toBeVisible();
});

// ADE-817: a missing account never stops the creation of a project, OpenCode 2's included.
const openCodeAccount: Common_Account = {
  ...account,
  id: spare,
  client: "open_code2",
  label: "OpenCode 2",
  home: {
    ...account.home,
    path: "/accounts/open_code2",
    canonical_path: "/accounts/open_code2",
  },
  sign_in: {
    ...account.sign_in,
    state: "configured",
    source: "credential_present",
    method: null,
  },
};

/** Chooses OpenCode 2 in the open settings of a row that has no account for it. */
async function chooseOpenCode(page: Page, row: Locator) {
  const client = row.getByRole("combobox", {
    name: agentWords.ru.client,
    exact: true,
  });
  await client.click();
  const option = page.getByRole("option", { name: /^OpenCode 2/ });
  await expect(option).not.toHaveAttribute("aria-disabled", "true");
  await option.click();
  await expect(client).toHaveText("OpenCode 2");
  // The same words and button as for any other client without an account.
  await expect(row).toContainText("Для OpenCode 2 нет аккаунта");
  await expect(
    row.getByRole("button", { name: "Добавить аккаунт", exact: true }),
  ).toBeVisible();
}

test("@chromium one agent on OpenCode 2 is created without an account, and its model is typed on the card", async ({
  page,
}) => {
  const { button, box, words } = await openSingleAgent(page, "ru", 390, false, {
    noAccounts: true,
    openCode: true,
  });
  const row = box.locator('[data-agent="agent"]');
  await chooseOpenCode(page, row);
  // ADE-817: it has no default model, so no words about one.
  await expect(row.locator(".wizard-member-model")).toHaveText(
    "OpenCode 2, по порядку запуска",
  );
  await button(words.next).click();
  await expect(box).toContainText(
    "Agent: OpenCode 2, аккаунт выберем при запуске",
  );
  await deferCreation(box);
  await expect(page.locator("#project-title")).toHaveText("Shop");
  expect(await createdRoles(page)).toEqual([
    expect.objectContaining({
      key: "agent",
      client: "open_code2",
      start: "later",
    }),
  ]);
  const card = page.locator(".single-agent-card");
  await expect(card).toContainText("Ждёт запуска");
  await expect(card).toContainText("Для OpenCode 2 нет аккаунта");
  const head = card.locator(".single-agent-row-client");
  await expect(head).toHaveText("OpenCode 2");
  await expect(
    card.getByRole("button", { name: "Добавить аккаунт", exact: true }),
  ).toBeVisible();
  expect(await sent(page, "agent.start")).toHaveLength(0);

  await addFixtureAccount(page, openCodeAccount);
  const identifier = card.getByRole("textbox", {
    name: "Идентификатор модели",
    exact: true,
  });
  const start = card.getByRole("button", { name: /^Запустить «/ });
  const form = card.getByText(
    "Поставщик и модель через косую черту, например anthropic/claude-sonnet-5-6.",
    { exact: true },
  );
  const why = card.getByText("Выберите модель", { exact: true });
  await expect(identifier).toBeVisible();
  // There is nothing to choose from, so no list stands over the field.
  await expect(card.getByRole("combobox", { name: "Модель" })).toHaveCount(0);
  await expect(form).toBeVisible();
  await expect(start).toBeDisabled();
  await expect(why).toBeVisible();
  await identifier.fill("claude-sonnet-5-6");
  await expect(start).toBeDisabled();
  await identifier.fill("anthropic//");
  await expect(start).toBeDisabled();
  await expect(form).toBeVisible();
  await expect(why).toHaveCount(0);
  await identifier.fill("anthropic/claude-sonnet-5-6");
  // Typed is not started.
  await expect(head).toHaveText("OpenCode 2");
  await start.click();
  await expect
    .poll(async () => (await sent(page, "agent.start"))[0]?.args)
    .toMatchObject({
      client: "open_code2",
      model: "anthropic/claude-sonnet-5-6",
    });
});

test("@chromium a waiting OpenCode 2 role with a model names it, and the client's name stays whole", async ({
  page,
}) => {
  const card = await openWaitingAgent(page, 390, {
    openCode: true,
    openCodeWaiting: "openrouter/anthropic/claude-sonnet-5-6",
  });
  const head = card.locator(".single-agent-row-client");
  await expect(head).toContainText("claude-sonnet-5-6", { ignoreCase: true });
  // The narrow card keeps the client's name on one line; the model wraps.
  const nameLines = await head.locator(".client-name").evaluate((element) => {
    const name = [...element.childNodes].find((node) =>
      node.textContent?.startsWith("OpenCode 2"),
    );
    if (!name) return 0;
    const range = document.createRange();
    range.selectNodeContents(name);
    return range.getClientRects().length;
  });
  expect(nameLines).toBe(1);
});

test("@chromium a model typed on the card stays when a later plan answer names one", async ({
  page,
}) => {
  const card = await openWaitingAgent(page, 1440, {
    openCode: true,
    openCodeWaiting: true,
    waitingPlan: true,
  });
  const planNext = (next: { account_id?: string; model: string }) =>
    page.evaluate((next) => {
      (
        window as unknown as { ADE_PLAN_NEXT: (value: typeof next) => void }
      ).ADE_PLAN_NEXT(next);
    }, next);
  // The plan's first account comes without a model.
  await planNext({ model: "" });
  await addFixtureAccount(page, { ...openCodeAccount, is_default: false });
  const identifier = card.getByRole("textbox", {
    name: "Идентификатор модели",
    exact: true,
  });
  const typed = "openrouter/anthropic/claude-sonnet-5-6";
  await identifier.fill(typed);
  // The later answer moves to another account and names a model of its own.
  const later = "01a254c3-1000-7004-8004-5eed00000817";
  await planNext({ account_id: later, model: "anthropic/claude-haiku-5" });
  await addFixtureAccount(page, {
    ...openCodeAccount,
    id: later,
    label: "OpenCode 2 позже",
    is_default: false,
  });
  await expect(card).toContainText("OpenCode 2 позже");
  await expect(identifier).toHaveValue(typed);
  await card.getByRole("button", { name: /^Запустить «/ }).click();
  await expect
    .poll(async () => (await sent(page, "agent.start"))[0]?.args)
    .toMatchObject({ expect_account_id: later, model: typed });
});

test("@chromium a team's PM and an added role take OpenCode 2 without an account and wait", async ({
  page,
}) => {
  const { words, box, button, form } = await openAgentsStep(page, "ru", 1440, {
    noAccounts: true,
    openCode: true,
  });
  const choose = async (agent: string) => {
    const row = box.locator(`[data-agent="${agent}"]`);
    await row.locator("button[aria-expanded]").first().click();
    await chooseOpenCode(page, row);
  };
  await choose("pm");
  await button(words.add).click();
  await fillRole(page, form, words);
  await form.getByRole("button", { name: words.confirm, exact: true }).click();
  await choose("added-0");
  await button(words.next).click();
  await deferCreation(box);
  await expect(page.locator("#project-title")).toHaveText("Shop");
  expect(await createdRoles(page)).toEqual([
    expect.objectContaining({
      key: "pm",
      client: "open_code2",
      start: "later",
    }),
    expect.objectContaining({ key: "lead", start: "later" }),
    expect.objectContaining({ client: "open_code2", start: "later" }),
  ]);
  const pm = agentsPanel(page).getByRole("group", { name: "PM", exact: true });
  await expect(pm).toContainText("Ждёт запуска");
  await expect(pm.locator(".agent-row-model")).toHaveText("OpenCode 2");
  await expect(pm).toContainText("Для OpenCode 2 нет аккаунта");
  await expect(
    pm.getByRole("button", { name: "Добавить аккаунт", exact: true }),
  ).toBeVisible();
  expect(await sent(page, "agent.start")).toHaveLength(0);
});

test(
  "ADE-913 releasing Space from Sign in cannot start the agent after the account becomes ready",
  { tag: "@webkit" },
  async ({ page }) => {
    const { setup, start } = await createWaitingAccount(page, 1440);
    await setup.getByRole("button", { name: "Закрыть", exact: true }).click();
    const signIn = page
      .locator(".single-agent-card .saved-role-start")
      .getByRole("button", { name: "Войти", exact: true });
    await signIn.focus();
    await page.keyboard.down("Space");
    await addFixtureAccount(page);
    await expect(start).toBeEnabled();
    await page.keyboard.up("Space");
    expect(await sent(page, "agent.start")).toEqual([]);
    await expect(start).toBeFocused();

    await addFixtureAccount(page, {
      ...account,
      sign_in: { ...account.sign_in, state: "signed_out" },
    });
    await expect(signIn).toBeFocused();
  },
);

const unreadableGitFile =
  "~/.config/git/owner-configuration-for-the-long-running-team-and-its-repositories.gitconfig";

const unreadableGitWords = {
  en: {
    detailed: `Git cannot read your settings: ${unreadableGitFile}, line 7. Fix the file and try again.`,
    fileOnly: `Git cannot read your settings: ${unreadableGitFile}. Fix the file and try again.`,
    generic: "Could not read your Git settings. Fix the file and try again.",
  },
  ru: {
    detailed: `Git не может прочитать ваши настройки: ${unreadableGitFile}, строка 7. Исправьте файл и попробуйте снова.`,
    fileOnly: `Git не может прочитать ваши настройки: ${unreadableGitFile}. Исправьте файл и попробуйте снова.`,
    generic:
      "Не удалось прочитать настройки Git. Исправьте файл и попробуйте снова.",
  },
} as const;

for (const language of ["en", "ru"] as const) {
  for (const shape of ["detailed", "fileOnly", "generic"] as const) {
    for (const width of shape === "fileOnly" ? [390] : [390, 800]) {
      test(
        `unreadable Git configuration ${shape} ${language} ${width}`,
        {
          tag: "@nightly-webkit",
          annotation: [
            {
              type: "why-widths",
              description:
                "The narrow phone and the 800×600 window wrap the warning differently near the Create footer.",
            },
            {
              type: "why-languages",
              description:
                "Both localized warnings must fit above Create with the actual translated text and long path.",
            },
            {
              type: "why-engines",
              description:
                "Chromium covers the project flow on each change. WebKit checks the window layout at night.",
            },
          ],
        },
        async ({ page }, info) => {
          const problem =
            shape === "detailed"
              ? { file: unreadableGitFile, line: 7 }
              : shape === "fileOnly"
                ? { file: unreadableGitFile }
                : {};
          const { box, button, words, own, field } = await openSingleAgent(
            page,
            language,
            width,
            true,
            { gitConfigProblem: problem },
          );
          await page.setViewportSize({
            width,
            height: width === 800 ? 600 : 844,
          });
          const typed = "Keep this introduction for the second try.";
          await field.fill(typed);
          await button(words.next).click();
          const warning = box.getByText(unreadableGitWords[language][shape], {
            exact: true,
          });
          await expect(warning).toBeInViewport({ ratio: 1 });
          await expect(button(words.create)).toBeDisabled();
          expect(await sent(page, "project.create")).toHaveLength(0);
          const commit =
            language === "en"
              ? "Make an empty first commit"
              : "Сделает пустой первый коммит";
          await expect(box.getByText(commit, { exact: true })).toBeVisible();
          if (shape !== "fileOnly") {
            await page.evaluate(() =>
              document.fonts.ready.then(() => undefined),
            );
            expect(await horizontalOverflow(page)).toEqual([]);
            await shot(page, {
              path: info.outputPath(
                `${info.project.name}-${width}-git-config-${language}-${shape}.png`,
              ),
              animations: "disabled",
            });
          }

          await button(words.back).click();
          const introduction = box.getByLabel(own.field, { exact: true });
          if (!(await introduction.isVisible()))
            await button(words.setUp(own.agent)).click();
          await expect(introduction).toHaveValue(typed);
          await page.evaluate(() =>
            (
              window as unknown as { ADE_CLEAR_GIT_CONFIG: () => void }
            ).ADE_CLEAR_GIT_CONFIG(),
          );
          await button(words.next).click();
          await expect(button(words.create)).toBeEnabled();
          await button(words.create).click();
          await expect
            .poll(() => sent(page, "project.create"))
            .toMatchObject([{ args: { args: { name: "Shop" } } }]);
        },
      );
    }
  }
}

async function gitPlanControl(page: Page, op: "hold" | "release" | "repair") {
  await page.evaluate((op) => {
    const control = window as unknown as {
      ADE_HOLD_GIT_PLAN: () => void;
      ADE_RELEASE_GIT_PLAN: () => void;
      ADE_CLEAR_GIT_CONFIG: () => void;
    };
    switch (op) {
      case "hold":
        control.ADE_HOLD_GIT_PLAN();
        return;
      case "release":
        control.ADE_RELEASE_GIT_PLAN();
        return;
      case "repair":
        control.ADE_CLEAR_GIT_CONFIG();
    }
  }, op);
}

test(
  "unreadable Git configuration can be checked again without losing the draft",
  { tag: "@webkit" },
  async ({ page }, info) => {
    const { box, button, words, field } = await openSingleAgent(
      page,
      "en",
      390,
      true,
      {
        gitConfigProblem: { file: unreadableGitFile, line: 7 },
      },
    );
    await page.setViewportSize({ width: 390, height: 844 });
    const typed = "Keep the project introduction when checking again.";
    await field.fill(typed);
    await button(words.next).click();
    const retry = button("Check again");
    const waiting = button("Checking…");
    const create = button(words.create);
    const card = box.locator(".wizard-problems");
    await expect(retry).toBeInViewport({ ratio: 1 });
    await expect(create).toBeDisabled();
    await shot(page, {
      path: info.outputPath(
        `${info.project.name}-390-git-config-check-again.png`,
      ),
      animations: "disabled",
    });
    const original = (await sent(page, "project.plan")).at(-1)?.args;
    expect(original).toMatchObject({
      args: { roles: [{ introduction: typed }] },
    });
    const first = (await sent(page, "project.plan")).length;

    await gitPlanControl(page, "hold");
    await retry.focus();
    await retry.press("Enter");
    await expect(waiting).toBeDisabled();
    await expect(waiting).toBeFocused();
    await waiting.press("Enter");
    expect(await sent(page, "project.plan")).toHaveLength(first + 1);
    await gitPlanControl(page, "release");
    await expect(retry).toBeFocused();
    await expect(
      card.getByText(unreadableGitWords.en.detailed, { exact: true }),
    ).toBeInViewport({ ratio: 1 });
    await expect(create).toBeDisabled();
    expect((await sent(page, "project.plan")).at(-1)?.args).toEqual(original);
    expect(await sent(page, "project.create")).toHaveLength(0);

    await gitPlanControl(page, "repair");
    await retry.press("Enter");
    await expect(create).toBeFocused();
    await expect(create).toBeEnabled();
    await expect(card).toHaveCount(0);
    expect(await sent(page, "project.plan")).toHaveLength(first + 2);
    expect((await sent(page, "project.plan")).at(-1)?.args).toEqual(original);
    await create.click();
    await expect
      .poll(() => sent(page, "project.create"))
      .toMatchObject([{ args: original }]);
  },
);

test(
  "unreadable Git configuration reply does not reopen the plan after Back",
  { tag: "@webkit" },
  async ({ page }) => {
    const { box, button, words, own, field } = await openSingleAgent(
      page,
      "ru",
      390,
      true,
      {
        gitConfigProblem: {},
      },
    );
    await field.fill("Вводная остаётся при возврате.");
    await button(words.next).click();
    const retry = button("Проверить снова");
    await expect(
      box.getByText(unreadableGitWords.ru.generic, { exact: true }),
    ).toBeVisible();
    await gitPlanControl(page, "hold");
    await retry.focus();
    await retry.press("Enter");
    await expect(button("Проверяем…")).toBeFocused();
    await button(words.back).click();
    const next = button(words.next);
    await expect(next).toBeVisible();
    await next.focus();
    await gitPlanControl(page, "repair");
    await gitPlanControl(page, "release");
    await page.evaluate(
      () => new Promise<void>((done) => requestAnimationFrame(() => done())),
    );
    await expect(next).toBeFocused();
    await expect(button(words.create)).toHaveCount(0);
    const introduction = box.getByLabel(own.field, { exact: true });
    if (!(await introduction.isVisible()))
      await button(words.setUp(own.agent)).click();
    await expect(introduction).toHaveValue("Вводная остаётся при возврате.");
    expect(await sent(page, "project.create")).toHaveLength(0);
  },
);
