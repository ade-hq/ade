import { flush } from "solid-js";
import { expect, test, vi } from "vitest";
import { createCoreSource } from "../data/core-source";
import { en } from "../i18n/en";
import { ru } from "../i18n/ru";
import { fixtureWelcome } from "../ipc/fake/core";
import { CoreHarness, type Request } from "../ipc/fake/harness";
import type { Session_RestoreEntry } from "../ipc/wire.generated";
import { countRestores } from "./RestoreSummary";

const id = "01a254bc-f780-7001-8001-000000000001";

function entry(state: Session_RestoreEntry["state"]): Session_RestoreEntry {
  return {
    role_id: id,
    project_id: id,
    terminal_id: id,
    title: "Agent",
    generation: 1,
    client: "codex",
    account_label: "Work",
    state,
  };
}

test("an agent whose limit is unknown is not counted as restored", () => {
  const one = countRestores([entry("continued"), entry("limit_unknown")]);
  expect(ru.windowClose.summaryCount(one)).toBe(
    "Восстановлен 1 агент: 1 продолжает, 1 не запущен: лимит неизвестен",
  );
  expect(en.windowClose.summaryCount(one)).toBe(
    "Restored 1 agent: 1 resumed, 1 not started: limit unknown",
  );
  const two = countRestores([entry("limit_unknown"), entry("limit_unknown")]);
  expect(ru.windowClose.summaryCount(two)).toBe(
    "Восстановлено 0 агентов: 2 не запущены: лимит неизвестен",
  );
  expect(en.windowClose.summaryCount(two)).toBe(
    "Restored 0 agents: 2 not started: limit unknown",
  );
});

test("its line says what the person can do", () => {
  expect(ru.windowClose.limitUnknown("Work")).toBe(
    "Не удалось узнать лимит (Work). Нажмите «Запустить», чтобы попробовать ещё раз",
  );
  expect(ru.windowClose.limitUnknown(null)).toBe(
    "Не удалось узнать лимит. Нажмите «Запустить», чтобы попробовать ещё раз",
  );
  expect(en.windowClose.limitUnknown("Work")).toBe(
    "Could not check the limit (Work). Press Start to try again",
  );
  expect(en.windowClose.limitUnknown(null)).toBe(
    "Could not check the limit. Press Start to try again",
  );
});

const instance_id = fixtureWelcome.core.instance_id;
const ready = {
  core: {
    version: "0.1.0",
    instance_id,
    boot: "test",
    state: "ready" as const,
    started_at: "2026-12-09T00:00:00.000Z",
  },
  store: {
    state: "ok" as const,
    schema_version: 26,
    path: "/home/owner/.local/state/ade/ade.sqlite3",
    last_backup: null,
    last_backup_missing: false,
  },
  git: { available: true, version: "2.49.0" },
  environment: {
    source: "login_shell" as const,
    warning: null,
    read_at: "2026-12-09T00:00:00.000Z",
  },
  projects_root: "/home/owner/project",
};
const partial = {
  ...ready,
  restore_summary: [entry("continued")],
  restore_pending: true,
};
const whole = {
  ...ready,
  restore_summary: [entry("continued"), entry("limit_unknown")],
};

/** A core whose answers to `core.status` the case gives, and a page of it. */
function page(knows: boolean, returns = false) {
  const core = new CoreHarness();
  const features = fixtureWelcome.features.filter(
    (feature) => feature !== "restore_limit_unknown",
  );
  const welcome = {
    ...fixtureWelcome,
    features: knows ? [...features, "restore_limit_unknown"] : features,
  };
  const source = createCoreSource({
    connect: () => core.connect(welcome),
    listRepositories: async () => [],
    wait: () => Promise.resolve(),
    ...(returns ? { known: welcome } : {}),
  });
  return {
    core,
    source,
    reads: () => core.requests.filter(({ op }) => op === "core.status"),
    subscribes: (request: Request) =>
      core.reply(
        request,
        {
          sub: 1,
          cursor: { epoch: instance_id, ev: 5 },
          snapshot: { projects: [], worktrees: [], operations: [] },
        },
        5,
      ),
    updated: (ev: number) =>
      core.frame({ t: "evt", sub: 1, ev, name: "core.updated", data: ready }),
    shows: (agents: number) =>
      vi.waitFor(() => {
        flush();
        expect(source.core.restoreSummary()).toHaveLength(agents);
      }),
  };
}
const settle = () => new Promise((done) => setTimeout(done, 20));

/** The core is ready while it still asks some accounts, and says when it is done. */
test("the page reads the summary again when the core has the rest of it, and no more after that", async () => {
  for (const knows of [true, false]) {
    const { core, source, reads, subscribes, updated, shows } = page(knows);
    let status: object = knows ? partial : { ...ready, restore_summary: [] };
    core.onRequest = (request) => {
      if (request.op === "core.status") core.reply(request, status);
      else if (request.op === "events.subscribe") subscribes(request);
    };
    source.start();
    await source.listProjects();
    await shows(knows ? 1 : 0);
    await settle();
    // One before the subscription, and one after it while the summary is not whole.
    expect(reads()).toHaveLength(knows ? 2 : 1);

    status = whole;
    updated(6);
    if (knows) await shows(2);
    await settle();
    expect(reads()).toHaveLength(knows ? 3 : 1);
    updated(7);
    await settle();
    expect(reads()).toHaveLength(knows ? 3 : 1);
    source.stop();
  }
});

test("the page misses no agent that is settled before it has subscribed", async () => {
  const { core, source, reads, subscribes, shows } = page(true);
  let status: object = partial;
  core.onRequest = (request) => {
    if (request.op === "core.status") core.reply(request, status);
    else if (request.op === "events.subscribe") {
      // The event has gone out by now, and this page never gets it.
      status = whole;
      subscribes(request);
    }
  };
  source.start();
  await source.listProjects();
  await shows(2);
  await settle();
  expect(reads()).toHaveLength(2);
  source.stop();
});

test("a whole summary costs no further read", async () => {
  const { core, source, reads, subscribes, updated, shows } = page(true);
  core.onRequest = (request) => {
    if (request.op === "core.status") core.reply(request, whole);
    else if (request.op === "events.subscribe") subscribes(request);
  };
  source.start();
  await source.listProjects();
  await shows(2);
  updated(6);
  await settle();
  expect(reads()).toHaveLength(1);
  source.stop();
});

/** A page that returns asks for the status and the events together. */
test("a late first answer does not take the settled agents away", async () => {
  const { core, source, reads, subscribes, updated, shows } = page(true, true);
  let first: Request | undefined;
  core.onRequest = (request) => {
    if (request.op === "core.status") {
      if (first) core.reply(request, whole);
      else first = request;
    } else if (request.op === "events.subscribe") subscribes(request);
  };
  source.start();
  await vi.waitFor(() =>
    expect(core.requests.map(({ op }) => op)).toContain("events.subscribe"),
  );
  await settle();
  updated(6);
  await shows(2);
  core.reply(first!, partial);
  await source.listProjects();
  await settle();
  flush();
  expect(source.core.restoreSummary()).toHaveLength(2);
  expect(reads()).toHaveLength(2);
  source.stop();
});
