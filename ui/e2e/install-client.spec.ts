// ADE-90: installing a client the core did not find (accounts.md 2.7). The
// offer says what will happen, progress shows the vendor's output, the done
// state shows the found client; a failed install keeps the output. The core
// here is a bridge in the page: no real vendor script, download or install is
// involved. Screenshots of the three states at 390 and 1440 go to the CI
// artifacts.
import { expect, test, type Page } from "@playwright/test";
import { addCoreBridge, shot, type FixtureBuild } from "./support/core-build";
import type { Common_AccountInstall } from "../src/ipc/wire.generated";

const epoch = "01a254bc-f780-7000-8000-820000000000";
const installId = "01a254bc-f780-7006-8006-82000000006a";
const at = "2026-12-11T04:00:00.000Z";

type Bridge = {
  asked: unknown[];
  /** Pushes an event on the `accounts` topic, as the core does. */
  emit(name: string, data: object): void;
  /** Makes the next `account.detect` find the client. */
  found(): void;
};

type Setup = { epoch: string; at: string; installId: string } & FixtureBuild;

/** The core's side of the desktop bridge, in the page before the app loads. */
function coreBridge(setup: Setup) {
  const core = {
    version: "0.1.0",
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
  };
  const plan = {
    platform: "linux",
    // What the core really sends for Qwen on Linux: the file form, never a pipe into a shell.
    command: "bash <script>",
    script_url:
      "https://qwen-code-assets.oss-cn-hangzhou.aliyuncs.com/installation/install-qwen-standalone.sh",
    source_host: "qwen-code-assets.oss-cn-hangzhou.aliyuncs.com",
    other_hosts: ["github.com"],
    files: ["~/.local/bin/qwen", "~/.local/lib/qwen-code"],
    profile_edit: "shell_profile",
    profile_files: ["~/.bashrc"],
    notes: ["alibaba_bucket"],
  };
  let qwenFound = false;
  const detect = () =>
    ["claude_code", "codex", "qwen_code", "antigravity"].map((client) => {
      const installed =
        client === "claude_code" ||
        client === "codex" ||
        (client === "qwen_code" && qwenFound);
      return {
        client,
        installed,
        program: installed ? `/home/user/.local/bin/${client}` : null,
        version: installed && client === "qwen_code" ? "0.9.1" : null,
        home_variable: null,
        default_home: `~/.${client}`,
        multi_account: client !== "antigravity",
        checked_at: setup.at,
        ...(installed ? {} : { install: { ...plan, notes: [] } }),
        ...(client === "qwen_code" && !installed ? { install: plan } : {}),
      };
    });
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
  const reply = (id: number, result: object) =>
    send({ t: "res", id, ev, ok: true, result });
  const refuse = (id: number, code: string) =>
    send({
      t: "res",
      id,
      ev,
      ok: false,
      error: {
        code,
        message: code,
        retryable: false,
        admitted: false,
        details: {},
      },
    });
  const state: Bridge = {
    asked: [],
    emit(name, data) {
      send({ t: "evt", sub: 1, ev: ++ev, name, data });
    },
    found() {
      qwenFound = true;
    },
  };
  Object.assign(window, {
    isTauri: true,
    ADE_BRIDGE: state,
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
          case "desktop_build":
            return setup.desktop;
          case "list_repositories":
            return [];
          case "core_send": {
            const body = args as Uint8Array;
            const frame = JSON.parse(decoder.decode(body.subarray(1))) as {
              t: string;
              id: number;
              op: string;
              args: Record<string, unknown>;
            };
            if (frame.t === "hello")
              send({
                t: "welcome",
                protocol: 1,
                core,
                features: ["agents", "accounts"],
                limits,
                principal: { kind: "owner", via: "peer" },
                grants: [{ ops: ["*"], scope: { kind: "all" } }],
              });
            if (frame.t !== "req") return null;
            switch (frame.op) {
              case "core.status":
                reply(frame.id, { ...status, limits });
                break;
              case "events.subscribe":
                reply(frame.id, {
                  sub: 1,
                  cursor: { epoch: setup.epoch, ev },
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
              case "account.list":
                reply(frame.id, { accounts: [] });
                break;
              case "account.detect":
                reply(frame.id, { clients: detect(), candidates: [] });
                break;
              case "account.client_icons":
                reply(frame.id, { icons: [] });
                break;
              case "account.install.get":
                refuse(frame.id, "not_found");
                break;
              case "account.install": {
                state.asked.push(frame.args);
                reply(frame.id, {
                  install: {
                    install_id: setup.installId,
                    client: frame.args.client,
                    state: "downloading",
                    script_sha256: null,
                    exit_code: null,
                    output: "",
                    output_truncated: false,
                    failure: null,
                    failure_detail: null,
                    program: null,
                    version: null,
                    started_at: setup.at,
                    finished_at: null,
                  },
                });
                break;
              }
              default:
                refuse(frame.id, "unsupported");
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

async function open(page: Page, width: number) {
  await page.setViewportSize({ width, height: width === 390 ? 844 : 900 });
  await addCoreBridge(page, coreBridge, { epoch, at, installId });
  await page.goto("/?section=settings&settings=accounts");
}

function install(patch: Partial<Common_AccountInstall>): Common_AccountInstall {
  return {
    install_id: installId,
    client: "qwen_code",
    state: "running",
    script_sha256: "a".repeat(64),
    exit_code: null,
    output: "",
    output_truncated: false,
    failure: null,
    failure_detail: null,
    program: null,
    version: null,
    started_at: at,
    finished_at: null,
    ...patch,
  };
}

async function push(page: Page, value: Common_AccountInstall) {
  await page.evaluate(
    (data) =>
      (window as unknown as { ADE_BRIDGE: Bridge }).ADE_BRIDGE.emit(
        "account.install.updated",
        { install: data },
      ),
    value,
  );
}

const output =
  "Downloading qwen-code 0.9.1 ...\nExtracting to /home/user/.local/lib/qwen-code\nLinked /home/user/.local/bin/qwen\n";

// No width changes what an install says, so it runs at one.
test(`a missing client is offered, installed and found at 390px`, async ({
  page,
}, info) => {
  await open(page, 390);
  const client = page.locator(
    'section.accounts-client[data-client="qwen_code"]',
  );
  // Only a client that is not found offers the install.
  await expect(
    page
      .locator('section.accounts-client[data-client="claude_code"]')
      .getByRole("button", { name: "Установить", exact: true }),
  ).toHaveCount(0);
  await client.getByRole("button", { name: "Установить", exact: true }).click();

  // The offer: host, command, other hosts, files, profile, notes.
  const offer = client.getByRole("group", { name: /Установка/ });
  await expect(offer).toContainText(
    "qwen-code-assets.oss-cn-hangzhou.aliyuncs.com",
  );
  await expect(offer).toContainText("bash <script>");
  await expect(offer).not.toContainText("curl");
  await expect(offer).toContainText("github.com");
  await expect(offer).toContainText("~/.local/bin/qwen");
  await expect(offer).toContainText("допишет строку PATH в ~/.bashrc");
  await expect(offer).toContainText("Alibaba Cloud");
  await expect(offer).toContainText("не выполняет вход");
  await page.evaluate(() => document.fonts.ready);
  await shot(client, {
    path: info.outputPath(`install-offer-390.png`),
    animations: "disabled",
  });

  // Confirm: the core is asked once, for this client.
  await offer.getByRole("button", { name: "Установить", exact: true }).click();
  await expect
    .poll(() =>
      page.evaluate(
        () => (window as unknown as { ADE_BRIDGE: Bridge }).ADE_BRIDGE.asked,
      ),
    )
    .toEqual([{ client: "qwen_code" }]);

  // Progress: the step and the vendor's output as it arrives.
  await push(page, install({ state: "running", output }));
  const progress = client.getByRole("group", { name: "Установка Qwen Code" });
  await expect(progress).toContainText("Установщик работает");
  await expect(progress.locator("pre")).toContainText("Linked /home/user");
  await expect(progress.getByRole("button", { name: "Закрыть" })).toHaveCount(
    0,
  );
  await shot(client, {
    path: info.outputPath(`install-progress-390.png`),
    animations: "disabled",
  });

  // Done: the core found the client, the screen shows it.
  await page.evaluate(() =>
    (window as unknown as { ADE_BRIDGE: Bridge }).ADE_BRIDGE.found(),
  );
  await push(
    page,
    install({
      state: "succeeded",
      exit_code: 0,
      output,
      program: "/home/user/.local/bin/qwen_code",
      version: "0.9.1",
      finished_at: at,
    }),
  );
  await expect(progress).toContainText(
    "Установлен: /home/user/.local/bin/qwen_code, версия 0.9.1",
  );
  await expect(progress).toContainText("откройте новый");
  // The client is found: no install button any more.
  await expect(
    client.getByRole("button", { name: "Установить", exact: true }),
  ).toHaveCount(0);
  await shot(client, {
    path: info.outputPath(`install-done-390.png`),
    animations: "disabled",
  });
});

test(
  "a failed install shows the exit code and the output",
  { tag: "@nightly-webkit" },
  async ({ page }) => {
    await open(page, 390);
    const client = page.locator(
      'section.accounts-client[data-client="qwen_code"]',
    );
    await client
      .getByRole("button", { name: "Установить", exact: true })
      .click();
    await client
      .getByRole("group", { name: /Установка/ })
      .getByRole("button", { name: "Установить", exact: true })
      .click();
    await push(
      page,
      install({
        state: "failed",
        exit_code: 3,
        output: "curl: (22) The requested URL returned error: 403\n",
        failure: "exit_nonzero",
        finished_at: at,
      }),
    );
    const progress = client.getByRole("group", { name: "Установка Qwen Code" });
    await expect(progress.getByRole("alert")).toContainText("с кодом 3");
    await expect(progress.locator("pre")).toContainText("error: 403");
    // Closing the failure brings the offer's button back for another try.
    await progress.getByRole("button", { name: "Закрыть" }).click();
    await expect(
      client.getByRole("button", { name: "Установить", exact: true }),
    ).toBeVisible();
  },
);

for (const [width, height] of [
  [390, 844],
  [800, 600],
] as const) {
  test(`@webkit ADE-889 frame English install progress at ${width}px`, async ({
    page,
  }, info) => {
    await page.addInitScript(() =>
      localStorage.setItem("ade.ui.language.v1", "en"),
    );
    await open(page, width);
    await page.setViewportSize({ width, height });
    const client = page.locator(
      'section.accounts-client[data-client="qwen_code"]',
    );
    await push(
      page,
      install({ state: "detecting", output: "Checking after install\n" }),
    );
    const progress = client.getByRole("group", {
      name: "Installing Qwen Code",
      exact: true,
    });
    await expect(progress).toContainText(
      "Checking whether Qwen Code is installed…",
    );
    await progress.scrollIntoViewIfNeeded();
    await shot(page, {
      path: info.outputPath(`install-progress-en-${width}.png`),
    });
  });
}
