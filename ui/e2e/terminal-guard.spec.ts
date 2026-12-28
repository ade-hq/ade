import { expect, test, type Page } from "@playwright/test";
import type { Terminal } from "@xterm/xterm";
import type { Args, Result } from "../src/ipc/wire";
import type { Common_Size, Wire } from "../src/ipc/wire.generated";
import { addCoreBridge, shot, type FixtureBuild } from "./support/core-build";
import {
  accounts,
  epoch,
  roles,
  teamProject,
  terminals,
} from "./support/control-core";

type Fault = "empty buffer" | "missed render";
type Screen =
  "text" | "empty" | "cleared" | "alternate" | "waiting" | "undrawn";
type Setup = FixtureBuild & {
  project: typeof teamProject;
  terminal: (typeof terminals)[number];
  accounts: typeof accounts;
  roles: typeof roles;
  epoch: string;
  screen: Screen;
  holdRecovery: boolean;
};

type Probe = {
  notice(label: string, state?: Record<string, boolean | number | null>): void;
  notices: Array<{
    label: string;
    at: number;
    state?: Record<string, boolean | number | null>;
  }>;
  install(terminal: Terminal, host: HTMLElement): void;
  arm(fault: Fault): void;
  hideOnRefresh(): void;
  showView(): void;
  hideView(): void;
  releaseFirst(): void;
  releaseRecovery(): void;
  releaseResize(): {
    elapsed: number;
    oldCols: number;
    newCols: number;
    rows: number;
  };
  drawDuringRecovery(): void;
  state(): {
    marker: boolean;
    rows: number;
    scroll: number;
    bottom: number;
    visibleLines: string[];
    hidden: boolean;
    selection: string;
    output: string;
  };
  protectView(): void;
  clearSelection(): void;
  finishScroll(): void;
  resizeRequests: number;
  attaches: number;
  resizePending: boolean;
  input: string;
  log: unknown[];
};

declare global {
  interface Window {
    adeGuardProbe?: Probe;
  }
}

function bridge(setup: Setup) {
  const callbacks = new Map<number, (message: unknown) => void>();
  let channel: ((message: unknown) => void) | undefined;
  let index = 0;
  const enc = new TextEncoder();
  const dec = new TextDecoder();
  const term = setup.terminal;
  let previousSize = term.size;
  let seq = setup.screen === "undrawn" ? 0 : 1;
  let stream = 0;
  let sizeRequest: { id: number; size: Common_Size; at: number } | undefined;
  let holdResize = false;
  let releaseFirst = () => {};
  let releaseRecovery = () => {};
  let xterm: Terminal | undefined;
  let host: HTMLElement | undefined;
  let fault: Fault | undefined;
  let hideOnRefresh = false;
  let outputAfterSnapshot = false;
  const marker = "\x1b[?25l\x1b[38;2;0;255;0mGUARD MARKER\x1b[0m";
  const ongoing = "\r\nLIVE-ONCE";
  const oldHistory = Array.from(
    { length: 70 },
    (_, row) => `fixture row ${row}\r\n`,
  ).join("");

  function post(type: 0 | 1, body: Uint8Array) {
    const frame = new Uint8Array(body.length + 1);
    frame[0] = type;
    frame.set(body, 1);
    channel?.({ index: index++, message: frame });
  }
  const send = (frame: object) => post(0, enc.encode(JSON.stringify(frame)));
  const reply = (id: number, result: object) =>
    send({ t: "res", id, ok: true, ev: 1, result });
  const event = (name: string, data: object) =>
    send({ t: "evt", stream, name, data });
  function binary(kind: 1 | 2, bytes: Uint8Array) {
    const packet = new Uint8Array(16 + bytes.length);
    const header = new DataView(packet.buffer);
    header.setUint8(0, kind);
    header.setUint8(1, kind === 2 ? 1 : 0);
    header.setUint32(4, stream);
    header.setBigUint64(8, BigInt(seq));
    packet.set(bytes, 16);
    post(1, packet);
    if (kind === 1) seq += bytes.length;
  }
  function snapshot() {
    const first = probe.attaches === 1;
    const drawn =
      setup.screen === "text"
        ? oldHistory + "\x1b[H" + marker
        : setup.screen === "cleared"
          ? oldHistory + "\x1b[2J\x1b[H"
          : setup.screen === "alternate"
            ? marker + "\x1b[?1049h"
            : setup.screen === "waiting"
              ? marker
              : "";
    const bytes = enc.encode(drawn);
    event("stream.snapshot", {
      snap: 1,
      seq,
      generation: term.generation,
      ...previousSize,
      encoding: "vt-replay-1",
      bytes: bytes.length,
    });
    if (bytes.length) binary(2, bytes);
    if (!first && outputAfterSnapshot) binary(1, enc.encode(ongoing));
  }

  const probe: Probe = {
    notice(label, state) {
      if (probe.notices.length < 120)
        probe.notices.push({ label, at: performance.now(), state });
    },
    notices: [],
    install(terminal, mount) {
      xterm = terminal;
      host = mount;
      const write = terminal.write.bind(terminal);
      terminal.write = (bytes, callback) => {
        if (fault !== "empty buffer") return write(bytes, callback);
        fault = undefined;
        callback?.();
      };
      const render = (
        terminal as typeof terminal & {
          _core: {
            _renderService: { _renderRows(start: number, end: number): void };
          };
        }
      )._core._renderService;
      const draw = render._renderRows.bind(render);
      render._renderRows = (start, end) => {
        if (fault !== "missed render") draw(start, end);
      };
      const refresh = terminal.refresh.bind(terminal);
      terminal.refresh = (start, end) => {
        if (
          fault === "missed render" &&
          start === 0 &&
          end === terminal.rows - 1
        ) {
          fault = undefined;
          mount
            .querySelector<HTMLElement>(".xterm-screen")
            ?.style.removeProperty("opacity");
          if (hideOnRefresh) {
            hideOnRefresh = false;
            mount.hidden = true;
            probe.notice("fixture hid pane");
          }
        }
        refresh(start, end);
      };
    },
    hideOnRefresh() {
      hideOnRefresh = true;
    },
    showView() {
      if (host) host.hidden = false;
      probe.notice("fixture showed pane");
    },
    hideView() {
      if (host) host.hidden = true;
    },
    arm(next) {
      fault = next;
      if (next === "missed render") {
        host
          ?.querySelector<HTMLElement>(".xterm-screen")
          ?.style.setProperty("opacity", "0");
      }
    },
    releaseFirst: () => releaseFirst(),
    releaseRecovery: () => releaseRecovery(),
    releaseResize() {
      if (!sizeRequest) throw Error("No resize request");
      const { id, size, at } = sizeRequest;
      const oldCols = previousSize.cols;
      sizeRequest = undefined;
      probe.resizePending = false;
      previousSize = size;
      event("stream.resized", { seq, ...size });
      reply(id, { size } satisfies Result<"terminal.resize">);
      if (fault === "empty buffer") {
        // The initial terminal was undrawn. Drop the first live drawing on
        // the local side only. The core retains it for the fresh snapshot.
        setup.screen = "text";
        binary(1, enc.encode(marker));
      }
      return {
        elapsed: performance.now() - at,
        oldCols,
        newCols: size.cols,
        rows: size.rows,
      };
    },
    drawDuringRecovery() {
      outputAfterSnapshot = true;
    },
    state() {
      const buffer = xterm?.buffer.active;
      const lines = [];
      for (let y = 0; y < (buffer?.length ?? 0); y++)
        lines.push(buffer?.getLine(y)?.translateToString(true));
      const output = lines.join("\n");
      return {
        marker: output.includes("GUARD MARKER"),
        rows: xterm?.rows ?? 0,
        scroll: buffer?.viewportY ?? -1,
        bottom: buffer?.baseY ?? -1,
        visibleLines: lines
          .slice(
            buffer?.viewportY ?? 0,
            (buffer?.viewportY ?? 0) + (xterm?.rows ?? 0),
          )
          .map((line) => line ?? ""),
        hidden: host?.hasAttribute("hidden") ?? false,
        selection: xterm?.getSelection() ?? "",
        output,
      };
    },
    protectView() {
      xterm?.scrollToTop();
      xterm?.select(0, 0, 7);
    },
    clearSelection() {
      xterm?.clearSelection();
    },
    finishScroll() {
      xterm?.scrollToBottom();
    },
    resizeRequests: 0,
    attaches: 0,
    resizePending: false,
    input: "",
    log: [],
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
    started_at: term.created_at,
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
  const published = {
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
    adeGuardProbe: probe,
    __TAURI_INTERNALS__: {
      transformCallback(callback: (message: unknown) => void) {
        const key = callbacks.size + 1;
        callbacks.set(key, callback);
        return key;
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
        const frame = JSON.parse(
          dec.decode((args as Uint8Array).subarray(1)),
        ) as
          | { t: "hello" }
          | { t: "ntf"; op: "stream.ack"; args: Wire["ack"] }
          | { t: "req"; op: string; id: number; args: unknown };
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
        const { op, id } = frame;
        if (op === "terminal.attach") {
          probe.attaches++;
          stream++;
          reply(id, {
            stream,
            mode: "control",
            mode_used: "snapshot",
            generation: term.generation,
            state: term.state,
            size: previousSize,
            history_lines: 1000,
            output_epoch: setup.epoch,
            seq_head: seq,
          } satisfies Result<"terminal.attach">);
          if (probe.attaches === 1) releaseFirst = snapshot;
          else if (setup.holdRecovery) releaseRecovery = snapshot;
          else queueMicrotask(snapshot);
        } else if (op === "terminal.detach") {
          reply(id, { stream: (frame.args as Args<"terminal.detach">).stream });
        } else if (op === "terminal.resize") {
          const { cols, rows } = frame.args as Args<"terminal.resize">;
          probe.resizeRequests++;
          if (holdResize) {
            holdResize = false;
            sizeRequest = { id, size: { cols, rows }, at: performance.now() };
            probe.resizePending = true;
          } else reply(id, { size: previousSize });
        } else if (op === "terminal.input") {
          const bytes = atob((frame.args as Args<"terminal.input">).data);
          probe.input += bytes;
          reply(id, {
            written: bytes.length,
          } satisfies Result<"terminal.input">);
        } else if (op in published) {
          reply(id, published[op as keyof typeof published]);
        } else {
          send({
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
        return null;
      },
    },
    adeHoldGuardResize: () => {
      holdResize = true;
    },
  });
}

declare global {
  interface Window {
    adeHoldGuardResize?: () => void;
  }
}

const renderer = process.env.ADE_PROBE_RENDERER;
if (renderer === "webgl" && process.env.ADE_PROBE_ENGINE === "chromium")
  test.use({ launchOptions: { args: ["--enable-unsafe-swiftshader"] } });

const terminal = (page: Page) =>
  page.locator(".project-terminals .terminal-screen");
const read = (page: Page) =>
  page.evaluate(() => ({
    ...window.adeGuardProbe!.state(),
    attaches: window.adeGuardProbe!.attaches,
    input: window.adeGuardProbe!.input,
    log: window.adeGuardProbe!.log,
  }));
const pause = (page: Page, ms: number) =>
  page.evaluate(
    (wait) => new Promise<void>((done) => setTimeout(done, wait)),
    ms,
  );

async function setupPage(
  page: Page,
  screen: Screen,
  holdRecovery = false,
  width = 1440,
) {
  await page.setViewportSize({ width, height: 950 });
  await addCoreBridge(page, bridge, {
    project: teamProject,
    terminal: { ...terminals[0]!, size: { cols: 104, rows: 22 } },
    accounts,
    epoch,
    roles,
    screen,
    holdRecovery,
  });
  await page.goto(`/?project=${teamProject.id}&tab=terminals`);
  await expect(terminal(page)).toHaveAttribute(
    "data-renderer",
    renderer ?? /^(dom|webgl)$/,
  );
  await expect.poll(async () => (await read(page)).attaches).toBe(1);
}

async function initial(page: Page, fault?: Fault) {
  await page.evaluate((mode) => {
    if (mode) window.adeGuardProbe!.arm(mode);
    window.adeGuardProbe!.releaseFirst();
  }, fault);
  await expect(terminal(page)).toHaveAttribute("data-attachment", "attached");
}

async function resize(
  page: Page,
  delay: number,
  width = 1160,
  fault?: Fault,
  hideAfterResize = false,
) {
  await page.evaluate(() => window.adeHoldGuardResize!());
  await page.setViewportSize({ width, height: 950 });
  await expect
    .poll(() => page.evaluate(() => window.adeGuardProbe!.resizePending))
    .toBe(true);
  await pause(page, delay);
  const applied = await page.evaluate(
    ({ mode, hide }) => {
      const probe = window.adeGuardProbe!;
      if (mode) probe.arm(mode);
      const size = probe.releaseResize();
      if (hide) probe.hideView();
      return size;
    },
    { mode: fault, hide: hideAfterResize },
  );
  await expect(terminal(page)).toHaveAttribute(
    "data-cols",
    String(applied.newCols),
  );
  await expect(terminal(page)).toHaveAttribute(
    "data-rows",
    String(applied.rows),
  );
  return applied;
}

async function ink(page: Page, path: string) {
  const rect = await terminal(page).locator(".xterm-screen").boundingBox();
  const png = await shot(page, { path, scale: "css" });
  if (!rect) throw Error("No mounted terminal screen");
  return page.evaluate(
    async ({ pixels, x, y }) => {
      const bitmap = new Image();
      bitmap.src = `data:image/png;base64,${pixels}`;
      await bitmap.decode();
      const canvas = document.createElement("canvas");
      canvas.width = 160;
      canvas.height = 32;
      const ctx = canvas.getContext("2d")!;
      ctx.drawImage(bitmap, x, y, 160, 32, 0, 0, 160, 32);
      const { data } = ctx.getImageData(0, 0, 160, 32);
      let count = 0;
      for (let i = 0; i < data.length; i += 4)
        if (data[i]! < 70 && data[i + 1]! > 190 && data[i + 2]! < 70) count++;
      return count;
    },
    {
      pixels: png.toString("base64"),
      x: Math.round(rect.x),
      y: Math.round(rect.y),
    },
  );
}

const stage = process.env.ADE_GUARD_EXPECT ?? "repair";
if (process.env.ADE_GUARD_TRACE === "1") {
  test.afterEach(async ({ page }) => {
    const notices = await page.evaluate(
      () => window.adeGuardProbe?.notices ?? [],
    );
    for (const notice of notices) console.log(JSON.stringify(notice));
  });
}
if (stage === "guarded") {
  test("a look paused after redraw resumes when the pane is shown", async ({
    page,
  }, info) => {
    await setupPage(page, "text");
    await page.evaluate(() => window.adeGuardProbe!.hideOnRefresh());
    await initial(page, "missed render");
    await expect.poll(async () => (await read(page)).hidden).toBe(true);
    await pause(page, 700);
    expect(await read(page)).toMatchObject({ attaches: 1, log: [] });
    await page.evaluate(() => {
      document.dispatchEvent(new Event("visibilitychange"));
      window.adeGuardProbe!.showView();
    });
    await expect
      .poll(async () => (await read(page)).log)
      .toEqual([expect.objectContaining({ result: "repaired" })]);
    expect(await ink(page, info.outputPath("shown.png"))).toBeGreaterThan(5);
  });

  test("a late size takes its snapshot after the hidden pane returns", async ({
    page,
  }) => {
    await setupPage(page, "text");
    await initial(page);
    await resize(page, 2500, 1160, "missed render", true);
    await pause(page, 700);
    expect(await read(page)).toMatchObject({
      attaches: 1,
      log: [],
      hidden: true,
    });
    await page.evaluate(() => window.adeGuardProbe!.showView());
    await expect
      .poll(async () => (await read(page)).log)
      .toEqual([expect.objectContaining({ result: "late size" })]);
    expect((await read(page)).attaches).toBe(2);
  });

  test("a snapshot applies after the 30 s bound and keeps the scrolled lines", async ({
    page,
  }) => {
    test.setTimeout(55_000);
    await setupPage(page, "text", true);
    await initial(page);
    await resize(page, 2500);
    await expect.poll(async () => (await read(page)).attaches).toBe(2);
    await expect(terminal(page)).toHaveAttribute(
      "data-attachment",
      "attaching",
    );
    await page.evaluate(() => {
      window.adeGuardProbe!.protectView();
      window.adeGuardProbe!.clearSelection();
    });
    const before = await read(page);
    expect(before.scroll).toBeLessThan(before.bottom);
    expect(before.visibleLines[0]).toContain("fixture row");
    const releasedAt = await page.evaluate(() => {
      window.adeGuardProbe!.drawDuringRecovery();
      window.adeGuardProbe!.releaseRecovery();
      return performance.now();
    });
    await pause(page, 500);
    await expect(terminal(page)).toHaveAttribute(
      "data-attachment",
      "attaching",
    );
    expect((await read(page)).visibleLines).toEqual(before.visibleLines);
    await expect(terminal(page)).toHaveAttribute(
      "data-attachment",
      "attached",
      { timeout: 33_000 },
    );
    expect(
      (await page.evaluate(() => performance.now())) - releasedAt,
    ).toBeGreaterThanOrEqual(30_000);
    await expect
      .poll(async () => (await read(page)).output.match(/LIVE-ONCE/g))
      .toHaveLength(1);
    expect(await read(page)).toMatchObject({
      visibleLines: before.visibleLines,
      log: [expect.objectContaining({ result: "late size" })],
      attaches: 2,
    });
  });

  for (const width of [390, 1024, 1200, 1440]) {
    test(`capture the recovered terminal at ${width} px`, async ({
      page,
    }, info) => {
      await setupPage(page, "text", false, width);
      await terminal(page).scrollIntoViewIfNeeded();
      await initial(page, "missed render");
      await expect
        .poll(async () => (await read(page)).log)
        .toEqual([expect.objectContaining({ result: "repaired" })]);
      expect(
        await ink(page, info.outputPath(`recovered-${width}.png`)),
      ).toBeGreaterThan(5);
    });
  }
}

for (const fault of ["empty buffer", "missed render"] as const) {
  for (const trigger of ["attach", "resize", "late resize"] as const) {
    test(`${fault} after ${trigger}`, async ({ page }, info) => {
      await setupPage(
        page,
        trigger !== "attach" && fault === "empty buffer" ? "undrawn" : "text",
      );
      if (trigger === "attach") await initial(page, fault);
      else {
        await initial(page);
        await resize(page, trigger === "late resize" ? 2500 : 40, 1160, fault);
      }
      const at = await page.evaluate(() => performance.now());
      expect(await read(page)).toMatchObject({
        marker: fault === "missed render",
      });
      if (stage === "control") {
        await pause(page, 2050);
        expect(await ink(page, info.outputPath("still-blank.png"))).toBe(0);
        expect(await read(page)).toMatchObject({ attaches: 1, log: [] });
      } else {
        await expect.soft
          .poll(async () => (await read(page)).log, { timeout: 1800 })
          .toHaveLength(1);
        expect
          .soft(await ink(page, info.outputPath("after-guard.png")))
          .toBeGreaterThan(5);
        expect
          .soft((await page.evaluate(() => performance.now())) - at)
          .toBeLessThan(2000);
        expect.soft(await read(page)).toMatchObject({
          attaches:
            fault === "empty buffer" || trigger === "late resize" ? 2 : 1,
          log: [
            { result: trigger === "late resize" ? "late size" : "repaired" },
          ],
        });
      }
    });
  }
}

for (const screen of [
  "empty",
  "cleared",
  "alternate",
  "undrawn",
  "waiting",
] as const) {
  test(`no repair log for ${screen}`, async ({ page }) => {
    await setupPage(page, screen);
    if (screen !== "waiting") await initial(page);
    await pause(page, 2050);
    const state = await read(page);
    expect(state.log).toEqual([]);
    if (screen === "empty") expect(state.attaches).toBeLessThanOrEqual(2);
    else expect(state.attaches).toBe(1);
  });
}

test("keys and output cross the fresh snapshot once and in order", async ({
  page,
}) => {
  test.skip(stage === "control", "The control has no repair snapshot");
  await setupPage(page, "text", true);
  await initial(page, "empty buffer");
  await expect
    .poll(async () => (await read(page)).attaches, { timeout: 1800 })
    .toBe(2);
  await expect(terminal(page)).toHaveAttribute("data-attachment", "attaching");
  const field = terminal(page).locator(".xterm-helper-textarea");
  await field.focus();
  await page.keyboard.type("a");
  await page.evaluate(() => {
    window.adeGuardProbe!.drawDuringRecovery();
    window.adeGuardProbe!.releaseRecovery();
  });
  await expect(terminal(page)).toHaveAttribute("data-attachment", "attached");
  await page.keyboard.type("b");
  await expect.poll(async () => (await read(page)).input).toBe("ab");
  await expect
    .poll(async () => (await read(page)).output.match(/LIVE-ONCE/g))
    .toHaveLength(1);
});

for (const delay of [1500, 2500]) {
  test(`a ${delay} ms resize reply ${delay > 2000 ? "takes" : "avoids"} a snapshot`, async ({
    page,
  }) => {
    await setupPage(page, "text");
    await initial(page);
    const held = await resize(page, delay);
    if (delay > 2000) {
      expect(held.elapsed).toBeGreaterThan(2000);
      if (stage === "control") {
        await pause(page, 2050);
        expect(await read(page)).toMatchObject({ attaches: 1, log: [] });
        return;
      }
      await expect
        .poll(async () => (await read(page)).attaches, { timeout: 1800 })
        .toBe(2);
      await expect
        .poll(async () => (await read(page)).log)
        .toEqual([
          expect.objectContaining({
            result: "late size",
            renderer,
            oldCols: held.oldCols,
            newCols: held.newCols,
            elapsedMs: expect.any(Number),
          }),
        ]);
    } else {
      expect(held.elapsed).toBeLessThan(2000);
      await pause(page, 2050);
      expect(await read(page)).toMatchObject({ attaches: 1, log: [] });
    }
  });
}

test("selection and scroll hold two late sizes until only the newest can repair", async ({
  page,
}) => {
  test.skip(stage === "control", "The control has no repair snapshot");
  await setupPage(page, "text");
  await initial(page);
  // Settle the initial height. xterm clears selection on a row-count change,
  // so exercise the recovery guard on width changes at the same height.
  await resize(page, 40, 1360);
  await expect.poll(async () => (await read(page)).marker).toBe(true);
  await page.evaluate(() => window.adeGuardProbe!.protectView());
  const before = await read(page);
  expect(before.selection).not.toBe("");
  await resize(page, 2500);
  const newest = await resize(page, 2500, 1280);
  expect(newest.newCols).not.toBe(newest.oldCols);
  expect(await read(page)).toMatchObject({
    rows: before.rows,
    selection: before.selection,
    scroll: before.scroll,
    attaches: 1,
    log: [],
  });
  await page.evaluate(() => window.adeGuardProbe!.clearSelection());
  await pause(page, 250);
  expect((await read(page)).attaches).toBe(1);
  await page.evaluate(() => {
    window.adeGuardProbe!.protectView();
    window.adeGuardProbe!.finishScroll();
  });
  await pause(page, 250);
  expect(await read(page)).toMatchObject({
    selection: before.selection,
    attaches: 1,
    log: [],
  });
  await page.evaluate(() => window.adeGuardProbe!.clearSelection());
  await expect
    .poll(async () => (await read(page)).attaches, { timeout: 1800 })
    .toBe(2);
  await expect
    .poll(async () => (await read(page)).log)
    .toEqual([
      expect.objectContaining({ result: "late size", newCols: newest.newCols }),
    ]);
});
