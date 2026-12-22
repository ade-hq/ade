// Mac-2: a desktop window that opens behind another one gets no animation
// frames until it is shown (platform.md 8). The page here is the real window's
// entry with a bridge in place of Tauri, and its frames are held back.
import { expect, test, type Page } from "@playwright/test";
import { addCoreBridge, type FixtureBuild } from "./support/core-build";
import { epoch, teamProject } from "./support/control-core";

type Background = FixtureBuild & {
  project: typeof teamProject;
  epoch: string;
  /** The smoke run: the app exits inside `ui_ready`, which never answers. */
  smoke: boolean;
};

interface BackgroundWindow {
  /** The commands that start the window, in the order they arrived. */
  commands: string[];
  /** How many frames the page got. */
  frames: number;
  /** How many callbacks wait for a frame. */
  waiting(): number;
  /** Shows and focuses the window: the held frames come, then real ones. */
  show(): void;
}

/** Opens the desktop window behind another one: no focus and no frames. */
async function openBehind(page: Page, smoke: boolean) {
  await addCoreBridge<Background>(
    page,
    ({ project, epoch, smoke, build, desktop }) => {
      let shown = false;
      let nextFrame = 1;
      const held = new Map<number, FrameRequestCallback>();
      const nativeFrame = window.requestAnimationFrame.bind(window);
      const nativeCancel = window.cancelAnimationFrame.bind(window);
      window.requestAnimationFrame = (callback) => {
        if (shown) return nativeFrame(callback);
        // Negative, so that it never names one of the browser's own frames.
        const id = -nextFrame++;
        held.set(id, callback);
        return id;
      };
      window.cancelAnimationFrame = (id) => {
        if (!held.delete(id)) nativeCancel(id);
      };
      Object.defineProperty(document, "hidden", { get: () => !shown });
      Object.defineProperty(document, "visibilityState", {
        get: () => (shown ? "visible" : "hidden"),
      });
      document.hasFocus = () => shown;

      const state: BackgroundWindow = {
        commands: [],
        frames: 0,
        waiting: () => held.size,
        show() {
          shown = true;
          document.dispatchEvent(new Event("visibilitychange"));
          window.dispatchEvent(new Event("focus"));
          const late = [...held.values()];
          held.clear();
          state.frames++;
          for (const callback of late) callback(performance.now());
        },
      };
      const callbacks = new Map<number, (message: unknown) => void>();
      let nextCallback = 1;
      let channel: ((message: unknown) => void) | undefined;
      let index = 0;
      const encoder = new TextEncoder();
      const decoder = new TextDecoder();
      const send = (frame: object) => {
        const bytes = encoder.encode(JSON.stringify(frame));
        const message = new Uint8Array(bytes.length + 1);
        message.set(bytes, 1);
        channel?.({ index: index++, message });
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
        instance_id: epoch,
        boot: "fixture",
        state: "ready",
        started_at: project.added_at,
        build,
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
          read_at: project.added_at,
        },
        git: { available: true, version: null },
        projects_root: "/projects",
      };
      const replies: Record<string, object> = {
        "core.status": { ...status, limits },
        "events.subscribe": {
          sub: 1,
          cursor: { epoch, ev: 1 },
          snapshot: {
            core: status,
            projects: [project],
            terminals: [],
            operations: [],
            worktrees: [],
          },
        },
        "terminal.list": { terminals: [] },
        "worktree.list": { worktrees: [] },
      };
      Object.assign(window, {
        isTauri: true,
        ADE_BACKGROUND: state,
        __TAURI_INTERNALS__: {
          transformCallback(callback: (message: unknown) => void) {
            const id = nextCallback++;
            callbacks.set(id, callback);
            return id;
          },
          unregisterCallback(id: number) {
            callbacks.delete(id);
          },
          async invoke(command: string, args: unknown) {
            switch (command) {
              case "ui_ready":
                state.commands.push(command);
                if (smoke) await new Promise<never>(() => undefined);
                return null;
              case "desktop_build":
                return desktop;
              case "list_repositories":
                return [];
              case "core_open":
                state.commands.push(command);
                channel = callbacks.get(
                  (args as { channel: { id: number } }).channel.id,
                );
                index = 0;
                return { conn: 1 };
              case "core_send": {
                const frame = JSON.parse(
                  decoder.decode((args as Uint8Array).subarray(1)),
                ) as { t: string; id: number; op: string };
                if (frame.t === "hello")
                  send({
                    t: "welcome",
                    protocol: 1,
                    core,
                    limits,
                    features: [],
                    principal: { kind: "owner", via: "peer" },
                    grants: [{ ops: ["*"], scope: { kind: "all" } }],
                  });
                if (frame.t !== "req") return null;
                const result = replies[frame.op];
                send({
                  t: "res",
                  id: frame.id,
                  ev: 1,
                  ok: Boolean(result),
                  ...(result
                    ? { result }
                    : {
                        error: {
                          code: "unsupported",
                          message: frame.op,
                          retryable: false,
                          admitted: false,
                          details: {},
                        },
                      }),
                });
                return null;
              }
              default:
                return null;
            }
          },
        },
      });
    },
    { project: teamProject, epoch, smoke },
  );
  await page.goto("/");
}

function background(page: Page) {
  return page.evaluate(() => {
    const { commands, frames, waiting } = (
      window as unknown as { ADE_BACKGROUND: BackgroundWindow }
    ).ADE_BACKGROUND;
    return {
      commands: [...commands],
      frames,
      waiting: waiting(),
      focused: document.hasFocus(),
    };
  });
}

/** Shows the window and gives anything late the time to happen. */
async function showWindow(page: Page) {
  await page.evaluate(async () => {
    (
      window as unknown as { ADE_BACKGROUND: BackgroundWindow }
    ).ADE_BACKGROUND.show();
    await new Promise((resolve) => setTimeout(resolve, 1_500));
  });
}

test("a window opened behind another one reports ready and reaches the core once", async ({
  page,
}) => {
  await openBehind(page, false);
  await expect
    .poll(async () => (await background(page)).commands)
    .toEqual(["ui_ready", "core_open"]);
  // All of it happened before the window had the focus or a single frame.
  expect(await background(page)).toMatchObject({ frames: 0, focused: false });

  await showWindow(page);
  expect(await background(page)).toEqual({
    commands: ["ui_ready", "core_open"],
    frames: 1,
    waiting: 0,
    focused: true,
  });
  // The one connection is the one that feeds the window.
  await expect(page.locator("#projects")).toContainText(teamProject.name);
});

test("the smoke run of a window behind another one ends before the core starts", async ({
  page,
}) => {
  await openBehind(page, true);
  await expect
    .poll(async () => (await background(page)).commands)
    .toEqual(["ui_ready"]);
  expect(await background(page)).toMatchObject({ frames: 0, focused: false });

  await showWindow(page);
  expect((await background(page)).commands).toEqual(["ui_ready"]);
});
