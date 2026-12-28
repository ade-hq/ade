// ADE-1120. Hold the core's attach reply at the wire, then check the ink
// drawn by the actual renderer after a resize and subsequent agent writes.
import { expect, test, type Page } from "@playwright/test";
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

type Setup = FixtureBuild & {
  project: typeof teamProject;
  terminal: (typeof terminals)[number];
  accounts: typeof accounts;
  roles: typeof roles;
  epoch: string;
};

type StreamProbe = {
  releaseAttach?: () => void;
  deliverSnapshot?: () => void;
  finishOutput(): number;
  attachRequests: number;
  acknowledged: number;
  size?: Common_Size;
  intersecting?: boolean;
};

declare global {
  interface Window {
    terminalStreamProbe: StreamProbe;
    terminalPaintTrace: { parsed: number; rendered: number; renders: number };
  }
}

function bridge(setup: Setup) {
  const callbacks = new Map<number, (message: unknown) => void>();
  let channel: ((message: unknown) => void) | undefined;
  let index = 0;
  const encoder = new TextEncoder();
  const decoder = new TextDecoder();
  const stream = 1;
  const terminal = setup.terminal;
  const snapshot = encoder.encode(
    "\x1b[?1049h\x1b[?25l\x1b[1;1H\x1b[38;2;0;255;0mAgent ready\x1b[0m",
  );
  let seq = snapshot.length;

  function post(type: 0 | 1, payload: Uint8Array) {
    const message = new Uint8Array(payload.length + 1);
    message[0] = type;
    message.set(payload, 1);
    channel?.({ index: index++, message });
  }
  const send = (frame: object) =>
    post(0, encoder.encode(JSON.stringify(frame)));
  const reply = (id: number, result: object) =>
    send({ t: "res", id, ok: true, ev: 1, result });
  const event = (name: string, data: object) =>
    send({ t: "evt", stream, name, data });
  function data(kind: 1 | 2, bytes: Uint8Array) {
    const frame = new Uint8Array(16 + bytes.length);
    const header = new DataView(frame.buffer);
    header.setUint8(0, kind);
    header.setUint8(1, kind === 2 ? 1 : 0);
    header.setUint32(4, stream);
    header.setBigUint64(8, BigInt(seq));
    frame.set(bytes, 16);
    post(1, frame);
    if (kind === 1) seq += bytes.length;
  }
  function writeAt(row: number, color: string, message: string) {
    data(
      1,
      encoder.encode(
        `\x1b[?2026h\x1b[${row};1H\x1b[38;2;${color}m${message}\x1b[0m\x1b[?2026l`,
      ),
    );
  }

  const probe: StreamProbe = {
    attachRequests: 0,
    acknowledged: 0,
    finishOutput() {
      writeAt(3, "255;0;255", "Agent still writing");
      return seq;
    },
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
            terminals: [terminal],
            operations: [],
            worktrees: [],
            accounts: setup.accounts,
          },
        };
      case "terminal.list":
        return { terminals: [terminal] };
      case "role.list":
        return { roles: setup.roles };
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
    terminalStreamProbe: probe,
    terminalPaintTrace: { parsed: 0, rendered: 0, renders: 0 },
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
          return { conn: 1 };
        }
        if (command !== "core_send") return null;
        const frame = JSON.parse(
          decoder.decode((args as Uint8Array).subarray(1)),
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
        if (frame.t === "ntf") {
          probe.acknowledged = frame.args.seq;
          return null;
        }
        const { id, op } = frame;
        if (op === "terminal.attach") {
          probe.attachRequests++;
          probe.releaseAttach = () => {
            delete probe.releaseAttach;
            const { generation, state, size } = terminal;
            reply(id, {
              stream,
              mode: "control",
              mode_used: "snapshot",
              generation,
              state,
              size,
              history_lines: 1000,
              output_epoch: setup.epoch,
              seq_head: seq,
            } satisfies Result<"terminal.attach">);
            probe.deliverSnapshot = () => {
              delete probe.deliverSnapshot;
              event("stream.snapshot", {
                snap: 1,
                seq,
                generation,
                ...size,
                encoding: "vt-replay-1",
                bytes: snapshot.length,
              });
              data(2, snapshot);
            };
          };
          return null;
        }
        if (op === "terminal.resize") {
          const { cols, rows } = frame.args as Args<"terminal.resize">;
          probe.size = { cols, rows };
          reply(id, { size: probe.size } satisfies Result<"terminal.resize">);
          event("stream.resized", { seq, cols, rows });
          writeAt(2, "0;255;255", "Agent resized");
          return null;
        }
        const result = answer(op);
        if (result) reply(id, result);
        else
          send({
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
          });
        return null;
      },
    },
  });
}

async function ink(page: Page, png: Buffer, area: { x: number; y: number }) {
  return page.evaluate(
    async ({ base64, x, y }) => {
      // Sample only the first few terminal rows. Reading a page screenshot
      // works with both renderers and does not scroll the terminal into view.
      const image = new Image();
      image.src = `data:image/png;base64,${base64}`;
      await image.decode();
      const canvas = document.createElement("canvas");
      canvas.width = 200;
      canvas.height = 75;
      const context = canvas.getContext("2d")!;
      context.drawImage(image, -Math.floor(x), -Math.floor(y));
      const pixels = context.getImageData(
        0,
        0,
        canvas.width,
        canvas.height,
      ).data;
      const colors = { green: 0, cyan: 0, magenta: 0 };
      for (let i = 0; i < pixels.length; i += 4) {
        const r = pixels[i]!;
        const g = pixels[i + 1]!;
        const b = pixels[i + 2]!;
        if (r < 70 && g > 190 && b < 70) colors.green++;
        if (r < 70 && g > 190 && b > 190) colors.cyan++;
        if (r > 190 && g < 70 && b > 190) colors.magenta++;
      }
      return colors;
    },
    { base64: png.toString("base64"), x: area.x, y: area.y },
  );
}

const timings = [
  "before attach reply",
  "between reply and first write",
  "after first paint",
  "hidden at attach",
] as const;

const requiredRenderer = process.env.ADE_PROBE_RENDERER;
if (
  requiredRenderer === "webgl" &&
  process.env.ADE_PROBE_ENGINE === "chromium"
) {
  test.use({
    launchOptions: {
      args: ["--enable-unsafe-swiftshader"],
    },
  });
}

for (const timing of timings) {
  test(
    `a slowly attached agent still paints after resize: ${timing}`,
    {
      annotation: {
        type: "why-engines",
        description:
          "Both engines must present the frame after attach, resize and live output (ADE-1120).",
      },
    },
    async ({ page }, testInfo) => {
      await page.setViewportSize({ width: 1440, height: 950 });
      await addCoreBridge<Setup>(page, bridge, {
        project: teamProject,
        terminal: terminals[0]!,
        accounts,
        roles,
        epoch,
      });
      await page.goto(`/?project=${teamProject.id}&tab=terminals`);
      const terminal = page.locator(".project-terminals .terminal-screen");
      const grid = terminal.locator(".xterm-screen");
      const readInk = async () => {
        const box = await grid.boundingBox();
        expect(box, "the terminal grid has a visible box").not.toBeNull();
        return ink(page, await shot(page, { scale: "css" }), box!);
      };
      async function narrow() {
        const width = await terminal.evaluate((element) => element.clientWidth);
        await page.setViewportSize({ width: 1360, height: 950 });
        await expect
          .poll(() => terminal.evaluate((element) => element.clientWidth))
          .toBeLessThan(width);
        await page.evaluate(
          () =>
            new Promise<void>((done) =>
              requestAnimationFrame(() => requestAnimationFrame(() => done())),
            ),
        );
      }
      async function setHidden(hidden: boolean) {
        // Keep the same mounted terminal. The browser's own intersection
        // observer reports whether the screen is clipped or visible.
        await grid.evaluate((screen, hide) => {
          const mount = screen.closest<HTMLElement>(".terminal-mount")!;
          const stream = window.terminalStreamProbe;
          delete stream.intersecting;
          const observer = new IntersectionObserver(([entry]) => {
            if (entry?.isIntersecting !== !hide) return;
            stream.intersecting = entry.isIntersecting;
            observer.disconnect();
          });
          observer.observe(screen);
          mount.hidden = hide;
        }, hidden);
        await expect
          .poll(() =>
            page.evaluate(() => window.terminalStreamProbe.intersecting),
          )
          .toBe(!hidden);
      }
      async function fitted() {
        await expect
          .poll(() =>
            page.evaluate(() => window.terminalStreamProbe.size?.cols),
          )
          .toBeGreaterThan(0);
        const size = await page.evaluate(
          () => window.terminalStreamProbe.size!,
        );
        await expect(terminal).toHaveAttribute("data-cols", String(size.cols));
        await expect(terminal).toHaveAttribute("data-rows", String(size.rows));
        return size;
      }

      let end: number | undefined;
      let afterAck: typeof window.terminalPaintTrace | undefined;
      let success = false;
      try {
        await expect(terminal).toHaveAttribute("data-attachment", "attaching");
        await expect(terminal.getByRole("status")).toHaveText(
          "Ждём подключения к терминалу.",
        );
        await expect(terminal).toHaveAttribute(
          "data-renderer",
          /^(webgl|dom)$/,
        );
        expect(
          await terminal.getAttribute("data-renderer"),
          "the requested renderer initialized",
        ).toBe(requiredRenderer);
        await expect
          .poll(() =>
            page.evaluate(() => window.terminalStreamProbe.attachRequests),
          )
          .toBe(1);
        if (timing === "hidden at attach") await setHidden(true);
        if (timing === "before attach reply" || timing === "hidden at attach")
          await narrow();

        await page.evaluate(() => window.terminalStreamProbe.releaseAttach!());
        if (timing === "between reply and first write") {
          await narrow();
          await expect(terminal).toHaveAttribute(
            "data-attachment",
            "attaching",
          );
        }

        await page.evaluate(() =>
          window.terminalStreamProbe.deliverSnapshot!(),
        );
        await expect(terminal).toHaveAttribute("data-attachment", "attached");

        if (timing === "hidden at attach") await setHidden(false);
        const before = await fitted();
        if (timing === "after first paint") {
          await expect
            .poll(async () => (await readInk()).green, {
              message: "the snapshot must paint before resizing the window",
            })
            .toBeGreaterThan(5);
          await narrow();
          await expect
            .poll(async () => Number(await terminal.getAttribute("data-cols")))
            .toBeLessThan(before.cols);
        }

        end = await page.evaluate(() =>
          window.terminalStreamProbe.finishOutput(),
        );
        await expect
          .poll(() =>
            page.evaluate(() => window.terminalStreamProbe.acknowledged),
          )
          .toBe(end);
        afterAck = await page.evaluate(() => window.terminalPaintTrace);
        expect(
          afterAck.parsed,
          "the xterm write callback was instrumented",
        ).toBeGreaterThan(0);
        await expect(terminal).toHaveAttribute("data-attachment", "attached");

        await expect
          .poll(
            async () => {
              const { green, cyan, magenta } = await readInk();
              return Math.min(green, cyan, magenta);
            },
            {
              message:
                "the connected terminal must paint the snapshot and both live lines after resize without a tab switch",
            },
          )
          .toBeGreaterThan(5);
        success = true;
      } finally {
        const state = await page.evaluate(() => ({
          trace: window.terminalPaintTrace,
          acknowledged: window.terminalStreamProbe.acknowledged,
          attachRequests: window.terminalStreamProbe.attachRequests,
        }));
        const paintedLastWrite =
          end !== undefined &&
          state.acknowledged === end &&
          state.trace.parsed > 0 &&
          state.trace.rendered >= state.trace.parsed;
        console.log(
          "ADE-1120 RESULT " +
            JSON.stringify({
              timing,
              engine: testInfo.project.name,
              requestedRenderer: requiredRenderer,
              renderer: await terminal
                .getAttribute("data-renderer", { timeout: 1000 })
                .catch(() => null),
              columns: await terminal
                .getAttribute("data-cols", { timeout: 1000 })
                .catch(() => null),
              end,
              afterAck,
              ...state,
              onRenderAfterLastWrite: paintedLastWrite,
              screenshotAssertionPassed: success,
            }),
        );
        await testInfo.attach("after-resize", {
          body: await shot(page, { scale: "css" }),
          contentType: "image/png",
        });
      }
    },
  );
}
