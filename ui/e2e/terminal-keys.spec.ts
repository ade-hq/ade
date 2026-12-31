// ADE-459: which bytes the keys of a terminal send, by what reads them there.
// The key events are the browser's own; the real layouts of a desktop are
// pressed in the hosted window (ui/e2e/desktop/real-core.js).
import { expect, test, type Locator, type Page } from "@playwright/test";
import type {
  Common_CodexDialogueSetup,
  Common_Terminal,
} from "../src/ipc/wire.generated";
import { expectColumns } from "./support/columns";
import { addCoreBridge, shot, type FixtureBuild } from "./support/core-build";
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
  /** The program writes; a detached view gets it later, as a replay. */
  output(text: string): void;
  /** Every size the view asked for. */
  sizes: string[];
  /** What the window opened outside itself, in a case that names `files`. */
  opened: [command: string, args: unknown][];
  /** Whether this device owns the terminal, or another one does. */
  owner(owns: boolean): void;
  update(next: Common_Terminal): void;
};

/** Copies freely, only during a press, without the async API, or not at all. */
type CopyMode = "free" | "press" | "none" | "never";

function bridge(
  setup: FixtureBuild & {
    project: typeof teamProject;
    terminal: Common_Terminal;
    roles: typeof roles;
    accounts: typeof accounts;
    epoch: string;
    codexSetup: Common_CodexDialogueSetup;
    clipboard: CopyMode;
    snapshot: string;
    /** The project's files by their printed path, for the case about links. */
    files?: Record<string, string>;
  },
) {
  const callbacks = new Map<number, (message: unknown) => void>();
  let channel: ((message: unknown) => void) | undefined;
  let index = 0;
  let ev = 1;
  let stream = 0;
  let terminal = setup.terminal;
  let size = setup.terminal.size;
  let input = "";
  let attached = false;
  let pressed = false;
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
  // The program asks for bracketed paste, so one paste shows as one.
  const screen = encoder.encode(`\x1b[?2004hready\r\n${setup.snapshot}`);
  let history = new Uint8Array(0);
  const head = () => screen.length + history.length;
  const data = (kind: 1 | 2, seq: number, bytes: Uint8Array) => {
    const message = new Uint8Array(17 + bytes.length);
    message[0] = 1;
    const header = new DataView(message.buffer, 1);
    header.setUint8(0, kind);
    header.setUint8(1, kind === 2 ? 1 : 0);
    header.setUint32(4, stream);
    header.setBigUint64(8, BigInt(seq));
    message.set(bytes, 17);
    channel?.({ index: index++, message });
  };
  // Output keeps within the view's stream credit of 64 KiB, as the core's does.
  let sent = 0;
  let acked = 0;
  const pump = () => {
    while (attached && sent < head() && sent - acked < 49152) {
      const seq = sent;
      sent = Math.min(head(), seq + 16384);
      data(1, seq, history.slice(seq - screen.length, sent - screen.length));
    }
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
    sizes: [],
    opened: [],
    output(text) {
      const bytes = encoder.encode(text);
      const next = new Uint8Array(history.length + bytes.length);
      next.set(history);
      next.set(bytes, history.length);
      history = next;
      pump();
    },
    owner(owner) {
      send({ t: "evt", stream, name: "stream.size_owner", data: { owner } });
    },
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

  window.addEventListener(
    "click",
    () => {
      pressed = true;
      setTimeout(() => (pressed = false));
    },
    true,
  );
  const allowed = () =>
    setup.clipboard === "free" || (pressed && setup.clipboard !== "never");
  Object.defineProperty(navigator, "clipboard", {
    value:
      setup.clipboard === "none"
        ? undefined
        : {
            async writeText(text: string) {
              if (!allowed())
                throw new DOMException("No press", "NotAllowedError");
              fixture.copies.push(text);
            },
            async readText() {
              fixture.commands.push("read");
              return "the owner's text";
            },
          },
  });
  document.execCommand = (command: string) => {
    fixture.commands.push(command);
    if (command !== "copy") return true;
    const field = document.activeElement;
    if (!allowed() || !(field instanceof HTMLTextAreaElement)) return false;
    fixture.copies.push(
      field.value.slice(field.selectionStart, field.selectionEnd),
    );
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
              args: {
                mode?: string;
                data?: string;
                resume?: { epoch: string; seq: number };
                stream?: number;
                seq?: number;
                cols?: number;
                rows?: number;
                path?: string;
              };
            };
            if (frame.t === "hello") {
              send({
                t: "welcome",
                protocol: 1,
                core,
                limits,
                features: [
                  "agents",
                  "accounts",
                  ...(setup.files ? ["terminal_files"] : []),
                ],
                principal: { kind: "owner", via: "peer" },
                grants: [{ ops: ["*"], scope: { kind: "all" } }],
              });
              return null;
            }
            if (frame.t === "ntf") {
              if (frame.args.stream === stream) {
                acked = frame.args.seq!;
                pump();
              }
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
                attached = true;
                const from = frame.args.resume?.seq;
                reply(id, {
                  stream,
                  mode: frame.args.mode ?? "control",
                  mode_used: from === undefined ? "snapshot" : "replay",
                  generation: terminal.generation,
                  state: terminal.state,
                  size,
                  output_epoch: setup.epoch,
                  seq_head: head(),
                });
                sent = acked = from ?? head();
                if (from !== undefined) {
                  pump();
                  return null;
                }
                send({
                  t: "evt",
                  stream,
                  name: "stream.snapshot",
                  data: {
                    snap: 1,
                    seq: head(),
                    generation: terminal.generation,
                    ...size,
                    encoding: "vt-replay-1",
                    bytes: screen.length,
                  },
                });
                data(2, head(), screen);
                return null;
              }
              case "terminal.input": {
                const bytes = atob(frame.args.data!);
                input += bytes;
                return reply(id, { written: bytes.length });
              }
              case "terminal.file":
                if (!setup.files) break;
                return reply(id, {
                  file: setup.files[frame.args.path!] ?? null,
                });
              case "terminal.detach":
                attached = false;
                return reply(id, {});
              case "terminal.resize": {
                // As the core does: the program's grid takes the owner's size.
                const { cols, rows } = frame.args;
                fixture.sizes.push(`${cols}x${rows}`);
                const changed = cols !== size.cols || rows !== size.rows;
                size = { cols: cols!, rows: rows! };
                reply(id, { size });
                if (changed)
                  send({
                    t: "evt",
                    stream,
                    name: "stream.resized",
                    data: { seq: sent, ...size },
                  });
                return null;
              }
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
          case "editor_takes_line":
            return setup.files ? true : null;
          case "open_output_url":
          case "open_file":
            if (setup.files) fixture.opened.push([command, args]);
            return null;
          default:
            return null;
        }
      },
    },
  });
}

const focusTerminal = (page: Page) =>
  page.getByRole("textbox", { name: "Ввод в терминал" }).focus();

async function open(
  page: Page,
  terminal: Common_Terminal,
  {
    width = 1440,
    locale = "ru",
    clipboard = "free" as CopyMode,
    snapshot = "",
    mac = false,
    files = undefined as Record<string, string> | undefined,
  } = {},
) {
  await page.setViewportSize({ width, height: width === 390 ? 844 : 900 });
  await page.addInitScript((language) => {
    localStorage.setItem("ade.ui.language.v1", language);
  }, locale);
  if (mac)
    await page.addInitScript(() => {
      Object.defineProperty(navigator, "platform", { value: "MacIntel" });
      Object.defineProperty(navigator, "userAgentData", { value: undefined });
    });
  await addCoreBridge(page, bridge, {
    project: teamProject,
    terminal,
    roles,
    accounts,
    epoch,
    codexSetup,
    clipboard,
    snapshot,
    files,
  });
  await page.goto(`/?project=${teamProject.id}&tab=terminals`);
  await expect(
    page.locator(".project-terminals .terminal-screen"),
  ).toHaveAttribute("data-attachment", "attached");
  if (locale === "ru") await focusTerminal(page);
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
    meta?: boolean;
    shift?: boolean;
    clip?: Clip;
  },
) {
  return page.getByRole("textbox", { name: "Ввод в терминал" }).evaluate(
    (field, { key, letter, code, alt, meta, shift, clip, clipText }) => {
      const event = new KeyboardEvent("keydown", {
        key: shift ? key.toUpperCase() : key,
        code: `Key${letter}`,
        ctrlKey: !alt && !meta,
        altKey: Boolean(alt),
        metaKey: Boolean(meta),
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
const recorded = (page: Page, what: "copies" | "commands" | "sizes") =>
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

test("on macOS an agent gets the same paste and key as before", async ({
  page,
}) => {
  await open(page, role, { mac: true });
  const key = { key: "v", letter: "V", code: true };
  // Cmd+V with a picture has always been an empty paste.
  await press(page, { ...key, meta: true, clip: "picture" });
  let sent = "\x1b[200~\x1b[201~";
  await expect.poll(() => input(page)).toBe(sent);
  await press(page, { ...key, meta: true, clip: "text" });
  sent += onePaste;
  await expect.poll(() => input(page)).toBe(sent);
  await press(page, { ...key, clip: "text" });
  sent += pasteKey;
  await expect.poll(() => input(page)).toBe(sent);
});

/** OSC 52 as a program writes it, for the clipboard. */
const osc52 = (text: string) =>
  `\x1b]52;c;${Buffer.from(text).toString("base64")}\x07`;
const output = (page: Page, text: string) =>
  page.evaluate(
    (value) =>
      (
        window as unknown as { ADE_KEYS_FIXTURE: Fixture }
      ).ADE_KEYS_FIXTURE.output(value),
    text,
  );
const owner = (page: Page, owns: boolean) =>
  page.evaluate(
    (value) =>
      (
        window as unknown as { ADE_KEYS_FIXTURE: Fixture }
      ).ADE_KEYS_FIXTURE.owner(value),
    owns,
  );
/** Output is drawn in order, so the mark shows that what came before is read. */
async function outputRead(page: Page, text: string, mark: string) {
  await output(page, `${text}${mark}\r\n`);
  await expect(page.locator(".xterm-rows")).toContainText(mark);
}
const notice = (page: Page) => page.locator(".terminal-copy");
const openedOutside = (page: Page) =>
  page.evaluate(
    () =>
      (window as unknown as { ADE_KEYS_FIXTURE: Fixture }).ADE_KEYS_FIXTURE
        .opened,
  );

test("a program copies, and never reads the clipboard", async ({ page }) => {
  await open(page, role);
  await outputRead(page, osc52("из программы"), "mark-1");
  await expect.poll(() => recorded(page, "copies")).toEqual(["из программы"]);
  await expect(notice(page)).toHaveCount(0);
  await outputRead(page, "\x1b]52;c;?\x07\x1b]52;;?\x1b\\", "mark-2");
  // No answer went out: the next key is the first byte the program gets.
  await page.keyboard.press("x");
  await expect.poll(() => input(page)).toBe("x");
  expect(await recorded(page, "commands")).toEqual([]);
  expect(await recorded(page, "copies")).toEqual(["из программы"]);
});

test("an old copy in a snapshot or a replay stays old", async ({ page }) => {
  await open(page, role, { snapshot: osc52("из снимка") });
  await outputRead(page, "", "mark-1");
  expect(await recorded(page, "copies")).toEqual([]);

  await page.getByRole("button", { name: "Отключить", exact: true }).click();
  await output(page, `${osc52("пока нас не было")}mark-2\r\n`);
  await page.getByRole("button", { name: "Подключить", exact: true }).click();
  await expect(page.locator(".xterm-rows")).toContainText("mark-2");
  expect(await recorded(page, "copies")).toEqual([]);

  await outputRead(page, osc52("сейчас"), "mark-3");
  await expect.poll(() => recorded(page, "copies")).toEqual(["сейчас"]);
});

test("only the device in use takes the copy", async ({ page }) => {
  // The clipboard is free, so any attempt to write it would be recorded.
  await open(page, role);
  await owner(page, false);
  await outputRead(page, osc52("другому"), "mark-1");
  await outputRead(page, osc52("a".repeat(1_100_000)), "mark-2");
  expect(await recorded(page, "copies")).toEqual([]);
  await expect(notice(page)).toHaveCount(0);
  await owner(page, true);
  await outputRead(page, osc52("этому"), "mark-3");
  await expect.poll(() => recorded(page, "copies")).toEqual(["этому"]);
});

test("the device in use gets the offer once it owns the terminal", async ({
  page,
}) => {
  await open(page, role, { clipboard: "press" });
  await owner(page, false);
  await outputRead(page, osc52("другому"), "mark-1");
  await expect(notice(page)).toHaveCount(0);
  await owner(page, true);
  await outputRead(page, osc52("этому"), "mark-2");
  await notice(page).getByRole("button", { name: "Копировать" }).click();
  await expect.poll(() => recorded(page, "copies")).toEqual(["этому"]);
});

for (const clipboard of ["press", "none"] as const)
  test(`a copy waits for a press (clipboard: ${clipboard})`, async ({
    page,
  }) => {
    await open(page, role, { clipboard });
    await output(page, osc52("первый"));
    await expect(notice(page)).toBeVisible();
    await outputRead(page, osc52("второй\nс новой строки"), "mark-1");
    expect(await recorded(page, "copies")).toEqual([]);
    await notice(page).getByRole("button", { name: "Копировать" }).click();
    // The notice says so for a moment; the keys already go to the terminal.
    await expect(notice(page).getByRole("status")).toHaveText("Скопировано");
    await expect(notice(page).getByRole("button")).toHaveCount(0);
    await expect(
      page.getByRole("textbox", { name: "Ввод в терминал" }),
    ).toBeFocused();
    expect(await recorded(page, "copies")).toEqual(["второй\nс новой строки"]);
    await expect(notice(page)).toHaveCount(0);
    expect(await input(page)).toBe("");
  });

test("a newer copy replaces the word that the last one is copied", async ({
  page,
}) => {
  await open(page, role, { clipboard: "press" });
  const copy = notice(page).getByRole("button", { name: "Копировать" });
  await output(page, osc52("первый"));
  await copy.click();
  await expect(notice(page)).toHaveText("Скопировано");
  await output(page, osc52("второй"));
  await expect(copy).toBeVisible();
  // The first copy's word would have closed by now; the offer stays.
  await page.waitForTimeout(2_500);
  await copy.click();
  await expect
    .poll(() => recorded(page, "copies"))
    .toEqual(["первый", "второй"]);
});

test("a copy that the browser refuses says so and can be tried again", async ({
  page,
}) => {
  await open(page, role, { clipboard: "never" });
  await output(page, osc52("текст"));
  const copy = notice(page).getByRole("button", { name: "Копировать" });
  await copy.click();
  await expect(notice(page).getByRole("status")).toHaveText(
    /^Не удалось скопировать/,
  );
  await expect(copy).toBeVisible();
  expect(await recorded(page, "copies")).toEqual([]);
});

test("too large a copy is refused in words", async ({ page }) => {
  await open(page, role);
  await outputRead(page, osc52("a".repeat(1_100_000)), "mark-1");
  await expect(notice(page)).toContainText("больше 1 МБ");
  await expect(
    notice(page).getByRole("button", { name: "Копировать" }),
  ).toHaveCount(0);
  expect(await recorded(page, "copies")).toEqual([]);
  await notice(page).getByRole("button", { name: "Закрыть" }).click();
  await expect(notice(page)).toHaveCount(0);
});

// A long notice must not cover the scrollbar: at 800 px it is as wide as the
// terminal, at 1024 px it ends before the scrollbar.
for (const width of [390, 800, 1024, 1200, 1440])
  for (const locale of ["ru", "en"] as const)
    test(`the copy offer at ${width}px in ${locale}`, async ({
      page,
    }, info) => {
      await open(page, role, { width, locale, clipboard: "press" });
      const box = notice(page);
      const screen = page.locator(".project-terminals .terminal-screen");
      const grid = async () => ({
        ...(await screen.evaluate((element: HTMLElement) => ({
          height: element.getBoundingClientRect().height,
          cols: element.dataset.cols,
          rows: element.dataset.rows,
        }))),
        // A change the view only asks for counts as well.
        asked: await recorded(page, "sizes"),
      });
      /** The grid once two readings, some frames apart, agree. */
      const settled = async () => {
        let last = "";
        await expect
          .poll(
            async () => {
              const previous = last;
              last = JSON.stringify(await grid());
              return last === previous;
            },
            { intervals: [300] },
          )
          .toBe(true);
        return JSON.parse(last) as unknown;
      };
      await expect
        .poll(async () => (await recorded(page, "sizes")).length)
        .toBeGreaterThan(0);
      // Enough lines for a scrollbar, which shows while the pointer is over.
      await outputRead(page, "line\r\n".repeat(200), "mark-1");
      const before = await settled();
      await output(page, osc52("text"));
      for (const kind of ["offer", "too-large"]) {
        if (kind === "too-large")
          await output(page, osc52("a".repeat(1_100_000)));
        await expect(box.getByRole("button")).toHaveCount(
          kind === "offer" ? 2 : 1,
        );
        const tops = await box
          .getByRole("button")
          .evaluateAll((buttons) =>
            buttons.map((button) => button.getBoundingClientRect().top),
          );
        expect(new Set(tops).size, "one row of buttons").toBe(1);
        await box.scrollIntoViewIfNeeded();
        await expect(box).toBeInViewport({ ratio: 0.95 });
        // It lies over the screen, so the program's grid does not change.
        expect(await settled()).toEqual(before);
        // xterm shows its scrollbar while the pointer is over the rows, which
        // end above the frame's bottom by the part of a row that does not fit.
        // The row right under the notice needs no scroll of the page either.
        const rows = screen.locator(".xterm-screen");
        const over = (await box.boundingBox())!;
        const { y } = (await rows.boundingBox())!;
        await rows.hover({
          position: { x: 24, y: over.y + over.height - y + 9 },
        });
        const scrollbar = screen.locator(".xterm-scrollbar.xterm-vertical");
        await expect(scrollbar).toHaveClass(/\bvisible\b/);
        // The Russian notice reaches the scrollbar at every width but 1024 px;
        // the English one is too short for that at 1440 px.
        if (locale === "ru") {
          const track = (await scrollbar.boundingBox())!;
          const end = over.x + over.width;
          if (width === 1024) expect(end).toBeLessThan(track.x);
          else expect(end).toBeGreaterThan(track.x + track.width);
        }
        // The scrollbar runs under the notice's right end, not over it.
        expect(
          await box.evaluate((element) => {
            const { right, top, height } = element.getBoundingClientRect();
            return Array.from({ length: 24 }, (_, step) => right - 2 - step)
              .map((x) => document.elementFromPoint(x, top + height / 2))
              .filter((hit) => !element.contains(hit))
              .map((hit) => hit?.className);
          }),
        ).toEqual([]);
        expect(
          await box.evaluate((element) =>
            [element, ...element.querySelectorAll("p, button")]
              .filter((part) => {
                const outer = element.getBoundingClientRect();
                const inner = part.getBoundingClientRect();
                return (
                  part.scrollWidth > part.clientWidth ||
                  // Line heights are fractions; both sides are rounded.
                  part.scrollHeight > part.clientHeight + 1 ||
                  inner.top < outer.top - 1 ||
                  inner.bottom > outer.bottom + 1
                );
              })
              .map((part) => part.textContent),
          ),
        ).toEqual([]);
        await expectColumns(page);
        await shot(page, {
          path: info.outputPath(`copy-${kind}-${width}-${locale}.png`),
        });
      }
    });

// ADE-461: xterm takes the touch from the browser, and each engine has its own
// way from a touch to the mouse and the focus, so these cases run in both.
test.describe("a finger on a phone", () => {
  test.use({ hasTouch: true, isMobile: true });

  const grid = (page: Page) => page.locator(".project-terminals .xterm-screen");
  const drawn = (page: Page, text: string) =>
    page.locator(".xterm-rows > div").filter({ hasText: text });

  async function openPhone(page: Page, terminal: Common_Terminal) {
    await open(page, terminal, { width: 390 });
    await expect
      .poll(async () => (await recorded(page, "sizes")).length)
      .toBeGreaterThan(0);
    await grid(page).scrollIntoViewIfNeeded();
  }

  /** One finger in the middle of the rows' width. */
  async function finger(page: Page) {
    const box = (await grid(page).boundingBox())!;
    const x = box.x + box.width / 2;
    // WebKit offers no real drag to a test, so it gets the events alone.
    const cdp =
      page.context().browser()?.browserType().name() === "chromium"
        ? await page.context().newCDPSession(page)
        : undefined;
    const touch = async (type: "Start" | "Move" | "End", y: number) => {
      if (cdp)
        return cdp.send("Input.dispatchTouchEvent", {
          type: `touch${type}`,
          touchPoints: type === "End" ? [] : [{ x, y }],
        });
      const point = [{ identifier: 1, clientX: x, clientY: y }];
      const held = type === "End" ? [] : point;
      return grid(page).dispatchEvent(`touch${type.toLowerCase()}`, {
        touches: held,
        targetTouches: held,
        changedTouches: point,
      });
    };
    return { box, touch };
  }

  /** The number of the topmost line on the screen, of the numbered ones. */
  const top = async (page: Page) =>
    Number(
      (await page.locator(".xterm-rows > div").first().textContent())?.match(
        /^line (\d+)/,
      )?.[1],
    );
  const numbered = (count: number) =>
    Array.from({ length: count }, (_, at) => `line ${at + 1}\r\n`).join("");

  /** A finger goes over so many rows, down or up, and rests before it lifts. */
  async function drag(page: Page, rows: number) {
    const { box, touch } = await finger(page);
    const row =
      box.height /
      Number(await page.locator(".terminal-screen").getAttribute("data-rows"));
    const way = Math.sign(rows);
    const from = box.y + box.height / 2 - (rows * row) / 2;
    const end = from + rows * row;
    const path = [
      ...Array.from(
        { length: 11 },
        (_, step) => from + (rows * row * step) / 10,
      ),
      ...[1, 2, 3, 4].map((step) => end + way * step),
    ];
    for (const [step, y] of path.entries()) {
      await touch(step ? "Move" : "Start", y);
      // Slow at the end: a quick lift would let the rows run on.
      if (step > 10) await page.waitForTimeout(30);
    }
    await touch("End", path.at(-1)!);
  }

  /** What the program got, each sequence without its ESC. */
  const sequences = async (page: Page) =>
    (await input(page)).split("\x1b").slice(1);

  test("drags the history of a terminal", async ({ page }) => {
    await openPhone(page, shell);
    await outputRead(page, numbered(200), "mark-1");
    const newest = await top(page);
    expect(newest).toBeGreaterThan(100);
    await drag(page, 10);
    await expect.poll(() => top(page)).toBe(newest - 10);
    await drag(page, -4);
    await expect.poll(() => top(page)).toBe(newest - 6);
    expect(await input(page)).toBe("");
  });

  test("stops rows that run on, which is no tap", async ({ page }) => {
    await page.clock.install();
    await openPhone(page, shell);
    await outputRead(page, numbered(400), "mark-1");
    await page.evaluate(() =>
      (document.activeElement as HTMLElement | null)?.blur(),
    );
    const field = page.locator(".xterm-helper-textarea");
    await expect(field).not.toBeFocused();
    const newest = await top(page);
    // The page's time stands still between the steps, so that the flick has one
    // speed on any machine and the finger comes back while the rows run.
    await page.clock.pauseAt(Date.now() + 1000);
    const { box, touch } = await finger(page);
    const from = box.y + box.height / 4;
    await touch("Start", from);
    for (const step of [1, 2, 3]) {
      await page.clock.runFor(10);
      await touch("Move", from + step * 40);
    }
    await touch("End", from + 120);
    await page.clock.runFor(100);
    const running = await top(page);
    expect(running).toBeLessThan(newest - 10);

    const tap = () =>
      page.touchscreen.tap(box.x + box.width / 2, box.y + box.height / 2);
    await tap();
    await page.clock.runFor(1000);
    // Left alone they would go some sixty rows further.
    expect(await top(page)).toBeGreaterThan(running - 10);
    await expect(field).not.toBeFocused();
    await tap();
    await expect(field).toBeFocused();
  });

  test("turns the wheel of a program on the whole screen", async ({ page }) => {
    await openPhone(page, role);
    const kinds = async () =>
      (await sequences(page)).map((text) => text.replace(/;\d+;\d+M$/, ""));
    await outputRead(page, "\x1b[?1049h\x1b[H\x1b[?1000h\x1b[?1006h", "mark-1");
    await drag(page, 3);
    const older = ["[<64", "[<64", "[<64"];
    await expect.poll(kinds).toEqual(older);
    await drag(page, -2);
    const newer = ["[<65", "[<65"];
    await expect.poll(kinds).toEqual([...older, ...newer]);
    // One that leaves the mouse alone gets the arrow keys instead.
    await outputRead(page, "\x1b[?1000l", "mark-2");
    await drag(page, 2);
    await expect.poll(kinds).toEqual([...older, ...newer, "[A", "[A"]);
  });

  test("taps for the keyboard, on a link and in an agent", async ({ page }) => {
    await openPhone(page, role);
    const guide =
      "\x1b]8;;https://destination.example/guide\x07Guide\x1b]8;;\x07\r\n";
    await outputRead(page, guide, "mark-1");
    const tap = async (text: string) => {
      const box = (await drawn(page, text).boundingBox())!;
      await page.touchscreen.tap(box.x + 12, box.y + box.height / 2);
    };

    // A phone opens its keyboard only for a focus within the touch itself.
    await page.evaluate(() => {
      (document.activeElement as HTMLElement | null)?.blur();
      document.addEventListener("touchend", () => {
        document.documentElement.dataset.touched =
          document.activeElement?.className;
      });
    });
    await tap("mark-1");
    await expect(page.locator("html")).toHaveAttribute(
      "data-touched",
      "xterm-helper-textarea",
    );
    await expect(page.locator(".xterm-helper-textarea")).toBeFocused();

    const menu = page.locator(".link-menu");
    await tap("Guide");
    await expect(menu).toContainText("https://destination.example/guide");
    // The row above: the menu lies over the ones below.
    await tap("ready");
    await expect(menu).toHaveCount(0);

    expect(await input(page)).toBe("");
    await outputRead(page, "\x1b[?1000h\x1b[?1006h", "mark-2");
    const row = await page
      .locator(".xterm-rows > div")
      .evaluateAll(
        (all) =>
          all.findIndex((one) => one.textContent?.includes("mark-2")) + 1,
      );
    await tap("mark-2");
    // One press and one release, where the finger was.
    await expect
      .poll(() => sequences(page))
      .toEqual([`[<0;2;${row}M`, `[<0;2;${row}m`]);
  });

  test("takes a tap on an address from an agent", async ({
    page,
    browserName,
  }) => {
    test.skip(
      browserName !== "chromium",
      "decided on the touch, before an engine makes anything of it",
    );
    await openPhone(page, role);
    await outputRead(
      page,
      "\x1b[?1000h\x1b[?1006hsrc/app.ts:42\r\nhttps://example.org/start\r\n",
      "mark-1",
    );
    const menu = page.locator(".link-menu");
    const tap = async (text: string) => {
      const box = (await drawn(page, text).boundingBox())!;
      await page.touchscreen.tap(box.x + 12, box.y + box.height / 2);
    };
    // A path opens nothing on a phone, so that tap stays the agent's.
    await tap("src/app.ts");
    await expect.poll(async () => (await sequences(page)).length).toBe(2);
    await expect(menu).toHaveCount(0);
    await tap("example.org");
    await expect(menu).toContainText("https://example.org/start");
    expect((await sequences(page)).length).toBe(2);
  });
});

const address = "https://example.org/start";

function addressRow(page: Page, text = address) {
  return page.locator(".xterm-rows > div").filter({ hasText: text });
}

async function addressCell(row: Locator, column: number) {
  return row.evaluate((element, column) => {
    const box = element.getBoundingClientRect();
    const cols = Number(
      element.closest("[data-cols]")?.getAttribute("data-cols"),
    );
    return {
      x: box.left + ((column - 0.5) * box.width) / cols,
      y: box.top + box.height / 2,
      row: Array.from(element.parentElement!.children).indexOf(element) + 1,
    };
  }, column);
}

test("ADE-1210 a plain address click opens once under mouse capture", async ({
  page,
  browserName,
}) => {
  test.skip(browserName !== "chromium", "the drag cases cover both engines");
  await open(page, codexRole, { files: {} });
  await outputRead(page, `\x1b[?1002h\x1b[?1006h${address}\r\n`, "ade-link");
  const at = await addressCell(addressRow(page), 2);
  const opened = [["open_output_url", { target: address }]];

  await page.mouse.move(at.x, at.y);
  await page.mouse.down();
  expect(await openedOutside(page)).toEqual([]);
  await page.mouse.up();
  await expect.poll(() => openedOutside(page)).toEqual(opened);
  await expect(page.locator(".link-menu")).toHaveCount(0);

  // Input after the click acknowledges preceding writes on the same connection.
  await page.keyboard.press("x");
  await expect.poll(() => input(page)).toBe("x");
  expect(await openedOutside(page)).toEqual(opened);
});

for (const mode of ["", "1002", "1003"]) {
  const capture = mode
    ? `with mouse capture${mode === "1003" ? " (1003h)" : ""}`
    : "without mouse capture";
  test(`ADE-1210 a 2 px address click opens once ${capture}`, async ({
    page,
    browserName,
  }) => {
    test.skip(browserName !== "chromium", "the drag cases cover both engines");
    await open(page, codexRole, { files: {} });
    await outputRead(
      page,
      `${mode ? `\x1b[?${mode}h\x1b[?1006h` : ""}${address}\r\n`,
      "ade-slop",
    );
    const at = await addressCell(addressRow(page), 2);
    const opened = [["open_output_url", { target: address }]];

    // Cross the midpoint of a cell, where xterm rounds the selection column.
    await page.mouse.move(at.x - 1, at.y);
    // Any-event tracking reports the initial hover before the press.
    const hover = mode === "1003" ? `\x1b[<35;2;${at.row}M` : "";
    await expect.poll(() => input(page)).toBe(hover);
    await page.mouse.down();
    await page.mouse.move(at.x + 1, at.y);
    expect(await openedOutside(page)).toEqual([]);
    await page.mouse.up();
    await expect.poll(() => openedOutside(page)).toEqual(opened);
    await expect(page.locator(".link-menu")).toHaveCount(0);
    await expect(page.locator(".xterm-selection > div")).toHaveCount(0);

    await page.keyboard.press("x");
    await expect.poll(() => input(page)).toBe(`${hover}x`);
    expect(await openedOutside(page)).toEqual(opened);
  });
}

test("ADE-1210 a plain path click reaches the program under mouse capture", async ({
  page,
  browserName,
}) => {
  test.skip(browserName !== "chromium", "the drag cases cover both engines");
  await open(page, codexRole, { files: {} });
  const path = "src/app.ts:42";
  await outputRead(page, `\x1b[?1002h\x1b[?1006h${path}\r\n`, "ade-path");
  const at = await addressCell(addressRow(page, path), 2);
  await page.mouse.click(at.x, at.y);
  await page.keyboard.press("x");
  await expect
    .poll(() => input(page))
    .toBe(`\x1b[<0;2;${at.row}M\x1b[<0;2;${at.row}mx`);
  await expect(page.locator(".link-menu")).toHaveCount(0);
  expect(await openedOutside(page)).toEqual([]);
});

for (const captured of [false, true]) {
  test(`ADE-1210 dragging an address ${captured ? "reports the original press, move and release" : "selects terminal text"}`, async ({
    page,
  }) => {
    await open(page, role, { files: {} });
    await outputRead(
      page,
      `${captured ? "\x1b[?1002h\x1b[?1006h" : ""}${address}\r\n`,
      "ade-drag",
    );
    const row = addressRow(page);
    const start = await addressCell(row, 2);
    const end = await addressCell(row, 12);

    await page.mouse.move(start.x, start.y);
    await page.mouse.down();
    await page.mouse.move(end.x, end.y);
    await page.mouse.up();

    if (captured) {
      await page.keyboard.press("x");
      await expect
        .poll(() => input(page))
        .toBe(
          `\x1b[<0;2;${start.row}M\x1b[<32;12;${start.row}M\x1b[<0;12;${start.row}mx`,
        );
    } else {
      await expect(page.locator(".xterm-selection > div")).not.toHaveCount(0);
      expect(await input(page)).toBe("");
    }
    await expect(page.locator(".link-menu")).toHaveCount(0);
    expect(await openedOutside(page)).toEqual([]);
  });
}

for (const captured of [false, true]) {
  test(`ADE-1210 address modifiers and menus ${captured ? "with" : "without"} mouse capture`, async ({
    page,
    browserName,
  }) => {
    test.skip(browserName !== "chromium", "the drag cases cover both engines");
    await open(page, role, { files: {} });
    await outputRead(
      page,
      [
        `${captured ? "\x1b[?1002h\x1b[?1006h" : ""}${address}`,
        "\x1b]8;;https://destination.example/guide\x07Guide\x1b]8;;\x07",
        "",
      ].join("\r\n"),
      "ade-actions",
    );
    const at = await addressCell(addressRow(page), 2);
    const guide = await addressCell(addressRow(page, "Guide"), 2);
    const menu = page.locator(".link-menu");
    const opened = [["open_output_url", { target: address }]];

    await page.mouse.move(at.x, at.y);
    await expect(
      page.locator(".project-terminals .xterm-screen"),
    ).toHaveAttribute(
      "title",
      `Щелчок: открыть в браузере. ${captured ? "Shift" : "Ctrl+Shift"}+щелчок: другие действия`,
    );
    await page.keyboard.down("Control");
    await page.mouse.click(at.x, at.y);
    await page.keyboard.up("Control");
    await expect.poll(() => openedOutside(page)).toEqual(opened);
    await expect(menu).toHaveCount(0);

    await page.mouse.click(guide.x, guide.y);
    await expect(menu.locator(".link-menu-target")).toHaveText(
      "https://destination.example/guide",
    );
    expect(await openedOutside(page)).toEqual(opened);
    if (captured) {
      await menu.getByRole("button", { name: "Открыть в браузере" }).click();
      opened.push([
        "open_output_url",
        { target: "https://destination.example/guide" },
      ]);
      await expect.poll(() => openedOutside(page)).toEqual(opened);
    } else {
      await page.keyboard.press("Escape");
    }
    await expect(menu).toHaveCount(0);

    if (captured) {
      await page.keyboard.down("Shift");
      await page.mouse.click(at.x, at.y);
      await page.keyboard.up("Shift");
    } else {
      const anchor = await addressCell(addressRow(page, "ade-actions"), 2);
      await page.mouse.click(anchor.x, anchor.y);
      await page.keyboard.down("Shift");
      await page.mouse.click(at.x, at.y);
      await page.keyboard.up("Shift");
      await expect(page.locator(".xterm-selection > div")).not.toHaveCount(0);
      await expect(menu).toHaveCount(0);
      await page.keyboard.down("Control");
      await page.keyboard.down("Shift");
      await page.mouse.click(at.x, at.y);
      await page.keyboard.up("Shift");
      await page.keyboard.up("Control");
    }
    await expect(menu.locator(".link-menu-target")).toHaveText(address);
    await page.keyboard.press("Escape");
    if (captured) await page.mouse.click(at.x, at.y, { button: "right" });
    await page.keyboard.press("x");
    await expect
      .poll(() => input(page))
      .toBe(captured ? `\x1b[<2;2;${at.row}M\x1b[<2;2;${at.row}mx` : "x");
    await expect(menu).toHaveCount(0);
    expect(await openedOutside(page)).toEqual(opened);
  });
}

test("ADE-1210 an address at a hard break asks before opening", async ({
  page,
  browserName,
}) => {
  test.skip(browserName !== "chromium", "the same address in either engine");
  await open(page, role, { files: {} });
  const field = page.locator(".project-terminals .terminal-screen");
  await expect
    .poll(async () => (await recorded(page, "sizes")).length)
    .toBeGreaterThan(0);
  const cols = Number(await field.getAttribute("data-cols"));
  const prefix = address.padEnd(cols, "a");
  await outputRead(page, `${prefix}\r\n  continuation\r\n`, "ade-break");
  const at = await addressCell(addressRow(page, prefix), 2);
  await page.mouse.click(at.x, at.y);
  await expect(page.locator(".link-menu-target")).toHaveText(prefix);
  expect(await openedOutside(page)).toEqual([]);
});

test("ADE-1210 hard-break address menus allow trailing words and stripped punctuation", async ({
  page,
  browserName,
}) => {
  test.skip(browserName !== "chromium", "the same address in either engine");
  await open(page, role, { files: {} });
  const field = page.locator(".project-terminals .terminal-screen");
  await expect
    .poll(async () => (await recorded(page, "sizes")).length)
    .toBeGreaterThan(0);
  const cols = Number(await field.getAttribute("data-cols"));
  const prefix = address.padEnd(cols, "a");
  const domain = "https://break-example";
  await outputRead(
    page,
    `${prefix}\r\n  g/path and more words\r\n${domain.padStart(cols - 1)}.\r\n  com/x\r\n`,
    "ade-break-suffix",
  );
  for (const [target, printed, column] of [
    [prefix, prefix, 2],
    [domain, domain + ".", cols - domain.length + 1],
  ] as const) {
    const at = await addressCell(addressRow(page, printed), column);
    await page.mouse.click(at.x, at.y);
    await expect(page.locator(".link-menu-target")).toHaveText(target);
    expect(await openedOutside(page)).toEqual([]);
    await page.keyboard.press("Escape");
  }
});

// ADE-460. xterm has no engine's own way from a press to a link, so one engine.
test("a press on a link is ADE's or the program's, never both", async ({
  page,
  browserName,
}) => {
  test.skip(browserName !== "chromium", "the same way in either engine");
  await page.addInitScript(() => {
    Object.assign(window, {
      __ADE_DESKTOP__: { locale: "ru-RU", editorSupported: true },
    });
    localStorage.setItem(
      "ade.desktop.editor.v1",
      JSON.stringify({ id: "code" }),
    );
  });
  const file = "/home/user/project/demo/src/app.ts";
  const deep = "docs/reports/annual/notes.md";
  const deepFile = `/home/user/project/demo/${deep}`;
  await open(page, role, {
    files: { "src/app.ts": file, [deep]: deepFile },
  });
  await expect
    .poll(async () => (await recorded(page, "sizes")).length)
    .toBeGreaterThan(0);
  const field = page.locator(".project-terminals .terminal-screen");
  await field.scrollIntoViewIfNeeded();
  // Longer than a row, so it goes over a wrap.
  const long = `https://example.org/${"long".repeat(
    Number(await field.getAttribute("data-cols")) / 4,
  )}`;
  await outputRead(
    page,
    [
      "https://example.org/start.",
      long,
      "src/app.ts:42:7: error",
      "src/gone.ts:3",
      "\x1b]8;;vscode://settings/x\x07Guide\x1b]8;;\x07",
      "",
    ].join("\r\n"),
    "mark-1",
  );
  const rows = page.locator(".xterm-rows > div");
  const menu = page.locator(".link-menu");
  const choices = menu.getByRole("button");
  async function press(row: Locator, key?: "Shift" | "Control") {
    const box = (await row.boundingBox())!;
    if (key) await page.keyboard.down(key);
    await page.mouse.move(box.x + 12, box.y + box.height / 2, { steps: 4 });
    await page.mouse.down();
    await page.mouse.up();
    if (key) await page.keyboard.up(key);
  }
  const start = rows.filter({ hasText: "example.org/start" });

  await press(start);
  const opened: Fixture["opened"] = [
    ["open_output_url", { target: "https://example.org/start" }],
  ];
  await expect.poll(() => openedOutside(page)).toEqual(opened);
  await expect(menu).toHaveCount(0);

  // The second row of the wrapped address stands for all of it.
  await press(rows.filter({ hasText: "longlong" }).nth(1));
  opened.push(["open_output_url", { target: long }]);
  await expect.poll(() => openedOutside(page)).toEqual(opened);
  await expect(menu).toHaveCount(0);

  await press(rows.filter({ hasText: "src/app.ts" }), "Control");
  opened.push([
    "open_file",
    { id: "code", file, place: { line: 42, column: 7 } },
  ]);
  await expect.poll(() => openedOutside(page)).toEqual(opened);
  await expect(menu).toHaveCount(0);

  // What does not open at once says why in the menu.
  await press(rows.filter({ hasText: "src/gone.ts" }), "Control");
  await expect(menu).toContainText("Файла нет в папках проекта");
  await expect(choices).toHaveText(["Копировать путь"]);
  // The menu lies over the next row.
  await page.keyboard.press("Escape");
  await expect(menu).toHaveCount(0);
  await press(rows.filter({ hasText: "Guide" }), "Control");
  await expect(menu).toContainText("vscode://settings/x");
  await expect(choices).toHaveText(["Копировать ссылку"]);
  await page.keyboard.press("Escape");
  expect(await input(page)).toBe("");

  // ADE-697: the program broke a path at the last column and indented the rest.
  // Either row lights up the whole path and opens it.
  const cols = Number(await field.getAttribute("data-cols"));
  const [head, tail] = [deep.slice(0, 12), deep.slice(12)];
  await outputRead(
    page,
    `${"Saved in".padEnd(cols - head.length)}${head}\r\n  ${tail}\r\n`,
    "mark-broken",
  );
  const lit = () =>
    rows.locator("span").evaluateAll((cells) =>
      cells
        .filter((cell) => cell.style.textDecoration === "underline")
        .map((cell) => cell.textContent.trim())
        .join(""),
    );
  for (const piece of [head, tail]) {
    const row = rows.filter({ hasText: piece });
    const box = (await row.getByText(piece).boundingBox())!;
    await page.mouse.move(box.x + box.width - 12, box.y + box.height / 2);
    await expect.poll(lit).toBe(deep);
    await page.mouse.down();
    await page.mouse.up();
    await expect(menu.locator(".link-menu-target")).toHaveText(deep);
    await choices.filter({ hasText: "Открыть в IDE" }).click();
    opened.push(["open_file", { id: "code", file: deepFile }]);
    await expect.poll(() => openedOutside(page)).toEqual(opened);
    await expect(menu).toHaveCount(0);
  }

  // Now the program takes the mouse.
  await outputRead(page, "\x1b[?1000h\x1b[?1006h", "mark-2");
  const heard = async () => (await input(page)).split("\x1b").length - 1;
  await press(start);
  opened.push(["open_output_url", { target: "https://example.org/start" }]);
  await expect.poll(() => openedOutside(page)).toEqual(opened);
  expect(await heard()).toBe(0);
  await expect(menu).toHaveCount(0);
  await press(start, "Shift");
  await expect(menu).toContainText("https://example.org/start");
  expect(await heard()).toBe(0);
  expect(await openedOutside(page)).toEqual(opened);
});

test("a new theme tells the program nothing, asked or not", async ({
  page,
  browserName,
}) => {
  test.skip(
    browserName !== "chromium",
    "an option of xterm, in no engine's way",
  );
  await open(page, role);
  await outputRead(page, "\x1b[?2031h", "mark-1");
  const colour = () =>
    page
      .locator(".xterm-rows")
      .evaluate((element) => getComputedStyle(element).color);
  const dark = await colour();
  await page.emulateMedia({ colorScheme: "light" });
  await expect.poll(colour).not.toBe(dark);
  // The next key is the first thing the program gets.
  await page.keyboard.press("x");
  await expect.poll(() => input(page)).toBe("x");
});

test("a closed view gives its graphics context back", async ({
  page,
  browserName,
}) => {
  test.skip(browserName !== "chromium", "xterm gives it back in either engine");
  await open(page, shell);
  await page.addInitScript(() => {
    delete window.ADE_RENDERER;
  });
  await page.reload();
  const screen = page.locator(".project-terminals .terminal-screen");
  await expect(screen).toHaveAttribute("data-renderer", "webgl");
  const context = await screen
    .locator('.xterm-screen canvas:not([class$="-layer"])')
    .evaluateHandle((canvas: HTMLCanvasElement) => canvas.getContext("webgl2"));
  const lost = () => context.evaluate((gl) => gl?.isContextLost());
  expect(await lost()).toBe(false);
  await page.getByRole("tab", { name: "Обзор", exact: true }).click();
  await expect(screen).toHaveCount(0);
  await expect.poll(lost).toBe(true);
});

test("Ctrl with plus and 0 is the size of the text, not the program's", async ({
  page,
  browserName,
}) => {
  test.skip(
    browserName !== "chromium",
    "the keys themselves are in look.test.ts",
  );
  await open(page, role);
  const screen = page.locator(".project-terminals .terminal-screen");
  const columns = async () => Number(await screen.getAttribute("data-cols"));
  await expect(screen).toHaveAttribute("data-attachment", "attached");
  // The program has the size that the view shows: the first fit is over.
  await expect
    .poll(async () =>
      (await recorded(page, "sizes")).at(-1)?.startsWith(`${await columns()}x`),
    )
    .toBe(true);
  const usual = await columns();
  await page.locator(".xterm-helper-textarea").focus();
  await page.keyboard.press("Control+Equal");
  await expect(page.locator(".terminal-size-note")).toHaveText(
    "Текст 115\u00a0%",
  );
  // A column of nine pixels in place of eight, and the program is told.
  await expect.poll(columns).toBeLessThan(usual * 0.92);
  await expect.poll(columns).toBeGreaterThan(usual * 0.85);
  const larger = await columns();
  await page.reload();
  await expect.poll(columns).toBe(larger);
  await page.locator(".xterm-helper-textarea").focus();
  await page.keyboard.press("Control+Digit0");
  await expect.poll(columns).toBe(usual);
  expect(await input(page)).toBe("");
});
