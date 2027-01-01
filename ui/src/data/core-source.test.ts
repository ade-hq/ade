import { createRoot, flush } from "solid-js";
import { afterEach, describe, expect, it, vi } from "vitest";
import { BridgeError } from "../ipc/carriers";
import type { CarrierHandlers } from "../ipc/carriers";
import { CoreClient, CoreError, type EarlyReads } from "../ipc/client";
import { CoreHarness, type Request } from "../ipc/fake/harness";
import { fixtureWelcome } from "../ipc/fake/core";
import type { ClientFrame, ServerFrame } from "../ipc/wire";
import type {
  Common_AdapterRole,
  Common_Project,
  Common_Worktree,
} from "../ipc/wire.generated";
import {
  createCoreSource,
  projectList,
  projectWorktrees,
  toProject,
} from "./core-source";
import { createDemoSource } from "./demo-source";
import { notConnected } from "./start-reason";
import { describeError } from "../core/errors";
import { createStartReads } from "../core/start-reads";
import { createSingleStartSelection } from "../core/start-selection";
import { strings } from "../strings";

const epoch = fixtureWelcome.core.instance_id;
const at = "2026-12-09T00:00:00.000Z";
const root = "/home/owner/project";

function project(id: string, name: string): Common_Project {
  return {
    id,
    key: name,
    name,
    path: `${root}/${name}`,
    canonical_path: `${root}/${name}`,
    common_dir: `${root}/${name}/.git`,
    default_branch: "main",
    state: "ok",
    origin: { kind: "local" },
    summary: {
      worktrees: {
        total: 2,
        sibling: 1,
        external: 0,
        missing: 0,
        possible_survivors: 0,
      },
      terminals: { running: 0 },
    },
    added_at: at,
  };
}

function worktree(
  id: string,
  projectId: string,
  location: Common_Worktree["location"],
  path: string,
): Common_Worktree {
  return {
    id,
    project_id: projectId,
    path,
    canonical_path: path,
    location,
    origin: location === "sibling" ? "ade" : "discovered",
    task: location === "sibling" ? (path.split("/").at(-1) ?? null) : null,
    branch: "main",
    head: null,
    base_commit: null,
    state: "ready",
    locked: null,
    prunable: null,
    path_issue: null,
    holders: [],
    created_at: at,
    updated_at: at,
  };
}

const alpha = project("01a254bc-f780-7001-8001-000000000001", "alpha");
const beta = project("01a254bc-f780-7001-8001-000000000002", "beta");
const alphaMain = worktree("w1", alpha.id, "main", `${root}/alpha`);
const alphaTask = worktree(
  "w2",
  alpha.id,
  "sibling",
  `${root}/.worktrees/alpha/task-1`,
);
const alphaOutside = worktree("w3", alpha.id, "external", "/srv/alpha-x");
const betaMain = worktree("w4", beta.id, "main", `${root}/beta`);

function status(state: string) {
  return {
    core: {
      version: "0.1.0",
      instance_id: epoch,
      boot: "test",
      state,
      started_at: at,
    },
    projects_root: root,
  };
}

describe("projects source mapping", () => {
  it("keeps the project fields the shell shows", () => {
    expect(toProject(alpha)).toEqual({
      id: alpha.id,
      key: "alpha",
      name: "alpha",
      path: `${root}/alpha`,
      canonical_path: `${root}/alpha`,
      default_branch: "main",
      state: "ok",
      summary: {
        worktrees: { total: 2, sibling: 1, external: 0, missing: 0 },
        terminals: { running: 0 },
      },
    });
  });

  it("carries a pause only for a paused project (ADE-549)", () => {
    expect(toProject({ ...alpha, paused: true }).paused).toBe(true);
    expect(toProject(alpha)).not.toHaveProperty("paused");
  });

  it("lists one project's worktrees, main first, then beside it, then outside", () => {
    const listed = projectWorktrees(
      [alphaOutside, betaMain, alphaTask, alphaMain],
      alpha.id,
    );
    expect(listed.map(({ id }) => id)).toEqual(["w1", "w2", "w3"]);
    expect(listed[1]).toEqual({
      id: "w2",
      project_id: alpha.id,
      path: `${root}/.worktrees/alpha/task-1`,
      location: "sibling",
      task: "task-1",
      branch: "main",
      state: "ready",
      created_at: at,
    });
  });

  it("orders projects by name", () => {
    expect(projectList([beta, alpha]).map(({ name }) => name)).toEqual([
      "alpha",
      "beta",
    ]);
  });
});

function serve(core: CoreHarness, states: string[] = ["ready"]) {
  const pending = [...states];
  core.onRequest = (request: Request) => {
    if (request.op === "core.status")
      core.reply(request, status(pending.shift() ?? "ready"));
    else if (request.op === "events.subscribe")
      core.reply(
        request,
        {
          sub: 1,
          cursor: { epoch, ev: 5 },
          snapshot: {
            projects: [beta, alpha],
            worktrees: [alphaTask, alphaMain, betaMain],
            operations: [],
          },
        },
        5,
      );
  };
}

const immediate = () => Promise.resolve();

/** The client writes a request a few microtasks after the call. */
async function sent(core: CoreHarness, op: string): Promise<Request> {
  await vi.waitFor(() => expect(core.requests.at(-1)?.op).toBe(op));
  const request = core.requests.at(-1);
  if (!request) throw new Error(`No ${op} request`);
  return request;
}

describe("core-backed projects source", () => {
  it("shares one fresh account read after events in the same turn", async () => {
    const core = new CoreHarness();
    serve(core);
    const source = createCoreSource({
      connect: () =>
        core.connect({ ...fixtureWelcome, features: ["accounts", "usage"] }),
      listRepositories: async () => [],
      wait: immediate,
    });
    source.start();
    try {
      await source.listProjects();
      const accounts = source.core.accounts();
      if (!accounts) throw new Error("No account actions");
      const requests = () =>
        core.requests.filter(({ op }) => op === "account.project.get");
      const settings = (autoMove: boolean) => ({
        project_id: alpha.id,
        auto_move: autoMove,
        allowed: [],
      });
      const original = accounts.getProject(alpha.id);
      const same = accounts.getProject(alpha.id);
      const first = await sent(core, "account.project.get");

      core.frame({
        t: "evt",
        sub: 1,
        ev: 6,
        name: "account.project.updated",
        data: { settings: settings(true) },
      });
      const afterSettings = accounts.getProject(alpha.id);
      core.frame({
        t: "evt",
        sub: 1,
        ev: 7,
        name: "usage.changed",
        data: {
          project_id: beta.id,
          first_hour: at,
          last_hour: at,
          account_ids: [],
        },
      });
      const afterUsage = accounts.getProject(alpha.id);
      await Promise.resolve();
      expect(requests()).toEqual([first]);
      core.reply(first, { settings: settings(false) }, 7);
      for (const answer of [original, same])
        expect(await answer).toEqual({ settings: settings(false) });
      await vi.waitFor(() => expect(requests()).toHaveLength(2));
      const refreshed = await sent(core, "account.project.get");
      const whileFreshIsPending = accounts.getProject(alpha.id);
      core.reply(refreshed, { settings: settings(true) }, 7);
      for (const answer of [afterSettings, afterUsage, whileFreshIsPending])
        expect(await answer).toEqual({ settings: settings(true) });
      expect(requests()).toEqual([first, refreshed]);

      const refused = accounts.getProject(alpha.id);
      const rejection = expect(refused).rejects.toMatchObject({
        code: "store_unavailable",
      });
      await vi.waitFor(() => expect(requests()).toHaveLength(3));
      const third = await sent(core, "account.project.get");
      core.frame({
        t: "evt",
        sub: 1,
        ev: 8,
        name: "account.project.updated",
        data: { settings: settings(false) },
      });
      const next = accounts.getProject(alpha.id);
      core.refuse(
        third,
        {
          code: "store_unavailable",
          message: "Store is unavailable",
          retryable: true,
          admitted: false,
          details: {},
        },
        8,
      );
      await rejection;
      await vi.waitFor(() => expect(requests()).toHaveLength(4));
      core.reply(
        await sent(core, "account.project.get"),
        { settings: settings(false) },
        8,
      );
      expect(await next).toEqual({ settings: settings(false) });
    } finally {
      source.stop();
    }
  });

  it("lists the core's projects and worktrees and follows its events", async () => {
    const core = new CoreHarness();
    serve(core);
    const source = createCoreSource({
      connect: () => core.connect(),
      listRepositories: async () => [],
      wait: immediate,
    });
    const projects = source.listProjects();
    source.start();
    expect((await projects).map(({ name }) => name)).toEqual(["alpha", "beta"]);
    flush();
    expect(source.core.connection()).toEqual({ state: "live" });
    expect(source.core.projectsRoot()).toBe(root);
    expect((await source.listWorktrees(alpha.id)).map(({ id }) => id)).toEqual([
      "w1",
      "w2",
    ]);

    core.frame({
      t: "evt",
      sub: 1,
      ev: 6,
      name: "worktree.added",
      data: { worktree: alphaOutside },
    });
    flush();
    expect((await source.listWorktrees(alpha.id)).map(({ id }) => id)).toEqual([
      "w1",
      "w2",
      "w3",
    ]);
    core.frame({
      t: "evt",
      sub: 1,
      ev: 7,
      name: "worktree.removed",
      data: { worktree_id: "w2", project_id: alpha.id },
    });
    flush();
    expect((await source.listWorktrees(alpha.id)).map(({ id }) => id)).toEqual([
      "w1",
      "w3",
    ]);
    source.stop();
  });

  it("waits for a starting core before it subscribes", async () => {
    const core = new CoreHarness();
    serve(core, ["starting", "starting", "ready"]);
    const source = createCoreSource({
      connect: () => core.connect(),
      listRepositories: async () => [],
      wait: immediate,
    });
    source.start();
    await source.listProjects();
    expect(core.requests.map(({ op }) => op)).toEqual([
      "core.status",
      "core.status",
      "core.status",
      "events.subscribe",
    ]);
    source.stop();
  });

  it("sends actions with operation ids and reports the core's phase and errors", async () => {
    const core = new CoreHarness();
    serve(core);
    const source = createCoreSource({
      connect: () => core.connect(),
      listRepositories: async () => [],
      wait: immediate,
    });
    source.start();
    await source.listProjects();

    const tracked: string[] = [];
    const register = source.core.registerProject(`${root}/gamma`, (opId) =>
      tracked.push(opId),
    );
    const request = await sent(core, "project.register");
    expect(request).toMatchObject({
      op: "project.register",
      args: { path: `${root}/gamma` },
      op_id: tracked[0],
    });
    core.frame({
      t: "evt",
      sub: 1,
      ev: 8,
      name: "operation.updated",
      data: {
        operation: {
          op_id: tracked[0] ?? "",
          op: "project.register",
          state: "running",
          phase: "prepared",
          created_at: at,
          updated_at: at,
        },
      },
    });
    flush();
    expect(source.core.phase(tracked[0] ?? "")).toBe("prepared");
    core.reply(request, {
      project: project("01a254bc-f780-7001-8001-000000000003", "gamma"),
      outcome: "registered",
    });
    await expect(register).resolves.toMatchObject({ name: "gamma" });

    const create = source.core.createWorktree({
      projectId: alpha.id,
      task: "task-2",
      branch: "task-2",
      base: "main",
    });
    const created = await sent(core, "worktree.create");
    expect(created).toMatchObject({
      op: "worktree.create",
      args: {
        project_id: alpha.id,
        task: "task-2",
        branch: { name: "task-2", mode: "new" },
        base: { ref: "main" },
      },
    });
    expect(created.op_id).toMatch(/^[0-9a-f]{8}-[0-9a-f]{4}-7/);
    core.refuse(created, {
      code: "branch_exists",
      message: "branch task-2 exists",
      retryable: false,
      admitted: false,
      details: {},
    });
    await expect(create).rejects.toBeInstanceOf(CoreError);

    const remove = source.core.removeWorktree({
      worktreeId: "w2",
      confirmExternal: false,
    });
    const removal = await sent(core, "worktree.remove");
    expect(removal.args).toEqual({ worktree_id: "w2" });
    core.reply(removal, {});
    await remove;
    source.stop();
  });

  it("confirms an external removal and has the core read Git again", async () => {
    const core = new CoreHarness();
    serve(core);
    const source = createCoreSource({
      connect: () => core.connect(),
      listRepositories: async () => [],
      wait: immediate,
    });
    const projects = source.listProjects();
    source.start();
    await projects;

    // The owner confirmed the external path in the row (core-ipc 4.4.3).
    const remove = source.core.removeWorktree({
      worktreeId: "w3",
      confirmExternal: true,
    });
    const removal = await sent(core, "worktree.remove");
    expect(removal.args).toEqual({ worktree_id: "w3", confirm_external: true });
    core.reply(removal, {});
    await remove;

    // Opening the Worktree tab reconciles with Git (core-ipc 4.4.1).
    const reconcile = source.core.reconcileWorktrees(alpha.id);
    const listing = await sent(core, "worktree.list");
    expect(listing.args).toEqual({ project_id: alpha.id });
    core.reply(listing, { worktrees: [] });
    await reconcile;
    source.stop();
  });

  it("hands on what the core says of the branch of a removed worktree", async () => {
    const core = new CoreHarness();
    serve(core);
    const source = createCoreSource({
      connect: () => core.connect(),
      listRepositories: async () => [],
      wait: immediate,
    });
    const projects = source.listProjects();
    source.start();
    await projects;
    const remove = source.core.removeWorktree({
      worktreeId: "w2",
      confirmExternal: false,
      deleteBranch: true,
    });
    const branch = { outcome: "kept", reason: "not_merged" };
    core.reply(await sent(core, "worktree.remove"), { branch });
    await expect(remove).resolves.toEqual(branch);
    source.stop();
  });

  it("removes a folder of the cleanup list with what the list showed", async () => {
    const core = new CoreHarness();
    serve(core);
    const source = createCoreSource({
      connect: () => core.connect(),
      listRepositories: async () => [],
      wait: immediate,
    });
    const projects = source.listProjects();
    source.start();
    await projects;

    // A detached folder has no branch, and the core compares that too.
    const head = "a".repeat(40);
    let operation = "";
    const remove = source.core.cleanWorktree(
      { worktreeId: "w2", branch: null, head },
      (id) => (operation = id),
    );
    const removal = await sent(core, "worktree.remove");
    expect(removal.args).toEqual({
      worktree_id: "w2",
      cleanup: { branch: null, head },
    });
    expect(operation).toBe(removal.op_id);
    core.reply(removal, {});
    await remove;
    source.stop();
  });

  it("reads a project's worktrees at once once the core has published them", async () => {
    const core = new CoreHarness();
    serve(core);
    const source = createCoreSource({
      connect: () => core.connect(),
      listRepositories: async () => [],
      wait: immediate,
    });
    // Nothing is known before the first snapshot, and that is not an empty list.
    expect(source.core.worktrees(alpha.id)).toBeNull();
    const projects = source.listProjects();
    source.start();
    await projects;
    expect(source.core.worktrees(alpha.id)?.map(({ id }) => id)).toEqual([
      "w1",
      "w2",
    ]);
    expect(source.core.worktrees("no-such-project")).toEqual([]);
    source.stop();
  });

  it("keeps a worktree's object and a project's list while nothing in them changed (ADE-1238)", async () => {
    const core = new CoreHarness();
    // Three cores, one after the other: each return brings a whole snapshot.
    const instances = [
      epoch,
      "01a254bc-f780-7001-8001-0000000000ee",
      "01a254bc-f780-7001-8001-0000000000ef",
    ];
    let attempts = 0;
    let known = [alphaTask, alphaMain, betaMain];
    const instance = () => instances[attempts - 1] ?? epoch;
    core.onRequest = (request: Request) => {
      if (request.op === "core.status")
        core.reply(request, {
          ...status("ready"),
          core: { ...status("ready").core, instance_id: instance() },
        });
      else if (request.op === "events.subscribe")
        core.reply(
          request,
          {
            sub: 1,
            cursor: { epoch: instance(), ev: 5 },
            snapshot: {
              projects: [beta, alpha],
              // As from the wire: every answer carries objects of its own.
              worktrees: known.map((item) => ({ ...item })),
              operations: [],
            },
          },
          5,
        );
    };
    let release = () => {};
    const source = createCoreSource({
      connect: () => {
        attempts += 1;
        return core.connect({
          ...fixtureWelcome,
          core: { ...fixtureWelcome.core, instance_id: instance() },
        });
      },
      listRepositories: async () => [],
      wait: () => new Promise<void>((resolve) => (release = resolve)),
    });
    const settled = (state: string) =>
      vi.waitFor(() => expect(source.core.connection().state).toBe(state));
    const event = (ev: number, worktree: Common_Worktree) =>
      core.frame({
        t: "evt",
        sub: 1,
        ev,
        name: "worktree.updated",
        data: { worktree },
      });
    source.start();
    try {
      await source.listProjects();
      await settled("live");
      const first = source.core.worktrees(alpha.id);
      expect(first?.map(({ id }) => id)).toEqual(["w1", "w2"]);
      // The same question twice is one list, not two equal ones.
      expect(source.core.worktrees(alpha.id)).toBe(first);

      // Another core answers with the same folders.
      core.disconnect();
      await settled("failed");
      release();
      await settled("live");
      expect(attempts).toBe(2);
      const back = source.core.worktrees(alpha.id);
      expect(back).toBe(first);
      expect(back?.[0]).toBe(first?.[0]);
      expect(back?.[1]).toBe(first?.[1]);

      // An event that says of a folder what is already known touches nothing.
      event(6, { ...alphaTask, updated_at: "2026-12-10T00:00:00.000Z" });
      flush();
      expect(source.core.worktrees(alpha.id)).toBe(first);

      // One folder changed: its row is new, the other one is the same object.
      event(7, { ...alphaTask, branch: "task-1" });
      flush();
      const changed = source.core.worktrees(alpha.id);
      expect(changed).not.toBe(first);
      expect(changed?.[0]).toBe(first?.[0]);
      expect(changed?.[1]).not.toBe(first?.[1]);
      expect(changed?.[1]?.branch).toBe("task-1");

      // A folder of another project leaves this project's list as it was.
      event(8, { ...betaMain, branch: "other" });
      flush();
      expect(source.core.worktrees(alpha.id)).toBe(changed);
      expect(source.core.worktrees(beta.id)?.[0]?.branch).toBe("other");

      // The same holds after the next snapshot.
      known = [{ ...alphaTask, branch: "task-1" }, alphaMain, betaMain];
      core.disconnect();
      await settled("failed");
      release();
      await settled("live");
      expect(attempts).toBe(3);
      expect(source.core.worktrees(alpha.id)).toBe(changed);
    } finally {
      source.stop();
    }
  });

  it("reads roles again after a lag expires the subscription cursor", async () => {
    const core = new CoreHarness();
    const pm: Common_AdapterRole = {
      id: "01a254bc-f780-7001-8001-000000000003",
      project_id: alpha.id,
      key: "pm",
      title: "PM",
      client: "claude_code",
      model: null,
      effort: null,
      worktree_id: null,
      terminal_id: null,
      session: null,
      history: [],
      state: "never_started",
      created_at: at,
      updated_at: at,
      removed_at: null,
    };
    let subscriptions = 0;
    core.onRequest = (request) => {
      if (request.op === "core.status") core.reply(request, status("ready"));
      if (request.op === "events.subscribe") {
        subscriptions += 1;
        if (subscriptions === 2) {
          core.refuse(
            request,
            {
              code: "cursor_expired",
              admitted: false,
              retryable: false,
              message: "gone",
              details: {},
            },
            10,
          );
        } else {
          core.reply(
            request,
            {
              sub: subscriptions,
              cursor: { epoch, ev: subscriptions === 1 ? 5 : 10 },
              snapshot: { projects: [alpha] },
            },
            subscriptions === 1 ? 5 : 10,
          );
        }
      }
      if (request.op === "control.approval.list")
        core.reply(request, { approvals: [] });
      if (request.op === "control.session.list")
        core.reply(request, { sessions: [] });
      if (request.op === "account.client_icons")
        core.reply(request, { icons: [] });
    };
    const source = createCoreSource({
      connect: () =>
        core.connect({
          ...fixtureWelcome,
          features: ["agents", "accounts", "control"],
        }),
      listRepositories: async () => [],
      wait: immediate,
    });
    const liveRoles = () => source.liveRoles?.(alpha.id);
    const roleReads = () =>
      core.requests.filter((request) => request.op === "role.list");
    source.start();
    try {
      await source.listProjects();
      await vi.waitFor(() => expect(roleReads()).toHaveLength(1));
      expect(liveRoles()).toBeNull();
      core.reply(roleReads()[0]!, { roles: [pm] }, 5);
      await vi.waitFor(() => expect(liveRoles()).toEqual([pm]));

      core.frame({
        t: "evt",
        sub: 1,
        name: "events.lagged",
        data: { cursor: { epoch, ev: 5 } },
      });
      await vi.waitFor(() => expect(roleReads()).toHaveLength(2));
      expect(liveRoles()).toBeNull();
      const afterReload = { ...pm, title: "Project PM" };
      core.reply(roleReads()[1]!, { roles: [afterReload] }, 10);
      await vi.waitFor(() => expect(liveRoles()).toEqual([afterReload]));
    } finally {
      source.stop();
    }
  });

  it("keeps the last welcome's word on role control while the connection is down", async () => {
    const core = new CoreHarness();
    serve(core);
    const welcomes = [["control"], ["control"], []].map((offered) => ({
      ...fixtureWelcome,
      features: ["create_project", ...offered],
    }));
    let release = () => {};
    let attempts = 0;
    const source = createCoreSource({
      connect: () => core.connect(welcomes[attempts++]),
      listRepositories: async () => [],
      // The backoff lasts until the test lets the window connect again.
      wait: () => new Promise<void>((resolve) => (release = resolve)),
    });
    const settled = (state: string) =>
      vi.waitFor(() => expect(source.core.connection().state).toBe(state));
    source.start();
    try {
      await source.listProjects();
      await settled("live");
      const creation = source.core.creation();
      expect(creation?.roleControl()).toBe(true);
      core.disconnect();
      await settled("failed");
      expect(creation?.roleControl()).toBe(true);
      release();
      await settled("live");
      expect(creation?.roleControl()).toBe(true);
      core.disconnect();
      await settled("failed");
      release();
      await settled("live");
      // Another core answered, without the feature.
      expect(attempts).toBe(3);
      expect(creation?.roleControl()).toBe(false);
    } finally {
      source.stop();
    }
  });

  it("shows a failed connection and connects again on retry", async () => {
    const core = new CoreHarness();
    serve(core);
    let attempts = 0;
    let wake: (() => void) | undefined;
    const source = createCoreSource({
      connect: () => {
        attempts += 1;
        return attempts === 1
          ? Promise.reject(new BridgeError("core_unreachable", "no endpoint"))
          : core.connect();
      },
      listRepositories: async () => [],
      wait: (_ms, cancel) =>
        new Promise<void>((resolve) => {
          wake = resolve;
          void cancel.then(resolve);
        }),
    });
    source.start();
    await vi.waitFor(() =>
      expect(source.core.connection().state).toBe("failed"),
    );
    const failed = source.core.connection();
    expect(failed.state === "failed" && failed.error).toMatchObject({
      code: "core_unreachable",
    });
    await expect(source.core.registerProject("/x")).rejects.toThrow(
      "disconnected",
    );
    source.core.retry();
    await source.listProjects();
    flush();
    expect(attempts).toBe(2);
    expect(source.core.connection()).toEqual({ state: "live" });
    wake?.();
    source.stop();
  });
});

const own = "0.1.0-8+8e1a3c5b7d9f";
const old = "0.1.0-7+3c5e7a9b1d2f";

function welcomeOf(build: string | undefined) {
  return {
    ...fixtureWelcome,
    core: {
      ...fixtureWelcome.core,
      ...(build === undefined ? {} : { build }),
    },
  };
}

/** A core whose `terminal.list` answers with `states`, whatever the snapshot said. */
function serveList(core: CoreHarness, states: () => string[]) {
  serve(core);
  const base = core.onRequest;
  core.onRequest = (request) => {
    if (request.op === "terminal.list")
      core.reply(request, {
        terminals: states().map((state) => ({ state })),
      });
    else base?.(request);
  };
}

function packaged(sibling: string | null = own, development = false) {
  return async () => ({ own, development, sibling });
}

describe("build check (ADE-10r)", () => {
  async function check(
    core: string | undefined,
    desktopBuild?: () => Promise<{
      own: string;
      development: boolean;
      sibling: string | null;
    }>,
  ) {
    const harness = new CoreHarness();
    serve(harness);
    const source = createCoreSource({
      connect: () => harness.connect(welcomeOf(core)),
      listRepositories: async () => [],
      wait: immediate,
      ...(desktopBuild ? { desktopBuild } : {}),
    });
    source.start();
    await source.listProjects();
    // Past every pending microtask, the window's own build read included.
    await new Promise((resolve) => setTimeout(resolve, 0));
    flush();
    const found = source.core.buildCheck();
    source.stop();
    return found;
  }

  it("shows nothing while the core is from the window's build", async () => {
    expect(await check(own, packaged())).toBe(null);
  });

  it("offers the restart when the sibling core is the window's build", async () => {
    expect(await check(old, packaged())).toEqual({
      own,
      core: old,
      remedy: "restart",
    });
    expect(await check(undefined, packaged())).toEqual({
      own,
      core: null,
      remedy: "restart",
    });
  });

  it("offers no restart without a sibling core of the window's build", async () => {
    expect(await check(old, packaged(null, true))).toMatchObject({
      remedy: "development",
    });
    expect(await check(old, packaged(old))).toMatchObject({
      remedy: "reopen",
    });
    expect(await check(old, packaged(null))).toMatchObject({
      remedy: "reopen",
    });
  });

  it("shows nothing without the window's own build or in the demo", async () => {
    expect(await check(old)).toBe(null);
    expect(createDemoSource("demo").core).toBeUndefined();
  });
});

describe("core restart (ADE-10r)", () => {
  function setup(
    options: {
      sibling?: string | null;
      states?: () => string[];
      welcomes?: (string | undefined)[];
      restartCore?: (harness: CoreHarness) => Promise<void>;
      connect?: (attempt: number, harness: CoreHarness) => Promise<CoreClient>;
      restartBoundMs?: number;
    } = {},
  ) {
    const harness = new CoreHarness();
    serveList(harness, options.states ?? (() => []));
    const welcomes = [...(options.welcomes ?? [old, own])];
    let attempts = 0;
    const restarts: string[] = [];
    const source = createCoreSource({
      connect: () => {
        attempts += 1;
        if (options.connect && attempts > 1)
          return options.connect(attempts, harness);
        return harness.connect(welcomeOf(welcomes.shift() ?? own));
      },
      listRepositories: async () => [],
      wait: (_ms, cancel) => cancel,
      desktopBuild: packaged(
        options.sibling === undefined ? own : options.sibling,
      ),
      restartCore: async () => {
        restarts.push("restart");
        if (options.restartCore) await options.restartCore(harness);
        else harness.disconnect();
      },
      ...(options.restartBoundMs === undefined
        ? {}
        : { restartBoundMs: options.restartBoundMs }),
    });
    return { harness, source, restarts, attempts: () => attempts };
  }

  async function live(source: ReturnType<typeof setup>["source"]) {
    source.start();
    await source.listProjects();
    await vi.waitFor(() => {
      flush();
      expect(source.core.buildCheck()).toMatchObject({ remedy: "restart" });
    });
  }

  it("counts the core's terminals at click time, not from the snapshot", async () => {
    let states: string[] = [];
    const { harness, source, restarts } = setup({ states: () => states });
    await live(source);

    // The snapshot had no terminals; the core has started one since.
    states = ["starting", "exited"];
    await source.core.requestRestart();
    flush();
    expect(harness.requests.at(-1)?.op).toBe("terminal.list");
    expect(source.core.restart()).toEqual({ step: "confirm", running: 1 });
    expect(restarts).toEqual([]);
    source.core.cancelRestart();
    flush();
    expect(source.core.restart()).toEqual({ step: "idle" });
    expect(restarts).toEqual([]);
    source.stop();
  });

  it("asks first even with no terminal running", async () => {
    const { source, restarts } = setup();
    await live(source);
    await source.core.requestRestart();
    flush();
    expect(source.core.restart()).toEqual({ step: "confirm", running: 0 });
    expect(restarts).toEqual([]);
    source.stop();
  });

  it("does not ask or restart once the sibling is from another build", async () => {
    const harness = new CoreHarness();
    serveList(harness, () => []);
    let sibling: string | null = own;
    const restarts: string[] = [];
    const source = createCoreSource({
      connect: () => harness.connect(welcomeOf(old)),
      listRepositories: async () => [],
      wait: (_ms, cancel) => cancel,
      desktopBuild: async () => ({ own, development: false, sibling }),
      restartCore: async () => {
        restarts.push("restart");
      },
    });
    source.start();
    await source.listProjects();
    await vi.waitFor(() => {
      flush();
      expect(source.core.buildCheck()).toMatchObject({ remedy: "restart" });
    });
    // A package upgrade replaced the sibling after the notice appeared.
    sibling = "0.1.0-9+0123456789ab";
    await source.core.requestRestart();
    flush();
    expect(source.core.restart()).toEqual({ step: "idle" });
    expect(restarts).toEqual([]);
    source.stop();
  });

  it("finishes on the replacement's welcome of the window's build", async () => {
    const { source, restarts, attempts } = setup();
    await live(source);
    await source.core.requestRestart();
    await source.core.confirmRestart();
    flush();
    expect(restarts).toEqual(["restart"]);
    expect(attempts()).toBe(2);
    expect(source.core.restart()).toEqual({ step: "idle" });
    expect(source.core.buildCheck()).toBe(null);
    source.stop();
  });

  it("keeps a failed start after the old core is gone", async () => {
    const { source, restarts } = setup({
      restartCore: async (harness) => {
        harness.disconnect();
        throw new BridgeError("core_unreachable", "start failed");
      },
      connect: () =>
        Promise.reject(new BridgeError("core_unreachable", "no endpoint")),
    });
    await live(source);
    await source.core.requestRestart();
    await source.core.confirmRestart();
    await vi.waitFor(() => {
      flush();
      expect(source.core.connection().state).toBe("failed");
    });
    flush();
    const restart = source.core.restart();
    expect(restarts).toEqual(["restart"]);
    expect(restart.step === "failed" && restart.error).toMatchObject({
      code: "core_unreachable",
      detail: "start failed",
    });
    source.core.dismissRestart();
    flush();
    expect(source.core.restart()).toEqual({ step: "idle" });
    source.stop();
  });

  it("fails when the replacement is another build or never connects", async () => {
    const other = setup({ welcomes: [old, old] });
    await live(other.source);
    await other.source.core.requestRestart();
    await other.source.core.confirmRestart();
    flush();
    const mismatch = other.source.core.restart();
    expect(mismatch.step === "failed" && mismatch.error).toMatchObject({
      reason: "other_build",
      build: old,
    });
    other.source.stop();

    const silent = setup({
      connect: () => new Promise<CoreClient>(() => undefined),
      restartBoundMs: 10,
    });
    await live(silent.source);
    await silent.source.core.requestRestart();
    await silent.source.core.confirmRestart();
    flush();
    const timeout = silent.source.core.restart();
    expect(timeout.step === "failed" && timeout.error).toMatchObject({
      reason: "timeout",
    });
    silent.source.stop();
  });
});

describe("what was read last, once this side closes the connection (ADE-658)", () => {
  afterEach(() => vi.useRealTimers());

  /** A live window; `next` is what its next connection comes to. */
  async function closing(next: () => Promise<CoreClient>) {
    vi.useFakeTimers();
    const core = new CoreHarness();
    serve(core);
    let connect = () => core.connect(welcomeOf(undefined));
    const source = createCoreSource({
      connect: () => connect(),
      listRepositories: async () => [],
    });
    source.start();
    await vi.advanceTimersByTimeAsync(0);
    flush();
    const before = source.core.terminalClient();
    if (!before) throw new Error("The window is not live");
    connect = next;
    return { source, core, before };
  }
  const passed = async (ms: number) => {
    await vi.advanceTimersByTimeAsync(ms);
    flush();
  };
  const never = () => new Promise<CoreClient>(() => {});

  it("stays for four seconds, and what is asked meanwhile is refused at once in words", async () => {
    const { source, before } = await closing(never);
    try {
      before.close();
      await passed(0);
      expect(source.core.connection().state).toBe("connecting");
      expect(source.core.terminalClient()).toBe(before);
      const pressed: Promise<unknown>[] = [
        source.core.registerProject("/x"),
        before.request("core.status", {}),
      ];
      for (const asked of pressed) {
        const refusal: unknown = await asked.catch((error: unknown) => error);
        expect(describeError(refusal, true).text).toBe(
          strings.core.errors.not_connected,
        );
      }
      await passed(3_999);
      expect(source.core.terminalClient()).toBe(before);
      await passed(1);
      expect(source.core.terminalClient()).toBeUndefined();
      expect(source.core.connection().state).toBe("connecting");
    } finally {
      source.stop();
    }
  });

  it("goes at once with a cause, of this connection or of the next one", async () => {
    const cut = await closing(never);
    try {
      cut.core.disconnect();
      await passed(0);
      expect(cut.source.core.terminalClient()).toBeUndefined();
    } finally {
      cut.source.stop();
    }
    const refused = await closing(() =>
      Promise.reject(new BridgeError("core_unreachable", "no endpoint")),
    );
    try {
      refused.before.close();
      await passed(900);
      expect(refused.source.core.terminalClient()).toBe(refused.before);
      await passed(100);
      expect(refused.source.core.connection().state).toBe("failed");
      expect(refused.source.core.terminalClient()).toBeUndefined();
    } finally {
      refused.source.stop();
    }
  });

  it("stays until the same core has answered, and not past another one's welcome", async () => {
    for (const same of [true, false]) {
      // Its status is not answered yet.
      const next = new CoreHarness();
      const welcome = welcomeOf(undefined);
      if (!same)
        welcome.core.instance_id = "01a254bc-f780-7000-8000-00000000000b";
      const { source, before } = await closing(() => next.connect(welcome));
      try {
        before.close();
        await passed(1_000);
        expect(next.requests.map(({ op }) => op)).toEqual(
          same ? ["core.status", "events.subscribe"] : ["core.status"],
        );
        expect(source.core.terminalClient()).toBe(same ? before : undefined);
        if (!same) continue;
        serve(next);
        for (const request of next.requests) next.onRequest?.(request);
        await passed(0);
        expect(source.core.connection()).toEqual({ state: "live" });
        const after = source.core.terminalClient();
        expect(after).toBeDefined();
        expect(after).not.toBe(before);
        // The bound of the closed connection does not end the live one.
        await passed(4_000);
        expect(source.core.terminalClient()).toBe(after);
      } finally {
        source.stop();
      }
    }
  });
});

describe("a return to the same core asks for everything at once (ADE-661)", () => {
  afterEach(() => vi.useRealTimers());

  const welcome = { ...fixtureWelcome, features: ["accounts", "account_plan"] };
  const asked = [
    "core.status",
    "events.subscribe",
    "account.plan.get",
    "account.plan.preview",
  ];
  const planned = { next: { account_id: "planned" } };
  const chosen = { account: { id: "chosen" } };
  const passed = async (ms: number) => {
    await vi.advanceTimersByTimeAsync(ms);
    flush();
  };
  type Core = Pick<CoreHarness, "requests" | "reply" | "refuse">;
  const ops = (core: Core) => core.requests.map(({ op }) => op);
  function last(core: Core, op: string): Request {
    const request = core.requests.filter((item) => item.op === op).at(-1);
    if (!request) throw new Error(`No ${op} request`);
    return request;
  }
  const refused = (
    code: "store_unavailable" | "not_ready" | "cursor_expired",
  ) => ({
    code,
    message: "not now",
    details: {},
    retryable: false,
    admitted: false,
  });
  const accept = (core: Core) =>
    core.reply(
      last(core, "events.subscribe"),
      { sub: 1, cursor: { epoch, ev: 5 } },
      5,
    );
  function settling<T>(promise: Promise<T>) {
    const seen: { answer?: T; error?: unknown } = {};
    promise.then(
      (answer) => (seen.answer = answer),
      (error: unknown) => (seen.error = error),
    );
    return seen;
  }

  /** A core that has not answered the hello; `frame` is what it says. */
  function silent() {
    let handlers: CarrierHandlers | undefined;
    const requests: Request[] = [];
    const frame = (value: ServerFrame) =>
      handlers?.frame(JSON.stringify(value));
    return {
      requests,
      frame,
      reply: (request: Request, result: object, ev = 0) =>
        frame({ t: "res", id: request.id, ev, ok: true, result }),
      refuse: (request: Request, error: ReturnType<typeof refused>, ev = 0) =>
        frame({ t: "res", id: request.id, ev, ok: false, error }),
      connect: (early?: EarlyReads) =>
        CoreClient.connect(
          {
            open: async (opened) => {
              handlers = opened;
            },
            close: () => {
              handlers = undefined;
            },
            send: async (text) => {
              const sent = JSON.parse(text) as ClientFrame;
              if (sent.t === "req") requests.push(sent);
            },
          },
          undefined,
          early,
        ),
    };
  }

  /**
   * A page that knows its plan is `mode`, back on its next connection: it has
   * asked again, and `next`, or `core` instead, has answered nothing yet.
   */
  async function returned(
    mode: "managed" | "legacy",
    core?: ReturnType<typeof silent>,
  ) {
    vi.useFakeTimers();
    const first = new CoreHarness();
    serve(first);
    const next = new CoreHarness();
    let connect: (early?: EarlyReads) => Promise<CoreClient> = () =>
      first.connect(welcome);
    const source = createCoreSource({
      connect: (early) => connect(early),
      listRepositories: async () => [],
    });
    source.start();
    await passed(0);
    const actions = source.core.accounts();
    const before = source.core.terminalClient();
    if (!actions || !before) throw new Error("The window is not live");
    const reads = actions.pageReads;
    const read = createStartReads();
    const ask = () =>
      settling(
        read(
          reads,
          { project_id: alpha.id, client: "claude_code" },
          undefined,
          () => true,
        ),
      );
    ask();
    await passed(0);
    first.reply(last(first, "account.plan.get"), { mode });
    await passed(0);
    connect = core ? core.connect : () => next.connect(welcome);
    before.close();
    source.core.retry();
    await passed(0);
    const from = reads.from();
    expect(from).not.toBe(before);
    const seen = ask();
    await passed(0);
    return { source, next, reads, ask, before, from, seen };
  }

  it("counts what the page reads once the subscription is accepted, and refuses a press until then", async () => {
    const { source, next, reads, before, from, seen } =
      await returned("managed");
    try {
      expect(ops(next)).toEqual(asked);
      next.reply(last(next, "account.plan.get"), { mode: "managed" });
      next.reply(last(next, "account.plan.preview"), planned);
      next.reply(last(next, "core.status"), status("ready"));
      await passed(0);
      expect(seen).toEqual({});
      expect(source.core.terminalClient()).toBe(before);
      await expect(source.core.registerProject("/x")).rejects.toThrow(
        "disconnected",
      );
      accept(next);
      await passed(0);
      expect(source.core.connection()).toEqual({ state: "live" });
      expect(seen).toEqual({ answer: { preview: planned } });
      // Going live is no new connection to ask: nothing is read twice.
      expect(reads.from()).toBe(from);
      expect(source.core.terminalClient()).toBe(from);
      expect(ops(next).filter((op) => asked.includes(op))).toEqual(asked);
    } finally {
      source.stop();
    }
  });

  it.each(["migration_failed", "locked"])(
    "shows a core whose status says degraded (%s) as before, whatever else it refused",
    async (state) => {
      const { source, next, reads, before, seen } = await returned("managed");
      try {
        next.reply(last(next, "core.status"), {
          ...status("degraded"),
          store: { state },
        });
        for (const op of asked.slice(1))
          next.refuse(last(next, op), refused("store_unavailable"));
        await passed(0);
        expect(source.core.connection().state).toBe("connecting");
        expect(source.core.startupStore()).toMatchObject({
          core: "degraded",
          store: state,
        });
        expect(notConnected(seen.error)).toBe(true);
        expect(reads.from()).toBe(before);
        expect(ops(next)).toEqual(asked);
        if (state !== "locked") return;
        // The core opens the store by itself; the window then connects anew.
        serve(next);
        await passed(2_000);
        await passed(0);
        expect(source.core.connection()).toEqual({ state: "live" });
        expect(source.core.startupStore()).toBeNull();
      } finally {
        source.stop();
      }
    },
  );

  it("takes a refused subscription for a failed connection, not for the page's answer", async () => {
    const { source, next, seen } = await returned("managed");
    try {
      next.reply(last(next, "core.status"), status("ready"));
      next.refuse(last(next, "events.subscribe"), refused("store_unavailable"));
      next.reply(last(next, "account.plan.get"), { mode: "managed" });
      next.reply(last(next, "account.plan.preview"), planned);
      await passed(0);
      expect(source.core.connection()).toMatchObject({
        state: "failed",
        error: { code: "store_unavailable" },
      });
      expect(source.core.terminalClient()).toBeUndefined();
      expect(notConnected(seen.error)).toBe(true);
    } finally {
      source.stop();
    }
  });

  it("asks again in the old order when the core turns out to be starting", async () => {
    const { source, next, reads, ask, before, from, seen } =
      await returned("managed");
    try {
      next.reply(last(next, "core.status"), status("starting"));
      for (const op of asked.slice(1))
        next.refuse(last(next, op), refused("not_ready"));
      await passed(0);
      expect(notConnected(seen.error)).toBe(true);
      expect(reads.from()).toBe(before);
      await passed(100);
      expect(ops(next)).toEqual([...asked, "core.status"]);
      next.reply(last(next, "core.status"), status("ready"));
      await passed(0);
      expect(ops(next)).toEqual([...asked, "core.status", "events.subscribe"]);
      accept(next);
      await passed(0);
      expect(source.core.connection()).toEqual({ state: "live" });
      expect(reads.from()).toBe(from);
      const again = ask();
      await passed(0);
      next.reply(last(next, "account.plan.get"), { mode: "managed" });
      next.reply(last(next, "account.plan.preview"), planned);
      await passed(0);
      expect(again).toEqual({ answer: { preview: planned } });
    } finally {
      source.stop();
    }
  });

  it.each([
    ["managed", "legacy", "account.resolve", { account: chosen.account }],
    ["legacy", "managed", "account.plan.preview", { preview: planned }],
  ] as const)(
    "never shows an answer for the mode %s once the plan's mode is %s",
    async (known, mode, right, answer) => {
      const { source, next, seen } = await returned(known);
      const wrong =
        known === "managed" ? "account.plan.preview" : "account.resolve";
      try {
        expect(ops(next)).toEqual([...asked.slice(0, 3), wrong]);
        next.reply(last(next, "core.status"), status("ready"));
        accept(next);
        next.reply(last(next, "account.plan.get"), { mode });
        // One is answered in time and the other refused: neither counts.
        if (known === "managed") next.reply(last(next, wrong), planned);
        else next.refuse(last(next, wrong), refused("not_ready"));
        await passed(0);
        expect(source.core.connection()).toEqual({ state: "live" });
        expect(seen).toEqual({});
        next.reply(
          last(next, right),
          right === "account.resolve" ? chosen : planned,
        );
        await passed(0);
        expect(seen).toEqual({ answer });
      } finally {
        source.stop();
      }
    },
  );

  it("asks behind the hello where the connection can, before the core has said anything", async () => {
    const core = silent();
    const { source, before, from, seen } = await returned("managed", core);
    try {
      expect(ops(core)).toEqual(asked);
      expect(source.core.terminalClient()).toBe(before);
      core.frame(welcome);
      core.reply(last(core, "core.status"), status("ready"));
      accept(core);
      core.reply(last(core, "account.plan.get"), { mode: "managed" });
      core.reply(last(core, "account.plan.preview"), planned);
      await passed(0);
      expect(source.core.connection()).toEqual({ state: "live" });
      expect(source.core.terminalClient()).toBe(from);
      expect(seen).toEqual({ answer: { preview: planned } });
      expect(ops(core).filter((op) => asked.includes(op))).toEqual(asked);
    } finally {
      source.stop();
    }
  });

  it("drops what it asked behind the hello when another core answers it", async () => {
    const core = silent();
    const { source, seen } = await returned("managed", core);
    const instance_id = "01a254bc-f780-7000-8000-00000000000b";
    try {
      const early = last(core, "events.subscribe");
      core.frame({ ...welcome, core: { ...welcome.core, instance_id } });
      core.refuse(early, refused("cursor_expired"));
      core.reply(last(core, "account.plan.get"), { mode: "managed" });
      core.reply(last(core, "account.plan.preview"), planned);
      await passed(0);
      expect(notConnected(seen.error)).toBe(true);
      expect(source.core.terminalClient()).toBeUndefined();
      expect(ops(core)).toEqual([...asked, "core.status"]);
      core.reply(last(core, "core.status"), status("ready"));
      await passed(0);
      expect(ops(core)).toEqual([...asked, "core.status", "events.subscribe"]);
      expect(last(core, "events.subscribe").args).toMatchObject({
        snapshot: true,
      });
      core.reply(last(core, "events.subscribe"), {
        sub: 1,
        cursor: { epoch: instance_id, ev: 1 },
        snapshot: { projects: [beta], worktrees: [], operations: [] },
      });
      await passed(0);
      expect(source.core.connection()).toEqual({ state: "live" });
      expect(source.core.cachedProjects()?.map(({ name }) => name)).toEqual([
        "beta",
      ]);
    } finally {
      source.stop();
    }
  });

  it("asks once more behind the welcome when the same core offers other features", async () => {
    const core = silent();
    const { source, seen } = await returned("managed", core);
    try {
      const early = last(core, "events.subscribe");
      core.frame({ ...welcome, features: ["accounts"] });
      core.reply(early, { sub: 7, cursor: { epoch, ev: 5 } }, 5);
      await passed(0);
      expect(notConnected(seen.error)).toBe(true);
      expect(last(core, "events.unsubscribe").args).toEqual({ sub: 7 });
      expect(ops(core).filter((op) => asked.includes(op))).toEqual([
        ...asked,
        "core.status",
        "events.subscribe",
      ]);
      core.reply(last(core, "core.status"), status("ready"));
      accept(core);
      await passed(0);
      expect(source.core.connection()).toEqual({ state: "live" });
    } finally {
      source.stop();
    }
  });

  it("says why the hello was refused, and shows none of what went out behind it", async () => {
    const core = silent();
    const { source, before, seen } = await returned("managed", core);
    try {
      core.frame({
        t: "bye",
        code: "unauthenticated",
        message: "This phone is not paired",
        reconnect_after_ms: null,
        details: {},
      });
      await passed(0);
      expect(source.core.connection()).toMatchObject({
        state: "failed",
        error: { name: "Error" },
      });
      expect(source.core.terminalClient()).toBeUndefined();
      expect(source.core.terminalClient()).not.toBe(before);
      expect(notConnected(seen.error)).toBe(true);
    } finally {
      source.stop();
    }
  });

  /**
   * The single agent's start on its page, live on a core whose plan is `mode`,
   * then back on `next`. The gate is told anew when the connection turns live,
   * as the page's tab is, and comes out the same.
   */
  async function onItsPage(
    mode: "managed" | "legacy",
    next: CoreHarness,
    returning: (early?: EarlyReads) => Promise<CoreClient> = () =>
      next.connect(welcome),
  ) {
    vi.useFakeTimers();
    const answering = (core: CoreHarness) => {
      serve(core);
      const rest = core.onRequest;
      core.onRequest = (request) => {
        if (request.op === "account.plan.get") core.reply(request, { mode }, 5);
        else if (request.op === "account.plan.preview")
          core.reply(request, planned, 5);
        else if (request.op === "account.resolve")
          core.reply(request, chosen, 5);
        else rest?.(request);
      };
    };
    const first = new CoreHarness();
    answering(first);
    let connect: typeof returning = () => first.connect(welcome);
    const source = createCoreSource({
      connect: (early) => connect(early),
      listRepositories: async () => [],
    });
    const { selection, dispose } = createRoot((dispose) => ({
      dispose,
      selection: createSingleStartSelection(
        {
          accounts: source.core.accounts,
          projectId: () => alpha.id,
          operationError: () => null,
        },
        () => "claude_code",
        () => source.core.connection().state !== "failed",
        () => undefined,
      ),
    }));
    source.start();
    await passed(0);
    await passed(0);
    const before = source.core.terminalClient();
    if (!before) throw new Error("The window is not live");
    connect = returning;
    answering(next);
    const dial = async () => {
      before.close();
      source.core.retry();
      await passed(0);
      await passed(0);
    };
    return {
      source,
      selection,
      dial,
      back: async () => {
        await dial();
        expect(source.core.connection()).toEqual({ state: "live" });
        expect(source.core.terminalClient()).not.toBe(before);
      },
      stop: () => {
        dispose();
        source.stop();
      },
    };
  }

  it.each([
    ["managed", "account.plan.preview", "planned"],
    ["legacy", "account.resolve", "chosen"],
  ] as const)(
    "the single agent's start asks once on one return, with a %s plan",
    async (mode, second, id) => {
      const next = new CoreHarness();
      const page = await onItsPage(mode, next);
      try {
        expect(page.selection()?.id).toBe(id);
        await page.back();
        expect(page.selection()?.id).toBe(id);
        expect(
          ops(next).filter(
            (op) => op === "account.resolve" || op.startsWith("account.plan."),
          ),
        ).toEqual(["account.plan.get", second]);
      } finally {
        page.stop();
      }
    },
  );

  it("the single agent's start asks once when its questions left behind the hello", async () => {
    const core = silent();
    const page = await onItsPage("managed", new CoreHarness(), core.connect);
    try {
      await page.dial();
      expect(ops(core)).toEqual(asked);
      core.frame(welcome);
      core.reply(last(core, "core.status"), status("ready"));
      accept(core);
      core.reply(last(core, "account.plan.get"), { mode: "managed" });
      core.reply(last(core, "account.plan.preview"), planned);
      await passed(0);
      await passed(0);
      expect(page.source.core.connection()).toEqual({ state: "live" });
      expect(page.selection()?.id).toBe("planned");
      expect(ops(core).filter((op) => asked.includes(op))).toEqual(asked);
    } finally {
      page.stop();
    }
  });

  it("the single agent's start asks once more when the plan changed while the page was away", async () => {
    const next = new CoreHarness();
    const page = await onItsPage("managed", next);
    const answer = next.onRequest;
    next.onRequest = (request) => {
      answer?.(request);
      if (request.op === "events.subscribe")
        next.emit(
          JSON.stringify({
            t: "evt",
            sub: 1,
            ev: 6,
            name: "account.project.updated",
            data: { settings: { project_id: alpha.id } },
          }),
        );
    };
    try {
      await page.back();
      expect(page.selection()?.id).toBe("planned");
      expect(ops(next).filter((op) => op === "account.plan.get")).toHaveLength(
        2,
      );
    } finally {
      page.stop();
    }
  });
});
