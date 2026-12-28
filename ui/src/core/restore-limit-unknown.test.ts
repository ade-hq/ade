import { flush } from "solid-js";
import { expect, test, vi } from "vitest";
import { createCoreSource } from "../data/core-source";
import { en } from "../i18n/en";
import { ru } from "../i18n/ru";
import { fixtureWelcome } from "../ipc/fake/core";
import { CoreHarness } from "../ipc/fake/harness";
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

/** The core is ready while it still asks some accounts, and says when it is done. */
test("the page reads the summary again when the core has the rest of it", async () => {
  for (const knows of [true, false]) {
    const core = new CoreHarness();
    let summary = [entry("continued")];
    const state = {
      core: {
        version: "0.1.0",
        instance_id: fixtureWelcome.core.instance_id,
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
    core.onRequest = (request) => {
      if (request.op === "core.status")
        core.reply(request, { ...state, restore_summary: summary });
      else if (request.op === "events.subscribe")
        core.reply(
          request,
          {
            sub: 1,
            cursor: { epoch: fixtureWelcome.core.instance_id, ev: 5 },
            snapshot: { projects: [], worktrees: [], operations: [] },
          },
          5,
        );
    };
    const features = fixtureWelcome.features.filter(
      (feature) => feature !== "restore_limit_unknown",
    );
    const source = createCoreSource({
      connect: () =>
        core.connect({
          ...fixtureWelcome,
          features: knows ? [...features, "restore_limit_unknown"] : features,
        }),
      listRepositories: async () => [],
      wait: () => Promise.resolve(),
    });
    source.start();
    await source.listProjects();
    flush();
    expect(source.core.restoreSummary()).toHaveLength(1);
    const asked = core.requests.length;

    summary = [entry("continued"), entry("limit_unknown")];
    core.frame({
      t: "evt",
      sub: 1,
      ev: 6,
      name: "core.updated",
      data: state,
    });
    if (knows)
      await vi.waitFor(() => {
        flush();
        expect(source.core.restoreSummary()).toHaveLength(2);
      });
    else {
      await new Promise((done) => setTimeout(done, 20));
      expect(core.requests).toHaveLength(asked);
    }
    source.stop();
  }
});
