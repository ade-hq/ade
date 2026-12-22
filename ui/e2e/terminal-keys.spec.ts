// ADE-459: which bytes the keys of a terminal send, by what reads them there.
// The key events are the browser's own; the real layouts of a desktop are
// pressed in the hosted window (ui/e2e/desktop/real-core.js).
import { expect, test, type Page } from "@playwright/test";
import type {
  Common_CodexDialogueSetup,
  Common_Terminal,
} from "../src/ipc/wire.generated";
import { addCoreBridge, type FixtureBuild } from "./support/core-build";
import {
  accounts,
  epoch,
  roles,
  teamProject,
  terminals,
} from "./support/control-core";

const role: Common_Terminal = { ...terminals[0]!, project_id: teamProject.id };
const shell: Common_Terminal = {
  ...role,
  shell: { program: "/bin/bash", args: [] },
  title: "bash",
  title_user: null,
  title_program: null,
  accounts: undefined,
  agent: undefined,
};
/** A Codex role that has started and waits for its first message. */
const codexRole: Common_Terminal = {
  ...role,
  agent: {
    ...role.agent!,
    client: "codex",
    state: "unknown",
    notes: [],
    session: {
      ...role.agent!.session,
      client: "codex",
      verification: "pending",
    },
  },
};
const codexSetup: Common_CodexDialogueSetup = {
  hooks_path: "/accounts/codex/hooks.json",
  state: "approval_recorded",
  launch_shape: false,
};

type Fixture = {
  /** Every byte sent to the terminal, one character each. */
  input(): string;
  /** What the page copied, and the editing commands it ran. */
  copies: string[];
  commands: string[];
  update(next: Common_Terminal): void;
};

function bridge(
  setup: FixtureBuild & {
    project: typeof teamProject;
    terminal: Common_Terminal;
    roles: typeof roles;
    accounts: typeof accounts;
    epoch: string;
    codexSetup: Common_CodexDialogueSetup;
  },
) {
  const callbacks = new Map<number, (message: unknown) => void>();
  let channel: ((message: unknown) => void) | undefined;
  let index = 0;
  let ev = 1;
  let stream = 0;
  let terminal = setup.terminal;
  let input = "";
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
    started_at: terminal.created_at,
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
    environment: { source: "inherited", warning: null, read_at: null },
    git: { available: true, version: null },
    projects_root: "/projects",
  };
  const fixture: Fixture = {
    input: () => input,
    copies: [],
    commands: [],
    update(next) {
      terminal = next;
      send({
        t: "evt",
        sub: 1,
        ev: ++ev,
        name: "terminal.updated",
        data: { terminal },
      });
    },
  };

  Object.defineProperty(navigator, "clipboard", {
    value: {
      writeText: async (text: string) => {
        fixture.copies.push(text);
      },
    },
  });
  document.execCommand = (command: string) => {
    fixture.commands.push(command);
    return true;
  };
  Object.assign(window, {
    isTauri: true,
    ADE_RENDERER: "dom",
    ADE_KEYS_FIXTURE: fixture,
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
              args: { mode?: string; data?: string };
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
                    terminals: [terminal],
                    operations: [],
                    worktrees: [],
                    accounts: setup.accounts,
                  },
                });
              case "terminal.list":
                return reply(id, { terminals: [terminal] });
              case "role.list":
                return reply(id, { roles: terminal.agent ? setup.roles : [] });
              case "worktree.list":
                return reply(id, { worktrees: [] });
              case "account.list":
                return reply(id, { accounts: setup.accounts });
              case "terminal.attach": {
                stream++;
                // The program asks for bracketed paste, so one paste shows as one.
                const bytes = encoder.encode("\x1b[?2004hready\r\n");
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
              case "terminal.input": {
                const bytes = atob(frame.args.data!);
                input += bytes;
                return reply(id, { written: bytes.length });
              }
              case "terminal.resize":
              case "terminal.detach":
                return reply(id, {});
              case "dialogue.read":
                return reply(id, {
                  state: "unavailable",
                  client: terminal.agent?.client ?? "claude_code",
                  reason: "session_pending",
                  ...(terminal.agent?.client === "codex"
                    ? { codex_setup: setup.codexSetup }
                    : {}),
                });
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

const focusTerminal = (page: Page) =>
  page.getByRole("textbox", { name: "Ввод в терминал" }).focus();

async function open(page: Page, terminal: Common_Terminal) {
  await page.setViewportSize({ width: 1440, height: 900 });
  await page.addInitScript(() => {
    localStorage.setItem("ade.ui.language.v1", "ru");
  });
  await addCoreBridge(page, bridge, {
    project: teamProject,
    terminal,
    roles,
    accounts,
    epoch,
    codexSetup,
  });
  await page.goto(`/?project=${teamProject.id}&tab=terminals`);
  await expect(
    page.locator(".project-terminals .terminal-screen"),
  ).toHaveAttribute("data-attachment", "attached");
  await focusTerminal(page);
}

const input = (page: Page) =>
  page.evaluate(() =>
    (
      window as unknown as { ADE_KEYS_FIXTURE: Fixture }
    ).ADE_KEYS_FIXTURE.input(),
  );
const update = (page: Page, next: Common_Terminal) =>
  page.evaluate(
    (value) =>
      (
        window as unknown as { ADE_KEYS_FIXTURE: Fixture }
      ).ADE_KEYS_FIXTURE.update(value),
    next,
  );

const newLine = "\x1b\r";
for (const [name, terminal, sent] of [
  ["a role", role, newLine],
  [
    "a tab of the agent's own",
    { ...shell, shell: { program: "/usr/bin/claude", args: [] } },
    newLine,
  ],
  [
    "an agent started by hand",
    { ...shell, hand_session: { client: "claude_code" } },
    newLine,
  ],
  ["a shell", shell, "\r"],
  [
    "a shell with the title an agent left",
    { ...shell, title: "✳ Claude Code", title_program: "✳ Claude Code" },
    "\r",
  ],
] as const satisfies readonly (readonly [string, Common_Terminal, string])[]) {
  test(`Shift+Enter in ${name}`, async ({ page }) => {
    await open(page, terminal);
    await page.keyboard.press("Shift+Enter");
    await expect.poll(() => input(page)).toBe(sent);
    // Enter alone stays Enter everywhere.
    await page.keyboard.press("Enter");
    await expect.poll(() => input(page)).toBe(`${sent}\r`);
  });
}

test("Shift+Enter follows an agent that starts and ends in the shell", async ({
  page,
}) => {
  await open(page, shell);
  const name = page.locator(".terminal-tabs [aria-selected=true]");
  await update(page, { ...shell, hand_session: { client: "codex" } });
  await expect(name).toContainText("Codex");
  await focusTerminal(page);
  await page.keyboard.press("Shift+Enter");
  await expect.poll(() => input(page)).toBe(newLine);
  await update(page, shell);
  await expect(name).not.toContainText("Codex");
  await focusTerminal(page);
  await page.keyboard.press("Shift+Enter");
  await expect.poll(() => input(page)).toBe(`${newLine}\r`);
});

test("Shift+Enter in a role is not a sent message", async ({ page }) => {
  await page.clock.install();
  await open(page, codexRole);
  // Offered 10 s after the first message, while the session has no link.
  const recheck = page
    .getByRole("region", { name: "Диалог" })
    .getByRole("button", { name: "Проверить ещё раз" });
  await page.keyboard.press("Shift+Enter");
  await expect.poll(() => input(page)).toBe(newLine);
  await page.clock.runFor(11_000);
  await expect(recheck).toHaveCount(0);
  await page.keyboard.press("Enter");
  await expect.poll(() => input(page)).toBe(`${newLine}\r`);
  await page.clock.runFor(11_000);
  await expect(recheck).toBeVisible();
});

/** A key as WebKitGTK gives it in the Latin and in the Russian layout. */
const layouts = [
  { layout: "Latin", c: "c", v: "v", b: "b", code: true },
  { layout: "Russian", c: "с", v: "м", b: "и", code: false },
] as const;
type Clip = "text" | "picture" | "picture with HTML" | "empty";
const clipText = "first\nsecond";
const onePaste = "\x1b[200~first\rsecond\x1b[201~";
const pasteKey = "\x16";

/**
 * Presses a key with a modifier. Where the page leaves the key to the browser,
 * the browser's own paste follows, with what `clip` puts on the clipboard.
 */
async function press(
  page: Page,
  key: {
    key: string;
    letter: string;
    code: boolean;
    alt?: boolean;
    shift?: boolean;
    clip?: Clip;
  },
) {
  return page.getByRole("textbox", { name: "Ввод в терминал" }).evaluate(
    (field, { key, letter, code, alt, shift, clip, clipText }) => {
      const event = new KeyboardEvent("keydown", {
        key: shift ? key.toUpperCase() : key,
        code: `Key${letter}`,
        ctrlKey: !alt,
        altKey: Boolean(alt),
        shiftKey: Boolean(shift),
        bubbles: true,
        cancelable: true,
      });
      Object.defineProperty(event, "keyCode", {
        value: code ? letter.charCodeAt(0) : 0,
      });
      const left = field.dispatchEvent(event);
      if (!left || !clip) return left;
      const clipboardData = new DataTransfer();
      if (clip === "text") clipboardData.setData("text/plain", clipText);
      if (clip.startsWith("picture"))
        clipboardData.items.add(
          new File([new Uint8Array(8)], "p.png", { type: "image/png" }),
        );
      if (clip === "picture with HTML")
        clipboardData.setData("text/html", '<img src="p.png">');
      field.dispatchEvent(
        new ClipboardEvent("paste", {
          clipboardData,
          bubbles: true,
          cancelable: true,
        }),
      );
      return left;
    },
    { ...key, clipText },
  );
}

const handStarted: Common_Terminal = {
  ...shell,
  hand_session: { client: "claude_code" },
};
const recorded = (page: Page, what: "copies" | "commands") =>
  page.evaluate(
    (name) =>
      (window as unknown as { ADE_KEYS_FIXTURE: Fixture }).ADE_KEYS_FIXTURE[
        name
      ],
    what,
  );

for (const { layout, c, v, b, code } of layouts) {
  const ctrlV = { key: v, letter: "V", code };

  test(`${layout} layout: Ctrl+C and Alt+B reach the program`, async ({
    page,
  }) => {
    await open(page, shell);
    await press(page, { key: c, letter: "C", code });
    await expect.poll(() => input(page)).toBe("\x03");
    await press(page, { key: b, letter: "B", code, alt: true });
    await expect.poll(() => input(page)).toBe("\x03\x1bb");
  });

  for (const [name, terminal] of [
    ["a role", role],
    ["a hand-started agent", handStarted],
  ] as const)
    test(`${layout} layout: Ctrl+V in ${name}`, async ({ page }) => {
      await open(page, terminal);
      let sent = "";
      for (const [clip, bytes] of [
        ["text", onePaste],
        ["picture", pasteKey],
        ["picture with HTML", pasteKey],
        ["empty", pasteKey],
        ["text", onePaste],
      ] as const) {
        await press(page, { ...ctrlV, clip });
        sent += bytes;
        await expect.poll(() => input(page), { message: clip }).toBe(sent);
      }
    });

  test(`${layout} layout: Ctrl+V goes to the shell after its agent ended`, async ({
    page,
  }) => {
    await open(page, handStarted);
    const name = page.locator(".terminal-tabs [aria-selected=true]");
    await expect(name).toContainText("Claude Code");
    await update(page, shell);
    await expect(name).not.toContainText("Claude Code");
    await focusTerminal(page);
    for (const clip of ["text", "picture", "empty"] as const)
      await press(page, { ...ctrlV, clip });
    await expect.poll(() => input(page)).toBe(pasteKey.repeat(3));
  });

  for (const [name, terminal] of [
    ["a role", role],
    ["a shell", shell],
  ] as const) {
    test(`${layout} layout: Ctrl+Shift+V in ${name}`, async ({ page }) => {
      await open(page, terminal);
      const left = await press(page, { ...ctrlV, shift: true, clip: "text" });
      if (code) {
        // The browser pastes by itself.
        expect(left).toBe(true);
        await expect.poll(() => input(page)).toBe(onePaste);
        expect(await recorded(page, "commands")).toEqual([]);
      } else {
        // WebKitGTK has no such key here, so the page asks for the paste.
        expect(left).toBe(false);
        expect(await recorded(page, "commands")).toEqual(["paste"]);
      }
    });

    test(`${layout} layout: Ctrl+Shift+C in ${name}`, async ({ page }) => {
      await open(page, terminal);
      const copy = { key: c, letter: "C", code, shift: true };
      expect(await press(page, copy)).toBe(false);
      expect(await recorded(page, "copies")).toEqual([]);
      const line = (await page
        .locator(".xterm-rows > div")
        .first()
        .boundingBox())!;
      await page.mouse.dblclick(line.x + 12, line.y + line.height / 2);
      await expect(page.locator(".xterm-selection > div")).not.toHaveCount(0);
      expect(await press(page, copy)).toBe(false);
      await expect.poll(() => recorded(page, "copies")).toEqual(["ready"]);
      // Nothing reached the program: the next key is the first one it gets.
      await page.keyboard.press("x");
      await expect.poll(() => input(page)).toBe("x");
    });
  }
}

test("an empty paste sends nothing to an agent", async ({ page }) => {
  await open(page, role);
  const key = { key: "v", letter: "V", code: true, shift: true };
  await press(page, { ...key, clip: "picture" });
  await press(page, { ...key, clip: "text" });
  await expect.poll(() => input(page)).toBe(onePaste);
});
