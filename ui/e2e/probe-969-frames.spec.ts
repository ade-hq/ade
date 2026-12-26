import { expect, test } from "@playwright/test";
import { addCoreBridge, shot, type FixtureBuild } from "./support/core-build";
import type {
  Common_Account,
  Common_account_create_args,
} from "../src/ipc/wire.generated";

/** With `language` OpenCode 2 can be set up, and the screen speaks it. */
type Setup = FixtureBuild & { language?: "ru" | "en" };

/** What the page holds for the cases that set OpenCode 2 up. */
interface Bridge {
  calls: { op: string; args: unknown }[];
  /** The core's word after the sign-in tab has stored a sign-in. */
  signedIn(): void;
}

function coreBridge(setup: Setup) {
  if (setup.language)
    localStorage.setItem("ade.ui.language.v1", setup.language);
  const at = "2026-12-16T00:00:00.000Z";
  const epoch = "01a254bc-f780-7000-8000-1c0000000000";
  const core = {
    version: setup.build,
    build: setup.build,
    instance_id: epoch,
    boot: "fixture",
    state: "ready",
    started_at: at,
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
      schema_version: 18,
      path: "/state/ade.sqlite3",
      last_backup: null,
      last_backup_missing: false,
    },
    environment: { source: "inherited", warning: null, read_at: at },
    git: { available: true, version: null },
    projects_root: "/projects",
  };
  const clients = [
    "claude_code",
    "codex",
    "qwen_code",
    "antigravity",
    "open_code2",
  ].map((client) => ({
    client,
    installed: false,
    program: null,
    version: null,
    home_variable: null,
    default_home: null,
    multi_account: client !== "antigravity",
    checked_at: at,
    ...(client === "open_code2" && {
      launch_available: false,
      home_variables: [
        "XDG_CONFIG_HOME",
        "XDG_DATA_HOME",
        "XDG_CACHE_HOME",
        "XDG_STATE_HOME",
      ],
    }),
    ...(client === "open_code2" &&
      setup.language && {
        launch_available: undefined,
        installed: true,
        program: "/usr/local/bin/opencode2",
        version: "2.5.1",
      }),
  }));
  const callbacks = new Map<number, (message: unknown) => void>();
  let channel: ((message: unknown) => void) | undefined;
  let index = 0;
  let callbackId = 0;
  const encoder = new TextEncoder();
  const decoder = new TextDecoder();
  const send = (frame: object) => {
    const payload = encoder.encode(JSON.stringify(frame));
    const message = new Uint8Array(payload.length + 1);
    message.set(payload, 1);
    channel?.({ index: index++, message });
  };
  let ev = 1;
  const one = (
    n: number,
    client: Common_Account["client"],
    label: string,
    method: string,
  ): Common_Account => ({
    id: `01a254bc-f780-7006-8006-1c000000000${n}`,
    client,
    label,
    kind: "subscription",
    overage: "none",
    home: {
      path: `/state/accounts/${client}/${n}`,
      canonical_path: `/state/accounts/${client}/${n}`,
      location: "ade",
      origin: "created",
      state: "ok",
    },
    is_default: n === 1 || n === 3,
    projection: "ade",
    sign_in: {
      state: "signed_in",
      source: "vendor_status",
      method,
      identity: null,
      plan: null,
      expires_at: null,
      checked_at: at,
    },
    limits: null,
    created_at: at,
    updated_at: at,
  });
  const accounts: Common_Account[] = [
    one(1, "claude_code", "Claude 1", "claude.ai"),
    one(2, "claude_code", "Claude 2", "api_key"),
    one(3, "codex", "Codex 1", "apiKey"),
  ];
  const calls: Bridge["calls"] = [];
  const emit = (name: string, data: object) =>
    send({ t: "evt", sub: 1, ev: ++ev, name, data });
  const create = (args: Common_account_create_args) => {
    const path = "/state/accounts/open_code2/01a254bc";
    const account: Common_Account = {
      id: "01a254bc-f780-7006-8006-1c0000000006",
      client: args.client,
      label: args.label,
      kind: args.kind,
      overage: args.overage ?? "unknown",
      home: {
        path,
        canonical_path: path,
        location: "ade",
        origin: "created",
        state: "ok",
      },
      is_default: true,
      projection: "ade",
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
      created_at: at,
      updated_at: at,
    };
    accounts.push(account);
    emit("account.added", { account });
    return { account, outcome: "created" };
  };
  const bridge: Bridge = {
    calls,
    signedIn() {
      const account = accounts[0]!;
      account.sign_in = {
        ...account.sign_in,
        state: "configured",
        source: "credential_present",
        checked_at: at,
      };
      emit("account.updated", { account });
    },
  };
  const results: Record<string, object> = {
    "core.status": { ...status, limits },
    "events.subscribe": {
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
    },
    "account.list": { accounts },
    "account.detect": { clients, candidates: [] },
    ...(setup.language && {
      "account.sign_in": {
        terminal_id: "01a254bc-f780-7007-8007-1c0000000007",
      },
    }),
  };
  Object.assign(window, {
    isTauri: true,
    ADE_BRIDGE: bridge,
    __TAURI_INTERNALS__: {
      transformCallback(callback: (message: unknown) => void) {
        callbacks.set(++callbackId, callback);
        return callbackId;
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
          case "desktop_build":
            return setup.desktop;
          case "list_repositories":
            return [];
          case "core_send": {
            const frame = JSON.parse(
              decoder.decode((args as Uint8Array).subarray(1)),
            ) as { t: string; id: number; op: string; args: unknown };
            if (frame.t === "hello") {
              send({
                t: "welcome",
                protocol: 1,
                core,
                features: ["agents", "accounts"],
                limits,
                principal: { kind: "owner", via: "peer" },
                grants: [{ ops: ["*"], scope: { kind: "all" } }],
              });
            }
            if (frame.t === "req") {
              calls.push({ op: frame.op, args: frame.args });
              const result =
                frame.op === "account.create"
                  ? create(frame.args as Common_account_create_args)
                  : results[frame.op];
              send(
                result
                  ? { t: "res", id: frame.id, ev, ok: true, result }
                  : {
                      t: "res",
                      id: frame.id,
                      ev,
                      ok: false,
                      error: {
                        code: "unsupported",
                        message: "unsupported",
                        retryable: false,
                        admitted: false,
                        details: {},
                      },
                    },
              );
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


for (const language of ["ru", "en"] as const)
  for (const width of [390, 1200, 1440])
    test(`frames969 ${language} ${width}`, async ({ page }, info) => {
      await page.setViewportSize({ width, height: 900 });
      await addCoreBridge(page, coreBridge, { language });
      await page.goto("/?section=settings&settings=accounts");
      const more = language === "ru" ? "Подробнее" : "Details";
      for (const label of ["Claude 1", "Claude 2", "Codex 1"])
        await page
          .getByRole("button", { name: `${more}: ${label}`, exact: true })
          .click();
      for (const client of ["claude_code", "codex"]) {
        const card = page.locator(
          `section.accounts-client[data-client="${client}"]`,
        );
        await expect(card).toBeVisible();
        console.log(client, (await card.innerText()).replaceAll("\n", " | "));
        await card.screenshot({
          path: info.outputPath(`${client}-${language}-${width}.png`),
        });
      }
      const wide = () => document.documentElement.scrollWidth;
      expect(await page.evaluate(wide)).toBeLessThanOrEqual(width);
      await shot(page, {
        path: info.outputPath(`page-${language}-${width}.png`),
      });
    });
