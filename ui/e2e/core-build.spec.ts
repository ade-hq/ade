// ADE-10r: the desktop window's notice for a core of another build, in
// Russian at phone and desktop widths. The page stands in for the Tauri
// bridge (`core_open`, `core_send`, `desktop_build`): a small core answers
// hello, `core.status`, `events.subscribe` and `terminal.list`, so the
// window's real core source and top bar render the notice and the question.
import { expect, test, type Page, type TestInfo } from "@playwright/test";

const own = "0.1.0-43+1f2e3d4c5b6a";
const old = "0.1.0-41+6d8f0a2c4e1b";

interface FakeDesktop {
  own: string;
  old: string;
  /** What `terminal.list` reports; the snapshot reports none. */
  running: number;
}

/** Runs in the page before its scripts: the desktop bridge and a core behind it. */
function fakeDesktop({ own, old, running }: FakeDesktop) {
  const at = "2026-12-09T03:00:00.000Z";
  const epoch = "01a254bc-f780-7000-8000-5eed00000000";
  const limits = {
    max_frame_bytes: 4_194_304,
    max_inflight: 64,
    max_input_bytes: 65_536,
    input_queue_bytes: 1_048_576,
    max_snapshot_bytes: 2_097_152,
    journal_events: 10_000,
    journal_ms: 600_000,
    max_sub_pending: 2_000,
    max_outbound_bytes: 16_777_216,
    hello_timeout_ms: 5_000,
  };
  const core = {
    version: "0.1.0",
    build: old,
    instance_id: epoch,
    boot: "e2e",
    state: "ready",
    started_at: at,
  };
  const coreData = {
    core,
    store: {
      state: "ok",
      schema_version: 2,
      path: "/home/owner/.local/state/ade/ade.sqlite3",
      last_backup: null,
      last_backup_missing: false,
    },
    git: { available: true, version: "2.53.0" },
    environment: { source: "login_shell", warning: null, read_at: at },
  };
  const terminal = (index: number) => ({
    id: `01a254bc-f780-7003-8003-5eed0000000${index}`,
    state: "running",
  });
  const results: Record<string, () => object> = {
    "core.status": () => ({
      ...coreData,
      projects_root: "/home/owner/project",
      limits,
    }),
    "events.subscribe": () => ({
      sub: 1,
      cursor: { epoch, ev: 1 },
      snapshot: {
        core: coreData,
        projects: [],
        worktrees: [],
        terminals: [],
        operations: [],
      },
    }),
    "events.unsubscribe": () => ({ sub: 1 }),
    "terminal.list": () => ({
      terminals: Array.from({ length: running }, (_, index) => terminal(index)),
    }),
  };

  const callbacks = new Map<number, (message: unknown) => void>();
  let nextCallback = 1;
  let channel: ((message: unknown) => void) | undefined;
  let index = 0;
  const encoder = new TextEncoder();
  const decoder = new TextDecoder();
  const send = (frame: object) => {
    const payload = encoder.encode(JSON.stringify(frame));
    const message = new Uint8Array(payload.length + 1);
    message.set(payload, 1);
    channel?.({ index: index++, message });
  };
  const restarts: string[] = [];

  const commands: Record<string, (args: unknown) => unknown> = {
    ui_ready: () => null,
    list_repositories: () => [],
    desktop_build: () => ({ own, development: false, sibling: own }),
    core_close: () => null,
    core_restart: () => {
      restarts.push("restart");
      return null;
    },
    core_open: (args) => {
      const { channel: opened } = args as { channel: { id: number } };
      channel = callbacks.get(opened.id);
      index = 0;
      return { conn: 1 };
    },
    core_send: (args) => {
      const body = args as Uint8Array;
      const frame = JSON.parse(decoder.decode(body.subarray(1))) as {
        t: string;
        id?: number;
        op?: string;
      };
      if (frame.t === "hello")
        send({
          t: "welcome",
          protocol: 1,
          core,
          features: [],
          limits,
          principal: { kind: "owner", via: "peer" },
          grants: [{ ops: ["*"], scope: { kind: "all" } }],
        });
      else if (frame.t === "req") {
        const result = results[frame.op ?? ""];
        send(
          result
            ? { t: "res", id: frame.id, ok: true, ev: 1, result: result() }
            : {
                t: "res",
                id: frame.id,
                ok: false,
                ev: 1,
                error: {
                  code: "unsupported",
                  message: `${frame.op} is not part of this page`,
                  retryable: false,
                  admitted: false,
                  details: {},
                },
              },
        );
      }
      return null;
    },
  };

  Object.assign(window, {
    isTauri: true,
    ADE_FAKE_RESTARTS: restarts,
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
        const handler = commands[command];
        if (!handler) throw new Error(`unknown command ${command}`);
        return handler(args);
      },
    },
  });
}

async function capture(page: Page, info: TestInfo, name: string) {
  await page.evaluate(async () => {
    await document.fonts.ready;
  });
  await page.screenshot({
    path: info.outputPath(`${info.project.name}-${name}.png`),
    fullPage: true,
    animations: "disabled",
  });
}

for (const { width, height } of [
  { width: 390, height: 844 },
  { width: 1440, height: 900 },
]) {
  test(`a core from another build is offered a restart that asks first at ${width}px`, async ({
    page,
  }, info) => {
    const exceptions: string[] = [];
    page.on("pageerror", (error) => exceptions.push(error.message));
    await page.addInitScript(fakeDesktop, { own, old, running: 2 });
    await page.setViewportSize({ width, height });
    await page.goto("./");

    const notice = page.locator('[data-core="other-build"]');
    await expect(notice).toContainText("Ядро adehq осталось от другой сборки.");
    await expect(notice).toContainText(`Окно: ${own}, ядро: ${old}.`);
    const restart = notice.getByRole("button", { name: "Перезапустить ядро" });
    await expect(restart).toBeVisible();
    await capture(page, info, `core-build-notice-${width}`);

    await restart.click();
    const question = notice.getByRole("alert");
    // The snapshot had no terminals: the count comes from the core at the click.
    await expect(question).toContainText("Сейчас в ядре 2 терминала работают.");
    await expect(question).toContainText("Перезапуск закроет все терминалы");
    await expect(
      question.getByRole("button", { name: "Да, перезапустить" }),
    ).toBeVisible();
    await expect(
      question.getByRole("button", { name: "Отмена" }),
    ).toBeVisible();
    await capture(page, info, `core-build-confirm-${width}`);

    expect(
      await page.evaluate(() => Reflect.get(window, "ADE_FAKE_RESTARTS")),
    ).toEqual([]);
    expect(
      await page.evaluate(() => document.documentElement.scrollWidth),
    ).toBeLessThanOrEqual(width);
    expect(exceptions).toEqual([]);
  });
}
