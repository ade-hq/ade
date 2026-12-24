import { flush } from "solid-js";
import { expect, it, vi } from "vitest";
import { createCoreSource } from "../data/core-source";
import { fixtureWelcome } from "../ipc/fake/core";
import { CoreHarness } from "../ipc/fake/harness";
import type { Common_CoreState, Common_StoreInfo } from "../ipc/wire.generated";
import {
  readStoreStartup,
  serializeStoreDiagnostics,
  storeFacts,
} from "./store-diagnostics";

const pathCanary = "/fixture/private-canary/database.sqlite3";
const secretCanary = "synthetic-sensitive-marker";

function status(
  state: Common_CoreState,
  store: Partial<Common_StoreInfo> = {},
) {
  return {
    core: { ...fixtureWelcome.core, state, installation_id: secretCanary },
    store: {
      state: "migration_failed",
      schema_version: 26,
      path: pathCanary,
      last_backup: null,
      last_backup_missing: false,
      ...store,
    } satisfies Common_StoreInfo,
    environment: { warning: secretCanary },
    projects_root: pathCanary,
    details: { error: secretCanary },
    limits: fixtureWelcome.limits,
  };
}

it.each([
  "migration_failed",
  "store_too_new",
  "foreign",
  "locked",
  "unavailable",
] as const)("preserves the reported failure %s", (state) => {
  expect(readStoreStartup(status("degraded", { state }))).toMatchObject({
    core: "degraded",
    store: state,
  });
});

it.each(["opening", "migrating"] as const)("shows %s before ready", (state) => {
  expect(readStoreStartup(status("starting", { state }))).toEqual({
    core: "starting",
    store: state,
  });
  expect(readStoreStartup(status("ready", { state: "ok" }))).toBeNull();
});

it("distinguishes a failed migration with no reported backup, a missing file and an unverified backup", () => {
  expect(readStoreStartup(status("degraded"))).toMatchObject({
    store: "migration_failed",
    backup: "unreported",
  });
  expect(
    readStoreStartup(
      status("degraded", {
        last_backup: pathCanary,
        last_backup_missing: true,
      }),
    ),
  ).toMatchObject({ backup: "missing" });
  expect(
    readStoreStartup(status("degraded", { last_backup: pathCanary })),
  ).toMatchObject({ backup: "reported" });
});

it.each([
  ["locked", null],
  ["migration_failed", { backup: "unreported", schemaVersion: 26 }],
] as const)("gives the card of %s its facts", (state, facts) => {
  const startup = readStoreStartup(status("degraded", { state }));
  if (startup?.core !== "degraded")
    throw new Error("Missing failed store status");
  expect(storeFacts(startup)).toEqual(facts);
});

it("exports only allowed scalars and rejects unrecognized wire values", () => {
  const raw = status("degraded", { last_backup: pathCanary });
  const safe = readStoreStartup(raw);
  if (safe?.core !== "degraded") throw new Error("Missing failed store status");
  const json = serializeStoreDiagnostics(safe);
  expect(JSON.parse(json)).toEqual({
    version: 1,
    core_state: "degraded",
    store_state: "migration_failed",
    schema_version: 26,
    backup_status: "reported",
  });
  expect(json).not.toContain(pathCanary);
  expect(json).not.toContain(secretCanary);
  const malformed = {
    ...raw,
    store: {
      ...raw.store,
      state: secretCanary,
      schema_version: pathCanary,
      last_backup: { path: pathCanary },
    } as unknown as Common_StoreInfo,
  };
  expect(readStoreStartup(malformed)).toEqual({
    core: "degraded",
    store: "unknown",
    schemaVersion: null,
    backup: "unknown",
  });
});

it("discards a reply from a closed client and keeps diagnostics unavailable after status is refused", async () => {
  const first = new CoreHarness();
  const next = new CoreHarness();
  let attempts = 0;
  const source = createCoreSource({
    connect: () => (attempts++ === 0 ? first : next).connect(),
    listRepositories: async () => [],
    wait: (_ms, cancel) => cancel,
  });
  next.onRequest = (request) => {
    next.refuse(request, {
      code: "permission_denied",
      message: secretCanary,
      details: {},
      retryable: false,
      admitted: false,
    });
  };

  source.start();
  try {
    await vi.waitFor(() => expect(first.requests).toHaveLength(1));
    const [request] = first.requests;
    if (!request) throw new Error("Missing startup request");
    expect(request.op).toBe("core.status");
    first.reply(request, status("degraded"));
    first.disconnect();
    await vi.waitFor(() => {
      expect(source.core.connection().state).toBe("failed");
      expect(source.core.startupStore()).toBeNull();
    });
    source.core.retry();
    await vi.waitFor(() => {
      expect(next.requests.map(({ op }) => op)).toEqual(["core.status"]);
      expect(source.core.connection().state).toBe("failed");
      expect(source.core.startupStore()).toBeNull();
    });
  } finally {
    source.stop();
  }
});

it("goes on by itself once the core has opened a store that was held", async () => {
  const harness = new CoreHarness();
  let held = true;
  let connections = 0;
  harness.onRequest = (request) => {
    if (request.op === "core.status")
      harness.reply(
        request,
        held
          ? status("degraded", { state: "locked" })
          : status("ready", { state: "ok" }),
      );
    else if (request.op === "events.subscribe")
      harness.reply(request, {
        sub: 1,
        cursor: { epoch: fixtureWelcome.core.instance_id, ev: 1 },
        snapshot: { projects: [] },
      });
  };
  const source = createCoreSource({
    connect: () => {
      connections++;
      return harness.connect();
    },
    listRepositories: async () => [],
    wait: () => new Promise((resolve) => setTimeout(resolve, 1)),
  });

  source.start();
  try {
    await vi.waitFor(() => {
      flush();
      expect(harness.requests.length).toBeGreaterThan(3);
      expect(source.core.startupStore()).toMatchObject({ store: "locked" });
    });
    expect(connections).toBe(1);
    held = false;
    await vi.waitFor(() => {
      flush();
      expect(source.core.connection().state).toBe("live");
      expect(source.core.startupStore()).toBeNull();
      expect(source.core.cachedProjects()).toEqual([]);
    });
    expect(connections).toBe(2);
  } finally {
    source.stop();
  }
});

it.each([
  ["matching", "retry"],
  ["different", "retry"],
  ["different", "automatic reconnect"],
] as const)(
  "settles a degraded replacement of the %s build and recovers through %s",
  async (replacement, recovery) => {
    const own = "0.1.0-8+8e1a3c5b7d9f";
    const old = "0.1.0-7+3c5e7a9b1d2f";
    const harness = new CoreHarness();
    let build = old;
    let degraded = false;
    let holdSubscription = false;
    const subscription = {
      sub: 1,
      cursor: { epoch: fixtureWelcome.core.instance_id, ev: 1 },
      snapshot: { projects: [] },
    };
    harness.onRequest = (request) => {
      if (request.op === "core.status")
        harness.reply(
          request,
          degraded ? status("degraded") : status("ready", { state: "ok" }),
        );
      else if (request.op === "events.subscribe" && !holdSubscription)
        harness.reply(request, subscription);
      else if (request.op === "terminal.list")
        harness.reply(request, { terminals: [] });
    };
    const source = createCoreSource({
      connect: () =>
        harness.connect({
          ...fixtureWelcome,
          core: {
            ...fixtureWelcome.core,
            build,
            state: degraded ? "degraded" : "ready",
          },
        }),
      listRepositories: async () => [],
      wait: (_ms, cancel) =>
        recovery === "retry" ? cancel : Promise.resolve(),
      desktopBuild: async () => ({ own, sibling: own, development: false }),
      restartCore: async () => {
        build = replacement === "matching" ? own : old;
        degraded = true;
        harness.disconnect();
      },
    });
    const reconnect = () => {
      if (recovery === "retry") source.core.retry();
      else harness.disconnect();
    };

    source.start();
    try {
      await vi.waitFor(() => {
        flush();
        expect(source.core.buildCheck()).toMatchObject({ remedy: "restart" });
      });
      await source.core.requestRestart();
      flush();
      expect(source.core.restart()).toEqual({ step: "confirm", running: 0 });
      await source.core.confirmRestart();
      flush();
      const restart = source.core.restart();
      expect(source.core.startupStore()).toMatchObject({
        core: "degraded",
        store: "migration_failed",
      });
      expect(
        harness.requests.filter(({ op }) => op === "events.subscribe"),
      ).toHaveLength(1);
      if (replacement === "different") {
        expect(restart).toMatchObject({
          step: "failed",
          error: { reason: "other_build", build: old },
        });
        if (recovery === "retry") build = own;
        else degraded = false;
        reconnect();
        flush();
        expect(source.core.restart()).toEqual(restart);
        await vi.waitFor(() => {
          flush();
          expect(
            harness.requests.filter(({ op }) => op === "core.status"),
          ).toHaveLength(3);
          if (recovery === "retry") {
            expect(source.core.startupStore()).toMatchObject({
              core: "degraded",
              store: "migration_failed",
            });
          } else {
            expect(source.core.connection().state).toBe("live");
            expect(source.core.buildCheck()).toMatchObject({ core: old });
          }
          expect(source.core.restart()).toEqual(restart);
        });
        holdSubscription = true;
      } else {
        expect(restart).toEqual({ step: "idle" });
      }
      build = own;
      degraded = false;
      reconnect();
      if (holdSubscription) {
        await vi.waitFor(() => {
          flush();
          expect(
            harness.requests.filter(({ op }) => op === "events.subscribe"),
          ).toHaveLength(recovery === "retry" ? 2 : 3);
          expect(source.core.connection().state).toBe("connecting");
          expect(source.core.startupStore()).toBeNull();
          expect(source.core.restart()).toEqual(restart);
        });
        const pending = harness.requests.at(-1);
        if (pending?.op !== "events.subscribe")
          throw new Error("Missing recovery subscription");
        harness.reply(pending, subscription);
      }
      await vi.waitFor(() => {
        flush();
        expect(source.core.connection().state).toBe("live");
        expect(source.core.startupStore()).toBeNull();
        expect(source.core.restart()).toEqual({ step: "idle" });
        expect(source.core.buildCheck()).toBeNull();
      });
    } finally {
      source.stop();
    }
  },
);
