import { expect, test, type Page } from "@playwright/test";
import type { Args, Result } from "../src/ipc/wire";
import type { Common_Size } from "../src/ipc/wire.generated";
import {
  accounts,
  epoch,
  roles,
  teamProject,
  terminals,
} from "./support/control-core";
import { addCoreBridge, shot, type FixtureBuild } from "./support/core-build";

type Setup = FixtureBuild & {
  project: typeof teamProject;
  terminal: (typeof terminals)[number];
  accounts: typeof accounts;
  roles: typeof roles;
  epoch: string;
  blank: boolean;
  holdSnapshot: boolean;
};

type Probe = {
  attaches: number;
  acks: number;
  log: unknown[];
  resizePending: boolean;
  holdResize(): void;
  releaseResize(): Common_Size;
  releaseFirst(): number;
  releaseSnapshot(): void;
  resync(): void;
};

declare global {
  interface Window {
    adeRepairFixture: Probe;
  }
}

function bridge(setup: Setup) {
  const callbacks = new Map<number, (message: unknown) => void>();
  const encoder = new TextEncoder();
  const decoder = new TextDecoder();
  const term = setup.terminal;
  const seq = 10;
  let size = term.size;
  let channel: ((message: unknown) => void) | undefined;
  let index = 0;
  let stream = 0;
  let holdResize = false;
  let resize: { id: number; size: Common_Size } | undefined;
  const body =
    "\x1b[?25l" +
    Array.from({ length: 70 }, (_, row) => `fixture row ${row}\r\n`).join("") +
    "\x1b[38;2;0;255;0mGUARD MARKER\x1b[0m";

  function post(type: 0 | 1, data: Uint8Array) {
    const bytes = new Uint8Array(data.length + 1);
    bytes[0] = type;
    bytes.set(data, 1);
    channel?.({ index: index++, message: bytes });
  }
  const frame = (data: object) => post(0, encoder.encode(JSON.stringify(data)));
  const reply = (id: number, result: object) =>
    frame({ t: "res", id, ok: true, ev: 1, result });
  function snapshot(text: string) {
    const bytes = encoder.encode(text);
    frame({
      t: "evt",
      name: "stream.snapshot",
      stream,
      data: {
        snap: 1,
        seq,
        generation: term.generation,
        ...size,
        encoding: "vt-replay-1",
        bytes: bytes.length,
      },
    });
    if (bytes.length === 0) return;
    const packet = new Uint8Array(16 + bytes.length);
    const header = new DataView(packet.buffer);
    header.setUint8(0, 2);
    header.setUint8(1, 1);
    header.setUint32(4, stream);
    header.setBigUint64(8, BigInt(seq));
    packet.set(bytes, 16);
    post(1, packet);
  }

  const probe: Probe = {
    attaches: 0,
    acks: 0,
    log: [],
    resizePending: false,
    holdResize() {
      holdResize = true;
    },
    releaseResize() {
      if (!resize) throw Error("Expected a terminal resize request");
      const { id } = resize;
      size = resize.size;
      resize = undefined;
      probe.resizePending = false;
      frame({
        t: "evt",
        name: "stream.resized",
        stream,
        data: { seq, ...size },
      });
      reply(id, { size });
      return size;
    },
    releaseFirst() {
      snapshot(setup.blank ? "" : body);
      return performance.now();
    },
    releaseSnapshot: () => snapshot(body),
    resync() {
      frame({
        t: "evt",
        name: "stream.resync",
        stream,
        data: { reason: "lagged" },
      });
    },
  };
  const core = {
    version: "0.1.0",
    instance_id: setup.epoch,
    boot: "fixture",
    state: "ready",
    started_at: term.created_at,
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
    environment: { source: "inherited", warning: null, read_at: null },
    git: { available: true, version: null },
    projects_root: "/projects",
  };
  const reads = {
    "core.status": { ...status, limits },
    "events.subscribe": {
      sub: 1,
      cursor: { epoch: setup.epoch, ev: 1 },
      snapshot: {
        core: status,
        projects: [setup.project],
        terminals: [term],
        operations: [],
        worktrees: [],
        accounts: setup.accounts,
      },
    },
    "terminal.list": { terminals: [term] },
    "role.list": { roles: setup.roles },
    "worktree.list": { worktrees: [] },
    "account.list": { accounts: setup.accounts },
  };

  Object.assign(window, {
    isTauri: true,
    ADE_RENDERER: "dom",
    adeRepairFixture: probe,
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
        if (command === "terminal_view_repair") {
          probe.log.push(args);
          return null;
        }
        if (command === "desktop_build") return setup.desktop;
        if (command === "list_repositories") return [];
        if (command === "core_open") {
          channel = callbacks.get(
            (args as { channel: { id: number } }).channel.id,
          );
          return { conn: 1 };
        }
        if (command !== "core_send") return null;
        const packet = JSON.parse(
          decoder.decode((args as Uint8Array).subarray(1)),
        ) as
          | { t: "hello" }
          | { t: "ntf"; op: string }
          | { t: "req"; id: number; op: string; args: unknown };
        if (packet.t === "hello") {
          frame({
            t: "welcome",
            protocol: 1,
            core,
            limits,
            features: ["agents", "accounts"],
            principal: { kind: "owner", via: "peer" },
            grants: [{ ops: ["*"], scope: { kind: "all" } }],
          });
        } else if (packet.t === "ntf") {
          if (packet.op === "stream.ack") probe.acks++;
        } else {
          const { id, op } = packet;
          if (op === "terminal.attach") {
            probe.attaches++;
            stream++;
            reply(id, {
              stream,
              mode: "control",
              mode_used: "snapshot",
              generation: term.generation,
              state: term.state,
              size,
              history_lines: 1000,
              output_epoch: setup.epoch,
              seq_head: seq,
            } satisfies Result<"terminal.attach">);
            if (probe.attaches > 1 && !setup.holdSnapshot)
              queueMicrotask(() => snapshot(body));
          } else if (op === "terminal.resize") {
            if (holdResize) {
              holdResize = false;
              const { cols, rows } = packet.args as Args<"terminal.resize">;
              resize = { id, size: { cols, rows } };
              probe.resizePending = true;
            } else reply(id, { size });
          } else if (op === "terminal.detach") {
            reply(id, {
              stream: (packet.args as Args<"terminal.detach">).stream,
            });
          } else if (op in reads) {
            reply(id, reads[op as keyof typeof reads]);
          } else {
            frame({
              t: "res",
              id,
              ok: false,
              ev: 1,
              error: {
                code: "unsupported",
                message: op,
                retryable: false,
                admitted: false,
                details: {},
              },
            });
          }
        }
        return null;
      },
    },
  });
}

const screen = (page: Page) =>
  page.locator(".project-terminals .terminal-screen");
const rows = (page: Page) => screen(page).locator(".xterm-rows > div");
const selection = (page: Page) =>
  screen(page).locator(".xterm-selection > div");
const marker = (page: Page) => rows(page).filter({ hasText: "GUARD MARKER" });
const state = (page: Page) =>
  page.evaluate(() => {
    const { attaches, acks, log, resizePending } = window.adeRepairFixture;
    return { attaches, acks, log, resizePending };
  });
const elapsed = (page: Page, since: number) =>
  page.evaluate((since) => performance.now() - since, since);

async function open(
  page: Page,
  { blank = false, holdSnapshot = false, width = 1440 } = {},
) {
  await page.setViewportSize({ width, height: 950 });
  await addCoreBridge(page, bridge, {
    project: teamProject,
    terminal: { ...terminals[0]!, size: { cols: 104, rows: 22 } },
    accounts,
    roles,
    epoch,
    blank,
    holdSnapshot,
  });
  await page.goto(`/?project=${teamProject.id}&tab=terminals`);
  await expect(screen(page)).toHaveAttribute("data-renderer", "dom");
  await expect.poll(async () => (await state(page)).attaches).toBe(1);
  await screen(page).scrollIntoViewIfNeeded();
}

async function resize(page: Page, width: number, delay: number) {
  await page.evaluate(() => window.adeRepairFixture.holdResize());
  await page.setViewportSize({ width, height: 950 });
  await expect.poll(async () => (await state(page)).resizePending).toBe(true);
  if (delay) await page.clock.fastForward(delay);
  const size = await page.evaluate(() =>
    window.adeRepairFixture.releaseResize(),
  );
  await expect(screen(page)).toHaveAttribute("data-cols", String(size.cols));
  await expect(screen(page)).toHaveAttribute("data-rows", String(size.rows));
}

async function selectRow(page: Page) {
  const box = await rows(page).first().boundingBox();
  if (!box) throw Error("Expected a visible terminal row");
  await page.mouse.move(box.x + 2, box.y + box.height / 2);
  await page.mouse.down();
  await page.mouse.move(box.x + 45, box.y + box.height / 2);
  await page.mouse.up();
  await expect(selection(page)).not.toHaveCount(0);
}

async function scroll(page: Page, direction: "up" | "down") {
  await screen(page).locator(".xterm-screen").hover();
  await page.mouse.wheel(0, direction === "up" ? -1600 : 1600);
}

test("a deliberately blank attachment shows text and logs recovery within two seconds", async ({
  page,
}, info) => {
  const width = Number(process.env.ADE_REPAIR_FRAME_WIDTH ?? 1440);
  await open(page, { blank: true, width });
  await expect(marker(page)).toHaveCount(0);
  const start = await page.evaluate(() =>
    window.adeRepairFixture.releaseFirst(),
  );
  await expect(marker(page)).toBeVisible({ timeout: 2000 });
  await expect
    .poll(async () => (await state(page)).log, { timeout: 1800 })
    .toEqual([
      expect.objectContaining({ result: "repaired", renderer: "dom" }),
    ]);
  expect(await elapsed(page, start)).toBeLessThan(2000);
  expect((await state(page)).attaches).toBe(2);
  if (process.env.ADE_REPAIR_FRAME_WIDTH)
    await shot(page, { path: info.outputPath(`recovered-${width}.png`) });
});

test("a late size waits for the reader and restores the same rows at the reset bound", async ({
  page,
}) => {
  await page.clock.install();
  await open(page, { holdSnapshot: true });
  await page.evaluate(() => window.adeRepairFixture.releaseFirst());
  await expect(marker(page)).toBeVisible();
  // xterm itself clears its selection if the row count changes.
  await resize(page, 1360, 0);
  await expect(marker(page)).toBeVisible();
  await selectRow(page);
  await resize(page, 1160, 2500);
  await page.clock.fastForward(600);
  await expect(selection(page)).not.toHaveCount(0);
  await expect(marker(page)).toBeVisible();
  expect(await state(page)).toMatchObject({ attaches: 1, log: [] });

  await scroll(page, "up");
  await expect(marker(page)).toHaveCount(0);
  // xterm's row text is a visual layer, so click through it as a person would.
  const first = await rows(page).first().boundingBox();
  if (!first) throw Error("Expected a visible scrollback row");
  await page.mouse.click(first.x + 8, first.y + first.height / 2);
  await expect(selection(page)).toHaveCount(0);
  expect(await state(page)).toMatchObject({ attaches: 1, log: [] });
  await scroll(page, "down");
  await expect.poll(async () => (await state(page)).attaches).toBe(2);
  await scroll(page, "up");
  await expect(marker(page)).toHaveCount(0);
  const before = await rows(page).allTextContents();
  expect(before.join("\n")).toContain("fixture row");
  const ackBefore = (await state(page)).acks;
  await page.evaluate(() => window.adeRepairFixture.releaseSnapshot());
  await page.clock.runFor(100);
  await page.clock.fastForward(28_000);
  expect(await state(page)).toMatchObject({ acks: ackBefore, log: [] });
  expect(await rows(page).allTextContents()).toEqual(before);
  await page.clock.fastForward(2500);
  await expect
    .poll(async () => (await state(page)).log)
    .toEqual([expect.objectContaining({ result: "late size" })]);
  expect((await state(page)).attaches).toBe(2);
  await expect.poll(() => rows(page).allTextContents()).toEqual(before);
});

test("a stream resync while a selected snapshot waits keeps the text and selection", async ({
  page,
}) => {
  await page.clock.install();
  await open(page, { holdSnapshot: true });
  await page.evaluate(() => window.adeRepairFixture.releaseFirst());
  await expect(marker(page)).toBeVisible();
  await resize(page, 1160, 2500);
  await expect.poll(async () => (await state(page)).attaches).toBe(2);
  await selectRow(page);
  const before = await rows(page).allTextContents();
  await page.evaluate(() => window.adeRepairFixture.releaseSnapshot());
  await page.clock.runFor(100);
  await expect(screen(page)).toHaveAttribute("data-attachment", "attaching");
  await page.evaluate(() => window.adeRepairFixture.resync());
  await page.clock.fastForward(31_000);
  await page.clock.runFor(100);
  expect(
    await rows(page).allTextContents(),
    "resync must keep the displayed rows",
  ).toEqual(before);
  await expect(selection(page)).not.toHaveCount(0);
});
