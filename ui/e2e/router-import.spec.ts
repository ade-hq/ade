import { expect, test } from "@playwright/test";
import { addCoreBridge, shot, type FixtureBuild } from "./support/core-build";
import type { Accounts_import_preview_result } from "../src/ipc/wire.generated";

type Setup = FixtureBuild & {
  locale: "en" | "ru";
  preview: Accounts_import_preview_result;
};

function bridge(setup: Setup) {
  const callbacks = new Map<number, (message: unknown) => void>();
  let channel: ((message: unknown) => void) | undefined;
  let nextCallback = 0;
  let index = 0;
  let selected = 0;
  const calls: string[] = [];
  const epoch = "01a254bc-f780-7000-8000-5eed00000000";
  const ev = 1;
  const core = {
    version: "0.1.0",
    build: setup.build,
    instance_id: epoch,
    boot: "fixture",
    state: "ready",
    started_at: "2026-12-17T02:00:00.000Z",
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
      schema_version: 21,
      path: "/fixture/ade.sqlite3",
      last_backup: null,
    },
    environment: {
      source: "inherited",
      warning: null,
      read_at: core.started_at,
    },
    git: { available: true, version: null },
    projects_root: "/fixture",
  };
  function send(frame: object) {
    const payload = new TextEncoder().encode(JSON.stringify(frame));
    const message = new Uint8Array(payload.length + 1);
    message.set(payload, 1);
    channel?.({ index: index++, message });
  }
  Object.assign(window, {
    isTauri: true,
    __ADE_DESKTOP__: { locale: setup.locale, ownFrame: false },
    ADE_IMPORT_CALLS: calls,
    __TAURI_INTERNALS__: {
      transformCallback(callback: (message: unknown) => void) {
        const id = ++nextCallback;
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
          case "core_open":
            channel = callbacks.get(
              (args as { channel: { id: number } }).channel.id,
            );
            return { conn: 1 };
          case "plugin:dialog|open":
            return selected++
              ? "/fixture/compact.json"
              : "/fixture/accounts.json";
          case "core_send": {
            const body = args as Uint8Array;
            const frame = JSON.parse(
              new TextDecoder().decode(body.subarray(1)),
            ) as {
              t: string;
              id: number;
              op: string;
              args: {
                choices?: {
                  holds_reviewed?: boolean;
                  pins?: { apply?: boolean; reduced?: boolean }[];
                  roles?: { key?: string; account?: string }[];
                };
              };
            };
            if (frame.t === "hello") {
              send({
                t: "welcome",
                protocol: 1,
                core,
                limits,
                features: ["agents", "accounts"],
                principal: { kind: "owner", via: "peer" },
                grants: [{ ops: ["*"], scope: { kind: "all" } }],
              });
            }
            if (frame.t !== "req") return null;
            calls.push(frame.op);
            const choices = frame.args.choices;
            const reply = (result: object) =>
              send({ t: "res", id: frame.id, ev, ok: true, result });
            switch (frame.op) {
              case "core.status":
                reply(status);
                break;
              case "events.subscribe":
                reply({
                  sub: 1,
                  cursor: { epoch, ev },
                  snapshot: {
                    core: status,
                    projects: [],
                    terminals: [],
                    operations: [],
                    worktrees: [],
                    accounts: [],
                  },
                });
                break;
              case "account.detect":
                reply({ clients: [], candidates: [] });
                break;
              case "account.client_icons":
                reply({ icons: [] });
                break;
              case "account.list":
                reply({ accounts: [] });
                break;
              case "terminal.list":
                reply({ terminals: [] });
                break;
              case "worktree.list":
                reply({ worktrees: [] });
                break;
              case "account.import.preview":
                reply({
                  ...setup.preview,
                  ready:
                    choices?.holds_reviewed === true &&
                    choices.pins?.[0]?.reduced === true &&
                    choices.roles?.[0]?.key === "pm" &&
                    choices.roles?.[0]?.account === "source:0",
                });
                break;
              case "account.import.confirm":
                reply({ accounts: 1, pins: 1, roles: 1 });
                break;
              case "account.import.cancel":
                reply({});
                break;
              default:
                send({
                  t: "res",
                  id: frame.id,
                  ev,
                  ok: false,
                  error: {
                    code: "unsupported",
                    message: "Unsupported fixture operation",
                    retryable: false,
                    admitted: false,
                    details: {},
                  },
                });
            }
          }
        }
        return null;
      },
    },
  });
}

const project = "01a254bc-f780-7000-8000-5eed00000001";
const preview = {
  preview_id: "01a254bc-f780-7000-8000-5eed00000002",
  ready: false,
  accounts: [
    {
      source_id: "work",
      label: "work",
      client: "codex",
      home: "/fixture/existing-accounts/codex-work",
      disposition: "reuse",
      issue: null,
      review: false,
      replacement_required: false,
      paused: false,
      kind: "subscription",
      overage: "none",
      current_ceiling: 95,
      reserve_ceiling: 95,
      switch_ceiling: null,
      ceiling: 95,
      is_default: true,
    },
  ],
  pins: [
    {
      name: "Fixture project",
      project_id: project,
      disposition: "keep",
      issue: null,
      original: ["work", "metered"],
      reduced: ["work"],
      current: ["work"],
      current_share: 60,
      share: 60,
    },
  ],
  roles: [
    {
      title: "Fixture PM",
      session_id: "fixture-full-vendor-session-candidate",
      key: "pm",
      seat: "pm",
      disposition: "new",
      issue: null,
      project_id: project,
      suggested_account: "source:0",
      selected_account: "source:0",
      effort_deferred: true,
    },
  ],
  projects: [{ id: project, name: "Fixture project" }],
  account_options: [
    {
      selection: "source:0",
      label: "work",
      client: "codex",
      home: "/fixture/existing-accounts/codex-work",
    },
  ],
} satisfies Accounts_import_preview_result;

for (const locale of ["en", "ru"] as const) {
  const ru = locale === "ru";
  for (const width of [390, 1024, 1200, 1440]) {
    test(`router import at ${width} in ${locale}`, async ({ page }, info) => {
      await page.setViewportSize({ width, height: width === 390 ? 844 : 900 });
      await addCoreBridge(page, bridge, { locale, preview });
      await page.goto("/?section=settings&settings=accounts");
      await expect(page.locator("[data-ui-ready]")).toBeVisible();
      await page
        .getByRole("button", {
          name: ru ? "Импорт настроек роутера" : "Import router settings",
        })
        .click();
      const dialog = page.getByRole("dialog");
      await dialog.getByRole("button", { name: /accounts\.json/ }).click();
      await dialog.getByRole("button", { name: /compact\.json/ }).click();
      await dialog
        .getByRole("button", {
          name: ru ? "Предпросмотр" : "Preview",
          exact: true,
        })
        .click();
      await expect(
        dialog.getByText("work", { exact: false }).first(),
      ).toBeVisible();
      const confirm = dialog.getByRole("button", {
        name: ru ? "Подтвердить импорт" : "Confirm import",
      });
      await expect(confirm).toBeDisabled();
      await expect
        .poll(() =>
          dialog.evaluate((node) => node.scrollWidth - node.clientWidth),
        )
        .toBe(0);
      await dialog.evaluate((node) => {
        node.scrollTop = 0;
      });
      await shot(page, {
        path: info.outputPath(`router-import-${locale}-${width}-preview.png`),
        animations: "disabled",
      });
      await dialog
        .getByRole("checkbox", {
          name: ru ? /временные паузы/ : /active timed holds/,
        })
        .check();
      await dialog
        .getByRole("checkbox", {
          name: ru ? "Сохранить сокращённый список" : "Apply this reduced list",
        })
        .check();
      await dialog
        .getByRole("button", {
          name: ru ? "Подтвердить ключ роли" : "Confirm this role key",
        })
        .click();
      await dialog
        .getByLabel(ru ? "Аккаунт роли" : "Role account", { exact: true })
        .selectOption("source:0");
      await dialog
        .getByRole("button", {
          name: ru ? "Проверить выбор" : "Review choices",
        })
        .click();
      await expect(confirm).toBeEnabled();
      await confirm.click();
      await expect(dialog.getByRole("status")).toContainText(
        ru ? "Сохранено" : "Saved",
      );
      expect(
        await page.evaluate(
          () => Reflect.get(window, "ADE_IMPORT_CALLS") as string[],
        ),
      ).toContain("account.import.confirm");
    });
  }
}
