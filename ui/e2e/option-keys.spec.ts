// Mac-2: the Option key in a terminal on a Mac (platform.md 8). The browser
// here says it runs on a Mac before the page loads, and the demo shell shows
// the printable bytes of what the terminal sent.
import { expect, test, type Page } from "@playwright/test";
import type { Common_Terminal } from "../src/ipc/wire.generated";
import { addCoreBridge, shot, type FixtureBuild } from "./support/core-build";
import { epoch, teamProject, terminals } from "./support/control-core";

const switchName = "Option как Meta в терминале";

async function onMac(page: Page) {
  await page.addInitScript(() => {
    window.ADE_RENDERER = "dom";
    Object.defineProperty(navigator, "platform", { get: () => "MacIntel" });
    Object.defineProperty(navigator, "userAgentData", {
      get: () => ({ platform: "macOS" }),
    });
  });
}

/** Presses a key in the demo shell and returns the line the shell then read. */
async function lineAfter(page: Page, key: string) {
  await page.goto("./?terminal=demo");
  await expect(page.locator(".terminal-screen")).toHaveAttribute(
    "data-attachment",
    "attached",
  );
  await page.getByRole("textbox", { name: "Ввод в терминал" }).focus();
  await page.keyboard.press(key);
  await page.keyboard.type("+end");
  await page.keyboard.press("Enter");
  const rows = page.locator(".xterm-rows");
  const answer = /Вы ввели:\s(.*?)\+end/;
  await expect(rows).toContainText(answer);
  return answer.exec((await rows.textContent()) ?? "")?.[1];
}

test("Option with an arrow moves by word on a Mac", async ({ page }) => {
  await onMac(page);
  expect(await lineAfter(page, "Alt+ArrowLeft")).toBe("b");
  expect(await lineAfter(page, "Alt+ArrowRight")).toBe("f");
});

test("Option as Meta is off by default and applies when enabled", async ({
  page,
}) => {
  await onMac(page);
  expect(await lineAfter(page, "Alt+d")).toBe("");
  await page.goto("./?section=settings");
  const option = page.getByRole("switch", { name: switchName });
  await expect(option).not.toBeChecked();
  await option.check();
  await page.reload();
  await expect(option).toBeChecked();
  expect(await lineAfter(page, "Alt+d")).toBe("d");
});

test("Option as Meta is offered on a Mac only", async ({ page }) => {
  await page.goto("./?section=settings");
  await expect(
    page.getByRole("switch", { name: "Экранный диктор в терминале" }),
  ).toBeVisible();
  await expect(page.getByRole("switch", { name: switchName })).toHaveCount(0);
});

// Mac-2 fix round 1: an iPhone and an iPad have Apple shortcuts but no
// «Option как Meta в терминале». Safari there has no `userAgentData`, and
// iPadOS in desktop mode reports `MacIntel` with a touch screen.
const appleDevices = [
  { name: "an iPad in desktop mode", platform: "MacIntel", touch: 5 },
  { name: "an iPad", platform: "iPad", touch: 5 },
  { name: "an iPhone", platform: "iPhone", touch: 5 },
];

async function asDevice(page: Page, platform: string, touch: number) {
  await page.addInitScript(
    ([platform, touch]) => {
      Object.defineProperty(navigator, "platform", { get: () => platform });
      Object.defineProperty(navigator, "userAgentData", {
        get: () => undefined,
      });
      Object.defineProperty(navigator, "maxTouchPoints", { get: () => touch });
    },
    [platform, touch] as const,
  );
}

/**
 * Opens the palette with ⌘K, searches it for both terminal settings and
 * waits for the screen-reader row, so a missing Option row is not just late.
 */
async function paletteRows(page: Page) {
  await page.keyboard.press("Meta+k");
  const palette = page.getByRole("dialog", { name: "Палитра команд" });
  await expect(palette.getByRole("combobox")).toBeFocused();
  await palette.getByRole("combobox").fill("в терминале");
  await expect(
    palette.getByRole("option", { name: /Экранный диктор в терминале/ }),
  ).toHaveCount(1);
  return palette.getByRole("option", { name: new RegExp(switchName) });
}

test("Option as Meta is offered in Settings and the palette on macOS", async ({
  page,
}, info) => {
  await onMac(page);
  await page.goto("./?section=settings&settings=general");
  const option = page.getByRole("switch", { name: switchName });
  for (const width of [390, 1024, 1200, 1440]) {
    await page.setViewportSize({ width, height: width === 390 ? 844 : 900 });
    await option.scrollIntoViewIfNeeded();
    await expect(option).toBeVisible();
    await expect(option).toBeInViewport();
    await shot(page, {
      path: info.outputPath(`mac-2-settings-option-as-meta-${width}.png`),
      animations: "disabled",
    });
  }
  await expect(await paletteRows(page)).toHaveCount(1);
});

for (const device of appleDevices)
  test(`Option as Meta is not offered on ${device.name}, which keeps ⌘K`, async ({
    page,
  }) => {
    await asDevice(page, device.platform, device.touch);
    await page.goto("./?section=settings");
    await expect(
      page.getByRole("switch", { name: "Экранный диктор в терминале" }),
    ).toBeVisible();
    await expect(page.getByRole("switch", { name: switchName })).toHaveCount(0);
    await expect(await paletteRows(page)).toHaveCount(0);
  });

// Mac-2 fix round 1: the setting changes in one open terminal, with no reload.
// The fake core answers `settings.get`, which the window reads every two
// seconds, and keeps the bytes of each `terminal.input`: the screen shows no
// ESC, so the test reads what the terminal sent to the core.
type MetaFixture = {
  meta: boolean | undefined;
  served: boolean | undefined;
  sent: string[];
  attaches: number;
};

function metaBridge(
  setup: FixtureBuild & {
    project: typeof teamProject;
    shell: Common_Terminal;
    epoch: string;
  },
) {
  const callbacks = new Map<number, (message: unknown) => void>();
  let channel: ((message: unknown) => void) | undefined;
  let index = 0;
  let stream = 0;
  const ev = 1;
  const terminals = [setup.shell];
  const fixture: MetaFixture = {
    meta: undefined,
    served: undefined,
    sent: [],
    attaches: 0,
  };
  const encoder = new TextEncoder();
  const decoder = new TextDecoder();
  const send = (frame: object) => {
    const bytes = encoder.encode(JSON.stringify(frame));
    const message = new Uint8Array(bytes.length + 1);
    message.set(bytes, 1);
    channel?.({ index: index++, message });
  };
  const reply = (id: number, result: object) =>
    send({ t: "res", id, ev, ok: true, result });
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
  const core = {
    version: "0.1.0",
    instance_id: setup.epoch,
    boot: "fixture",
    state: "ready",
    started_at: setup.shell.created_at,
    build: setup.build,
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
    environment: {
      source: "inherited",
      warning: null,
      read_at: setup.shell.created_at,
    },
    git: { available: true, version: null },
    projects_root: "/projects",
  };

  Object.assign(window, {
    isTauri: true,
    ADE_RENDERER: "dom",
    ADE_META_FIXTURE: fixture,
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
          case "desktop_build":
            return setup.desktop;
          case "list_repositories":
            return [];
          case "core_open":
            channel = callbacks.get(
              (args as { channel: { id: number } }).channel.id,
            );
            index = 0;
            return { conn: 1 };
          case "core_send": {
            const frame = JSON.parse(
              decoder.decode((args as Uint8Array).subarray(1)),
            ) as {
              t: string;
              id: number;
              op: string;
              args: {
                id?: string;
                terminal_id?: string;
                mode?: string;
                data?: string;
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
              return null;
            }
            if (frame.t !== "req") return null;
            const { id, op } = frame;
            switch (op) {
              case "core.status":
                return reply(id, { ...status, limits });
              case "events.subscribe":
                return reply(id, {
                  sub: 1,
                  cursor: { epoch: setup.epoch, ev },
                  snapshot: {
                    core: status,
                    projects: [setup.project],
                    terminals,
                    operations: [],
                    worktrees: [],
                    accounts: [],
                  },
                });
              case "terminal.list":
                return reply(id, { terminals });
              case "role.list":
                return reply(id, { roles: [] });
              case "worktree.list":
                return reply(id, { worktrees: [] });
              case "account.list":
                return reply(id, { accounts: [] });
              case "settings.get":
                if (frame.args.id !== "terminal_option_as_meta") break;
                fixture.served = fixture.meta ?? false;
                return reply(id, {
                  configured: fixture.meta !== undefined,
                  value: fixture.served,
                });
              case "terminal.input": {
                const data = atob(frame.args.data ?? "");
                fixture.sent.push(data);
                return reply(id, { written: data.length });
              }
              case "terminal.attach": {
                const terminal = terminals.find(
                  (item) => item.id === frame.args.terminal_id,
                );
                if (!terminal) break;
                fixture.attaches++;
                stream++;
                const bytes = encoder.encode("$ ready\r\n");
                reply(id, {
                  stream,
                  mode: frame.args.mode ?? "control",
                  mode_used: "snapshot",
                  generation: terminal.generation,
                  state: terminal.state,
                  size: terminal.size,
                  output_epoch: setup.epoch,
                  seq_head: bytes.length,
                });
                send({
                  t: "evt",
                  stream,
                  name: "stream.snapshot",
                  data: {
                    snap: 1,
                    seq: bytes.length,
                    generation: terminal.generation,
                    ...terminal.size,
                    encoding: "vt-replay-1",
                    bytes: bytes.length,
                  },
                });
                const message = new Uint8Array(17 + bytes.length);
                message[0] = 1;
                const header = new DataView(message.buffer, 1);
                header.setUint8(0, 2);
                header.setUint8(1, 1);
                header.setUint32(4, stream);
                header.setBigUint64(8, BigInt(bytes.length));
                message.set(bytes, 17);
                channel?.({ index: index++, message });
                return null;
              }
              case "terminal.resize":
              case "terminal.detach":
                return reply(id, {});
            }
            send({
              t: "res",
              id,
              ev,
              ok: false,
              error: {
                code: "unsupported",
                message: op,
                retryable: false,
                admitted: false,
                details: {},
              },
            });
            return null;
          }
          default:
            return null;
        }
      },
    },
  });
}

const fixtureOf = (page: Page) =>
  page.evaluate(() => {
    const { meta, served, sent, attaches } = (
      window as unknown as { ADE_META_FIXTURE: MetaFixture }
    ).ADE_META_FIXTURE;
    return { meta, served, sent: sent.join(""), attaches };
  });

/** What the terminal sent to the core for the keys, ESC written out. */
async function bytesFor(page: Page, keys: string[]) {
  await page.evaluate(() => {
    (
      window as unknown as { ADE_META_FIXTURE: MetaFixture }
    ).ADE_META_FIXTURE.sent.length = 0;
  });
  for (const key of keys) await page.keyboard.press(key);
  // A plain key last: once it arrives, every key before it has been sent.
  await page.keyboard.press("Period");
  await expect.poll(async () => (await fixtureOf(page)).sent).toMatch(/[.]$/);
  return (await fixtureOf(page)).sent.replaceAll("\x1b", "ESC ");
}

/** Sets the setting in the core and waits for the window to read it. */
async function coreSetsMeta(page: Page, enabled: boolean) {
  await page.evaluate((enabled) => {
    (
      window as unknown as { ADE_META_FIXTURE: MetaFixture }
    ).ADE_META_FIXTURE.meta = enabled;
  }, enabled);
  await expect
    .poll(async () => (await fixtureOf(page)).served, { timeout: 10_000 })
    .toBe(enabled);
}

test("Option as Meta turns off, on and off in one open terminal without a reload", async ({
  page,
}) => {
  await onMac(page);
  const shell: Common_Terminal = {
    ...terminals[0]!,
    shell: { program: "/bin/bash", args: [] },
    title: "bash",
    title_user: null,
    title_program: null,
    accounts: undefined,
    agent: undefined,
  };
  await addCoreBridge(page, metaBridge, {
    project: teamProject,
    shell,
    epoch,
  });
  await page.goto(`./?project=${teamProject.id}&tab=terminals`);
  await expect(
    page.locator(".project-terminals .terminal-screen"),
  ).toHaveAttribute("data-attachment", "attached");
  await page.locator(".project-terminals .xterm-helper-textarea").focus();
  const keys = ["Alt+ArrowLeft", "Alt+ArrowRight", "Alt+d"];

  const off = await bytesFor(page, keys);
  expect(off.startsWith("ESC bESC f")).toBe(true);
  expect(off).not.toContain("ESC d");

  await coreSetsMeta(page, true);
  expect(await bytesFor(page, keys)).toBe("ESC bESC fESC d.");

  await coreSetsMeta(page, false);
  const offAgain = await bytesFor(page, keys);
  expect(offAgain.startsWith("ESC bESC f")).toBe(true);
  expect(offAgain).not.toContain("ESC d");

  expect((await fixtureOf(page)).attaches).toBe(1);
});
