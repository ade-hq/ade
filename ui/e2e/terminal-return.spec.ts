// ADE-462: a terminal somebody left and came back to. The page draws the
// snapshot that the core's own case holds to its bytes
// (crates/ade-core/src/pty/screen.rs), so the two cannot part.
import { readFileSync } from "node:fs";
import { expect, test } from "@playwright/test";
import type { Result } from "../src/ipc/wire";
import type {
  Common_Size,
  Common_Terminal,
  Events_stream_resized,
  Events_stream_snapshot,
} from "../src/ipc/wire.generated";
import { addCoreBridge, shot, type FixtureBuild } from "./support/core-build";
import {
  accounts,
  epoch,
  teamProject,
  terminals,
} from "./support/control-core";

const returned = JSON.parse(
  readFileSync(
    new URL(
      "../../crates/ade-core/tests/fixtures/terminal/returned-history.before.json",
      import.meta.url,
    ),
    "utf8",
  ),
) as {
  size: { cols: number; rows: number };
  output: string;
  snapshot: string;
};

const shell: Common_Terminal = {
  ...terminals[0]!,
  project_id: teamProject.id,
  shell: { program: "/bin/bash", args: [] },
  title: "bash",
  title_user: null,
  title_program: null,
  size: returned.size,
  accounts: undefined,
  agent: undefined,
};

type Setup = FixtureBuild & {
  project: typeof teamProject;
  terminal: Common_Terminal;
  accounts: typeof accounts;
  epoch: string;
  output: string;
  snapshot: string;
  /** The first visit too gets the snapshot. */
  returned?: boolean;
};

/**
 * A core with one shell, whose size another device sets. The first visit
 * watches the program print; every later one gets the snapshot.
 */
function bridge(setup: Setup) {
  const callbacks = new Map<number, (message: unknown) => void>();
  let channel: ((message: unknown) => void) | undefined;
  let index = 0;
  let stream = 0;
  const encoder = new TextEncoder();
  const decoder = new TextDecoder();
  const output = encoder.encode(setup.output);
  const post = (type: 0 | 1, bytes: Uint8Array) => {
    const message = new Uint8Array(1 + bytes.length);
    message[0] = type;
    message.set(bytes, 1);
    channel?.({ index: index++, message });
  };
  const send = (frame: object) =>
    post(0, encoder.encode(JSON.stringify(frame)));
  // The page drops the connection over a stream event of another shape, so the
  // wire's own types hold these.
  const snapshotEvent = (data: Required<Events_stream_snapshot>["data"]) =>
    send({ t: "evt", stream, name: "stream.snapshot", data });
  const resizedEvent = (data: Required<Events_stream_resized>["data"]) =>
    send({ t: "evt", stream, name: "stream.resized", data });
  const data = (kind: 1 | 2, seq: number, bytes: Uint8Array) => {
    const frame = new Uint8Array(16 + bytes.length);
    const header = new DataView(frame.buffer);
    header.setUint8(0, kind);
    header.setUint8(1, kind === 2 ? 1 : 0);
    header.setUint32(4, stream);
    header.setBigUint64(8, BigInt(seq));
    frame.set(bytes, 16);
    post(1, frame);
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
    started_at: setup.terminal.created_at,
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

  function attach(id: number) {
    const { generation, state, size } = setup.terminal;
    const snapshot = encoder.encode(
      stream++ || setup.returned ? setup.snapshot : "",
    );
    const seq = snapshot.length ? output.length : 0;
    const result: Result<"terminal.attach"> = {
      stream,
      mode: "control",
      mode_used: "snapshot",
      generation,
      state,
      size,
      history_lines: 1000,
      output_epoch: setup.epoch,
      seq_head: output.length,
    };
    send({ t: "res", id, ev: 1, ok: true, result });
    snapshotEvent({
      snap: 1,
      seq,
      generation,
      ...size,
      encoding: "vt-replay-1",
      bytes: snapshot.length,
    });
    if (snapshot.length) data(2, seq, snapshot);
    else data(1, 0, output);
  }

  function answer(op: string) {
    switch (op) {
      case "core.status":
        return { ...status, limits };
      case "events.subscribe":
        return {
          sub: 1,
          cursor: { epoch: setup.epoch, ev: 1 },
          snapshot: {
            core: status,
            projects: [setup.project],
            terminals: [setup.terminal],
            operations: [],
            worktrees: [],
            accounts: setup.accounts,
          },
        };
      case "terminal.list":
        return { terminals: [setup.terminal] };
      case "role.list":
        return { roles: [] };
      case "worktree.list":
        return { worktrees: [] };
      case "account.list":
        return { accounts: setup.accounts };
      case "terminal.detach":
        return { stream } satisfies Result<"terminal.detach">;
    }
  }

  Object.assign(window, {
    isTauri: true,
    ADE_RENDERER: "dom",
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
        if (command === "desktop_build") return setup.desktop;
        if (command === "list_repositories") return [];
        if (command === "core_open") {
          channel = callbacks.get(
            (args as { channel: { id: number } }).channel.id,
          );
          index = 0;
          return { conn: 1 };
        }
        if (command !== "core_send") return null;
        const frame = JSON.parse(
          decoder.decode((args as Uint8Array).subarray(1)),
        ) as {
          t: string;
          id: number;
          op: string;
          args: Common_Size;
        };
        if (frame.t === "hello")
          send({
            t: "welcome",
            protocol: 1,
            core,
            limits,
            features: ["agents", "accounts"],
            principal: { kind: "owner", via: "peer" },
            grants: [{ ops: ["*"], scope: { kind: "all" } }],
          });
        if (frame.t !== "req") return null;
        const { id, op } = frame;
        if (op === "terminal.attach") {
          attach(id);
          return null;
        }
        if (op === "terminal.resize") {
          // As the core does: the program's grid takes the owner's size.
          const { cols, rows } = frame.args;
          const result: Result<"terminal.resize"> = { size: { cols, rows } };
          send({ t: "res", id, ev: 1, ok: true, result });
          resizedEvent({ seq: output.length, cols, rows });
          return null;
        }
        const result = answer(op);
        send(
          result
            ? { t: "res", id, ev: 1, ok: true, result }
            : {
                t: "res",
                id,
                ev: 1,
                ok: false,
                error: {
                  code: "unsupported",
                  message: op,
                  retryable: false,
                  admitted: false,
                  details: {},
                },
              },
        );
        return null;
      },
    },
  });
}

test("coming back to a terminal keeps the colours and the long lines of its history", async ({
  page,
  browserName,
}) => {
  test.skip(
    browserName !== "chromium",
    "xterm keeps the lines, not the engine",
  );
  await page.setViewportSize({ width: 1440, height: 900 });
  await addCoreBridge<Setup>(page, bridge, {
    project: teamProject,
    terminal: shell,
    accounts,
    epoch,
    output: returned.output,
    snapshot: returned.snapshot,
  });
  await page.goto(`/?project=${teamProject.id}&tab=terminals`);
  const screen = page.locator(".project-terminals .terminal-screen");
  const rows = screen.locator(".xterm-rows > div");
  const line = (text: string) => rows.filter({ hasText: text });
  const whole = async () => {
    await expect(screen).toHaveAttribute("data-attachment", "attached");
    // One row each on this wide screen, though the terminal was 40 wide.
    await expect(
      line(
        "warning two files are over 500 kB, see https://example.com/builds/2041/sizes.html?sort=size",
      ),
    ).toHaveCount(1);
    // This one was half in the history and half on the screen.
    await expect(
      line(
        "Published at https://example.com/releases/2041/index.html?channel=preview#notes",
      ),
    ).toHaveCount(1);
    const words = line("warning two files").locator("span");
    const colour = (text: string) =>
      words
        .filter({ hasText: text })
        .evaluate((word) => getComputedStyle(word).color);
    await expect(words.filter({ hasText: /^warning$/ })).toHaveCount(1);
    expect(await colour("warning")).not.toBe(await colour("two files"));
  };
  await whole();

  const tabs = page.getByRole("tablist", { name: "Разделы проекта" });
  await tabs.getByRole("tab", { name: "Обзор", exact: true }).click();
  await expect(screen).toHaveCount(0);
  await tabs.getByRole("tab", { name: "Терминалы", exact: true }).click();
  await whole();
});

// Frames for ADE-462, not a case: what the page draws on a return, with the
// bytes of the base and with those of the change.
const changed = JSON.parse(
  readFileSync(
    new URL(
      "../../crates/ade-core/tests/fixtures/terminal/returned-history.json",
      import.meta.url,
    ),
    "utf8",
  ),
) as typeof returned;
for (const [name, fixture] of Object.entries({
  before: returned,
  after: changed,
}))
  for (const width of [390, 1440])
    test(`frame ${name} at ${width}`, async ({ page, browserName }, info) => {
      test.skip(browserName !== "chromium", "one engine draws the frames");
      await page.setViewportSize({ width, height: width === 390 ? 844 : 900 });
      await addCoreBridge<Setup>(page, bridge, {
        project: teamProject,
        terminal: shell,
        accounts,
        epoch,
        output: fixture.output,
        snapshot: fixture.snapshot,
        returned: true,
      });
      await page.goto(`/?project=${teamProject.id}&tab=terminals`);
      const screen = page.locator(".project-terminals .terminal-screen");
      await expect(screen).toHaveAttribute("data-attachment", "attached");
      await expect(screen.locator(".xterm-rows")).toContainText("Done in 41 s");
      await expect(screen).not.toHaveAttribute("data-rows", "8");
      await page.evaluate(() => document.fonts.ready.then(() => undefined));
      await shot(page, {
        path: info.outputPath(`ade-462-${name}-${width}.png`),
        animations: "disabled",
      });
    });
