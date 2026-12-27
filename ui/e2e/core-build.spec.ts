// ADE-10r: the desktop window's notice for a core of another build, in
// Russian at phone and desktop widths. The page stands in for the Tauri
// bridge (`core_open`, `core_send`, `desktop_build`): a small core answers
// hello, `core.status`, `events.subscribe` and `terminal.list`, so the
// window's real core source and top bar render the notice and the question.
import {
  expect,
  test,
  type Locator,
  type Page,
  type TestInfo,
} from "@playwright/test";
import type { Session_RestoreEntry } from "../src/ipc/wire.generated";

const own = "0.1.0-43+1f2e3d4c5b6a";
const old = "0.1.0-41+6d8f0a2c4e1b";
const folders = {
  initial: "/home/owner/project",
  next: "/home/owner/second",
};

interface FakeDesktop {
  own: string;
  old: string;
  /** What `terminal.list` reports; the snapshot reports none. */
  running: number;
  folders: { initial: string; next: string };
  unreadableProjects?: boolean;
  folderPicked?: string | null;
  folderPickerFails?: boolean;
  autostart?: "on" | "unavailable";
  skipFolderTrust?: boolean;
  restoreSummary?: Session_RestoreEntry[];
  /** An unsent line keeps the role as the window closes, and nothing reached it. */
  draft?: boolean;
  /** The core cannot store the stop: it has stopped nothing, and its agents run. */
  stopRefused?: boolean;
  shutdownProgress?: boolean;
  holdOpen?: boolean;
  previousCoreWait?: "startup" | "restart";
}

/** Runs in the page before its scripts: the desktop bridge and a core behind it. */
function fakeDesktop({
  own,
  old,
  running,
  folders,
  unreadableProjects,
  folderPicked,
  folderPickerFails,
  autostart,
  skipFolderTrust,
  restoreSummary,
  draft,
  stopRefused,
  shutdownProgress,
  holdOpen,
  previousCoreWait,
}: FakeDesktop) {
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
    skip_folder_trust: skipFolderTrust,
  };
  let root = folders.initial;
  let behavior = "keep";
  let screenReader: boolean | undefined;
  const closeCalls: string[] = [];
  let requestClose: ((message: unknown) => void) | undefined;
  let closeIndex = 0;
  let ev = 1;
  const terminal = (index: number) => ({
    id: `01a254bc-f780-7003-8003-5eed0000000${index}`,
    state: "running",
  });
  const results: Record<string, () => object> = {
    ...(autostart && {
      "core.autostart": () => ({ state: autostart }),
    }),
    "core.status": () => ({
      ...coreData,
      projects_root: root,
      close_behavior: behavior,
      restore_summary: restoreSummary,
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
    "core.prepare_window_close": () => {
      closeCalls.push("prepare");
      return {
        stopped: [],
        failures: [
          {
            role_id: epoch,
            project_id: epoch,
            title: "Fixture role",
            interrupted: !draft,
            reason: draft ? "draft_possible" : "not_idle",
          },
        ],
      };
    },
    "core.cancel_window_close": () => {
      closeCalls.push("cancel");
      return {};
    },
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
  Object.defineProperty(window, "ADE_FAKE_SCREEN_READER", {
    value: (enabled: boolean) => {
      screenReader = enabled;
    },
  });
  const restarts: string[] = [];
  let openedLater: (() => void) | undefined;
  let reportProgress: ((status: unknown) => void) | undefined;
  let progressIndex = 0;
  let previousCoreWaits = 0;
  let timeOutPreviousCore: (() => void) | undefined;

  const commands: Record<string, (args: unknown) => unknown> = {
    ui_ready: () => null,
    "plugin:dialog|open": (args) => {
      expectFolderDialog(args);
      if (folderPickerFails) throw new Error("System dialog could not open");
      return folderPicked;
    },
    list_repositories: (args) => {
      const { root: scanned } = args as { root: string };
      if (unreadableProjects && scanned === folders.initial) {
        return Promise.reject({
          code: "scan_failed",
          detail: "Permission denied (os error 13)",
        });
      }
      return scanned === folders.next
        ? [{ name: "gamma", path: `${folders.next}/gamma` }]
        : [];
    },
    desktop_build: () => ({ own, development: false, sibling: own }),
    core_close: () => null,
    window_watch_close: (args) => {
      const { channel: opened } = args as { channel: { id: number } };
      requestClose = callbacks.get(opened.id);
      return null;
    },
    window_close_response: (args) => {
      closeCalls.push(
        (args as { handled: boolean }).handled ? "ack" : "release",
      );
      return null;
    },
    window_finish_close: (args) => {
      closeCalls.push(
        (args as { stopCore: boolean }).stopCore ? "stop" : "keep",
      );
      return null;
    },
    core_restart: (args) => {
      restarts.push("restart");
      if (previousCoreWait === "restart") {
        const payload = encoder.encode(JSON.stringify({ reason: "eof" }));
        const message = new Uint8Array(payload.length + 1);
        message[0] = 0xff;
        message.set(payload, 1);
        channel?.({ index: index++, message });
        return Promise.reject({
          code: "core_unreachable",
          detail: "the old core did not exit",
        });
      }
      if (shutdownProgress) {
        const { progress } = args as { progress?: { id: number } };
        reportProgress = (status) =>
          progress &&
          callbacks.get(progress.id)?.({
            index: progressIndex++,
            message: status,
          });
        return new Promise(() => {});
      }
      return null;
    },
    core_open: (args) => {
      const { channel: opened } = args as { channel: { id: number } };
      channel = callbacks.get(opened.id);
      index = 0;
      if (
        previousCoreWait === "startup" ||
        (previousCoreWait === "restart" && restarts.length > 0)
      ) {
        const { waiting } = args as { waiting?: { id: number } };
        const announce = waiting && callbacks.get(waiting.id);
        announce?.({ index: 0, message: true });
        previousCoreWaits++;
        return new Promise<{ conn: number }>((_resolve, reject) => {
          timeOutPreviousCore = () => {
            announce?.({ index: 1, message: false });
            reject({
              code: "core_unreachable",
              cause: "previous_core",
              detail: "wait for the previous core did not finish within 45s",
            });
          };
        });
      }
      if (holdOpen) {
        const { waiting } = args as { waiting?: { id: number } };
        const announce = waiting && callbacks.get(waiting.id);
        announce?.({ index: 0, message: true });
        return new Promise<{ conn: number }>((resolve) => {
          openedLater = () => {
            announce?.({ index: 1, message: false });
            resolve({ conn: 1 });
          };
        });
      }
      return { conn: 1 };
    },
    core_send: (args) => {
      const body = args as Uint8Array;
      const frame = JSON.parse(decoder.decode(body.subarray(1))) as {
        t: string;
        id?: number;
        op?: string;
        args?: { path?: string; behavior?: string; id?: string };
      };
      if (frame.t === "hello")
        send({
          t: "welcome",
          protocol: 1,
          core,
          features: ["window_close"],
          limits,
          principal: { kind: "owner", via: "peer" },
          grants: [{ ops: ["*"], scope: { kind: "all" } }],
        });
      else if (frame.t === "req") {
        if (
          frame.op === "settings.get" &&
          frame.args?.id === "terminal_screen_reader"
        ) {
          send({
            t: "res",
            id: frame.id,
            ok: true,
            ev,
            result: {
              configured: screenReader !== undefined,
              value: screenReader ?? false,
            },
          });
          return null;
        }
        if (frame.op === "core.set_close_behavior" && frame.args?.behavior) {
          behavior = frame.args.behavior;
          send({ t: "res", id: frame.id, ok: true, ev, result: { behavior } });
          return null;
        }
        if (frame.op === "core.set_projects_root") {
          const path = frame.args?.path;
          if (path !== folders.next) {
            send({
              t: "res",
              id: frame.id,
              ok: false,
              ev,
              error: {
                code: "path_not_found",
                message: "The projects folder does not exist",
                retryable: false,
                admitted: false,
                details: { path },
              },
            });
            return null;
          }
          root = path;
          send({
            t: "evt",
            sub: 1,
            ev: ++ev,
            name: "core.updated",
            data: { ...coreData, projects_root: root },
          });
          send({
            t: "res",
            id: frame.id,
            ok: true,
            ev,
            result: { projects_root: root },
          });
          return null;
        }
        if (stopRefused && frame.op === "core.prepare_window_close") {
          closeCalls.push("prepare");
          send({
            t: "res",
            id: frame.id,
            ok: false,
            ev,
            error: {
              code: "internal",
              message: "The operation could not be completed",
              retryable: false,
              admitted: false,
              details: { incident: epoch, agents_running: true },
            },
          });
          return null;
        }
        const result = results[frame.op ?? ""];
        send(
          result
            ? { t: "res", id: frame.id, ok: true, ev, result: result() }
            : {
                t: "res",
                id: frame.id,
                ok: false,
                ev,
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
    ...(folderPicked !== undefined && { __ADE_DESKTOP__: { locale: "ru" } }),
    isTauri: true,
    ADE_FAKE_RESTARTS: restarts,
    ADE_FAKE_CLOSE_CALLS: closeCalls,
    ...(previousCoreWait && {
      ADE_FAKE_PREVIOUS_CORE_TIMEOUT: () => timeOutPreviousCore?.(),
      ADE_FAKE_PREVIOUS_CORE_WAITS: () => previousCoreWaits,
    }),
    ...(holdOpen && { ADE_FAKE_PREVIOUS_CORE_ENDED: () => openedLater?.() }),
    ...(shutdownProgress && {
      ADE_FAKE_SHUTDOWN_PROGRESS: (status: unknown) => reportProgress?.(status),
    }),
    ADE_FAKE_REQUEST_CLOSE: () =>
      requestClose?.({ index: closeIndex++, message: null }),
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

  function expectFolderDialog(args: unknown) {
    const { options } = args as {
      options: { directory: boolean; multiple: boolean };
    };
    if (!options.directory || options.multiple)
      throw new Error("Expected a single folder chooser");
  }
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

for (const locale of ["ru-RU", "en-US"]) {
  for (const viewport of [
    { width: 390, height: 844 },
    { width: 1024, height: 768 },
    { width: 1200, height: 800 },
    { width: 1440, height: 900 },
  ]) {
    test.describe(`Wizard and restore notices at ${viewport.width}px in ${locale}`, () => {
      test.use({ viewport, locale });

      test("the demo plan is a preview and Tab and Enter open restore notices", async ({
        page,
      }, info) => {
        const captureScreen = async (screen: string) => {
          const name = `ade-282-${locale}-${viewport.width}-${screen}`;
          if (viewport.width >= 1024)
            await expect(page.locator("#projects")).toBeVisible();
          if (viewport.width >= 1200)
            await expect(page.locator(".workspace > .sections")).toBeVisible();
          await capture(page, info, name);

          // At 1024px the sections rail is a modal drawer.
          if (viewport.width === 1024) {
            await page.locator(".topbar-menu").click();
            const drawer = page.locator(".drawer[open]");
            await expect(drawer).toBeVisible();
            await capture(page, info, `${name}-drawer`);
            await page.keyboard.press("Escape");
            await expect(drawer).toHaveCount(0);
          }
        };

        await page.goto("./?data=demo");
        await page
          .getByRole("button", { name: /^(New project|Новый проект)$/ })
          .click();
        const wizard = page.locator(".wizard");
        await wizard
          .getByRole("textbox", { name: /^(Project name|Название)$/ })
          .fill("Falcon");
        const next = wizard.getByRole("button", { name: /^(Next|Далее)$/ });
        for (let step = 0; step < 3; step++) await next.click();
        await expect(wizard.locator(".wizard-plan")).toBeVisible();
        await expect(
          wizard.getByRole("button", {
            name: /^(Yes, create|Да, создать)$/,
            includeHidden: true,
          }),
        ).toHaveCount(0);
        await expect(
          wizard.getByRole("button", { name: /^(Back|Назад)$/ }),
        ).toBeVisible();
        await captureScreen("wizard-plan");

        const restoredRole = locale === "ru-RU" ? "Разработка" : "Development";
        await page.addInitScript(fakeDesktop, {
          own,
          old: own,
          running: 0,
          folders,
          restoreSummary: [
            {
              role_id: "01a254bc-f780-7001-8001-5eed00000001",
              project_id: "01a254bc-f780-7002-8002-5eed00000002",
              terminal_id: "01a254bc-f780-7003-8003-5eed00000003",
              title: restoredRole,
              generation: 1,
              client: "codex",
              account_label: null,
              state: "interrupted",
            },
          ],
        } satisfies FakeDesktop);
        await page.goto("./?data=core");

        const topbar = page.locator(".topbar");
        const bell = topbar.getByRole("button", {
          name: /^(Notifications: unread|Уведомления: есть новые)$/,
        });
        const panel = page.getByRole("dialog", {
          name: /^(Notifications|Уведомления)$/,
        });
        await expect(bell).toBeVisible();
        await expect(panel).toBeHidden();
        await captureScreen("bell");
        await topbar
          .getByRole("button", { name: /^(Command palette|Палитра команд)$/ })
          .focus();
        await page.keyboard.press("Tab");
        await expect(bell).toBeFocused();
        await page.keyboard.press("Enter");
        await expect(panel).toBeVisible();
        await expect(
          panel.getByText(restoredRole, { exact: true }),
        ).toBeVisible();
      });
    });
  }
}

for (const { width, height } of [
  { width: 390, height: 844 },
  { width: 1440, height: 900 },
]) {
  test(`general settings shows the enabled folder trust switch at ${width}px`, async ({
    page,
  }, info) => {
    await page.addInitScript(fakeDesktop, {
      own,
      old: own,
      running: 0,
      folders,
      skipFolderTrust: true,
    });
    await page.setViewportSize({ width, height });
    await page.goto("./?section=settings&settings=general");

    const setting = page.getByRole("switch", {
      name: /^Пропускать вопрос о доверии к папкам проектов/,
    });
    await setting.scrollIntoViewIfNeeded();
    await expect(setting).toBeInViewport();
    await expect(setting).toBeEnabled();
    await expect(setting).toBeChecked();
    await capture(page, info, `settings-folder-trust-${width}`);
  });

  // What no width changes runs at one width.
  if (width === 390)
    test(
      `a fresh projects folder shows an empty scan at ${width}px`,
      { tag: "@nightly-webkit" },
      async ({ page }, info) => {
        await page.addInitScript(fakeDesktop, {
          own,
          old: own,
          running: 0,
          folders,
        });
        await page.setViewportSize({ width, height });
        await page.goto("./");

        const discovery = page.getByRole("region", {
          name: "Репозитории в папке проектов",
        });
        await expect(
          discovery.getByText(`В ${folders.initial} нет Git-репозиториев.`, {
            exact: false,
          }),
        ).toBeVisible();
        await expect(discovery.getByRole("alert")).toHaveCount(0);
        await capture(page, info, `ade-170-empty-${width}`);
      },
    );

  test(`an unreadable chosen projects folder shows one error at ${width}px`, async ({
    page,
  }, info) => {
    const chosen = { ...folders, initial: "/home/owner/old projects" };
    await page.addInitScript(fakeDesktop, {
      own,
      old: own,
      running: 0,
      folders: chosen,
      unreadableProjects: true,
    });
    await page.setViewportSize({ width, height });
    await page.goto("./");

    const discovery = page.getByRole("region", {
      name: "Репозитории в папке проектов",
    });
    const message = `Не удалось прочитать папку проектов ${chosen.initial}.`;
    await expect(discovery.getByRole("alert")).toHaveText(message);
    await expect(discovery.locator("p")).toHaveText([message]);
    const settings = discovery.getByRole("button", {
      name: "Открыть настройки",
    });
    await expect(settings).toBeVisible();
    expect(
      await page.evaluate(() => document.documentElement.scrollWidth),
    ).toBeLessThanOrEqual(width);
    await capture(page, info, `ade-170-unreadable-${width}`);

    await settings.click();
    const folder = page.getByRole("region", { name: "Папка проектов" });
    await expect(folder.getByRole("alert")).toHaveText(message);
    await expect(
      folder.getByRole("button", { name: "Изменить папку" }),
    ).toBeVisible();
  });

  test(`a core from another build is offered a restart that asks first at ${width}px`, async ({
    page,
  }, info) => {
    const exceptions: string[] = [];
    page.on("pageerror", (error) => exceptions.push(error.message));
    await page.addInitScript(fakeDesktop, { own, old, running: 2, folders });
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

test("settings keeps the saved projects folder on refusal and scans the accepted folder", async ({
  page,
}) => {
  await page.addInitScript(fakeDesktop, { own, old: own, running: 0, folders });
  await page.setViewportSize({ width: 390, height: 844 });
  await page.goto("./?section=settings&settings=folder");
  const settings = page.getByRole("region", { name: "Папка проектов" });
  await expect(
    settings.getByText(folders.initial, { exact: true }),
  ).toBeVisible();
  await settings.getByRole("button", { name: "Изменить папку" }).click();
  const input = settings.getByRole("textbox", {
    name: "Абсолютный путь к папке",
  });
  await expect(input).toHaveValue(folders.initial);
  await input.fill(`${folders.initial}/missing`);
  await settings.getByRole("button", { name: "Сохранить папку" }).click();
  await expect(settings.getByRole("alert")).toHaveText("Папка не найдена");
  await expect(
    settings.getByText(folders.initial, { exact: true }),
  ).toBeVisible();
  await expect(settings.getByText("gamma", { exact: true })).toHaveCount(0);

  await input.fill(folders.next);
  await settings.getByRole("button", { name: "Сохранить папку" }).click();
  await expect(
    settings.getByRole("status").filter({ hasText: "Папка проектов изменена" }),
  ).toBeVisible();
  await expect(settings.getByText(folders.next, { exact: true })).toBeVisible();
  await expect(
    settings.getByRole("button", { name: "Добавить gamma в adehq" }),
  ).toBeVisible();
  expect(
    await page.evaluate(() => document.documentElement.scrollWidth),
  ).toBeLessThanOrEqual(390);
});

test.describe("native folder chooser", () => {
  test.use({ locale: "ru-RU", viewport: { width: 800, height: 600 } });

  test("fills the projects folder draft @chromium", async ({ page }) => {
    await page.addInitScript(fakeDesktop, {
      own,
      old: own,
      running: 0,
      folders,
      folderPicked: folders.next,
    });
    await page.goto("./?section=settings&settings=folder");
    const settings = page.getByRole("region", { name: "Папка проектов" });
    await settings.getByRole("button", { name: "Изменить папку" }).click();
    await settings.getByRole("button", { name: "Выбрать…" }).click();
    await expect(settings.getByRole("textbox")).toHaveValue(folders.next);
    await expect(settings.locator("[data-projects-root]")).toHaveText(
      folders.initial,
    );
  });

  test("fills the manual project folder @chromium", async ({ page }) => {
    await page.addInitScript(fakeDesktop, {
      own,
      old: own,
      running: 0,
      folders,
      folderPicked: folders.next,
    });
    await page.goto("./");
    await page
      .getByRole("button", { name: "Добавить существующий", exact: true })
      .click();
    const dialog = page.getByRole("dialog", { name: "Добавить существующий" });
    await dialog.getByRole("button", { name: "Выбрать…" }).click();
    await expect(dialog.getByRole("textbox")).toHaveValue(folders.next);
  });

  test("closing the chooser preserves the typed path @chromium", async ({
    page,
  }) => {
    await page.addInitScript(fakeDesktop, {
      own,
      old: own,
      running: 0,
      folders,
      folderPicked: null,
    });
    await page.goto("./?section=settings&settings=folder");
    const settings = page.getByRole("region", { name: "Папка проектов" });
    await settings.getByRole("button", { name: "Изменить папку" }).click();
    const input = settings.getByRole("textbox");
    await input.fill(`${folders.initial}/typed draft`);
    const choose = settings.getByRole("button", { name: "Выбрать…" });
    await choose.click();
    await expect(choose).toBeEnabled();
    await expect(input).toHaveValue(`${folders.initial}/typed draft`);
  });

  test("a folder chooser failure is shown by the path field @chromium", async ({
    page,
  }) => {
    await page.addInitScript(fakeDesktop, {
      own,
      old: own,
      running: 0,
      folders,
      folderPicked: null,
      folderPickerFails: true,
    });
    await page.goto("./?section=settings&settings=folder");
    const settings = page.getByRole("region", { name: "Папка проектов" });
    await settings.getByRole("button", { name: "Изменить папку" }).click();
    await settings.getByRole("button", { name: "Выбрать…" }).click();
    await expect(settings.getByRole("alert")).toHaveText(
      "Не удалось открыть окно выбора файла.",
    );
    await expect(settings.getByRole("textbox")).toHaveValue(folders.initial);
  });
});

test.describe("start at login with an older core", () => {
  test.use({ locale: "ru-RU", viewport: { width: 800, height: 600 } });

  test("points to the header restart when the older core answers unavailable @chromium", async ({
    page,
  }) => {
    await page.addInitScript(fakeDesktop, {
      own,
      old,
      running: 0,
      folders,
      autostart: "unavailable" as const,
    });
    await page.goto("./?section=settings&settings=general");
    await expect(
      page.getByRole("button", { name: "Перезапустить ядро", exact: true }),
    ).toBeVisible();
    const setting = page.locator(".start-at-login-settings");
    await expect(setting.getByRole("switch")).toBeDisabled();
    await expect(setting.getByRole("status")).toHaveText(
      "Ядро от другой сборки. Нажмите «Перезапустить ядро» вверху окна.",
    );
  });
});

test.describe("phone settings layout", () => {
  test.use({ viewport: { width: 390, height: 844 }, locale: "ru-RU" });

  test("start at login and the settings sections fit @webkit", async ({
    page,
  }, info) => {
    await page.addInitScript(fakeDesktop, {
      own,
      old: own,
      running: 0,
      folders,
      autostart: "on" as const,
    });
    await page.addInitScript(() =>
      localStorage.setItem("ade.ui.developer.v1", "true"),
    );
    await page.goto("./?section=settings&settings=general");
    const row = page.locator(".start-at-login-settings");
    await expect(
      row.getByRole("switch", {
        name: /^Запускать при входе в систему/,
      }),
    ).toBeChecked();
    expect(
      await row.evaluate((element) => {
        const { left, right } = element.getBoundingClientRect();
        return (
          left >= 0 &&
          right <= window.innerWidth &&
          element.scrollWidth <= element.clientWidth
        );
      }),
      "start at login fits the phone",
    ).toBe(true);
    await capture(page, info, "ade-768-phone-settings-general");

    for (const id of [
      "accounts",
      "notifications",
      "access",
      "cli",
      "folder",
      "developer",
    ]) {
      await page.locator(".settings-back").click();
      await page.locator(`[data-settings-section="${id}"]`).click();
      const section = page.locator(`[data-settings="${id}"]`);
      await expect(section).toBeVisible();
      expect(
        await section.evaluate((element) => {
          const { left, right } = element.getBoundingClientRect();
          return (
            left >= 0 &&
            right <= window.innerWidth &&
            element.scrollWidth <= element.clientWidth + 1
          );
        }),
        `${id} fits its column`,
      ).toBe(true);
    }
  });
});

test("desktop close remembers the choice and restores stopped roles when the window stays open", async ({
  page,
}) => {
  await page.addInitScript(fakeDesktop, { own, old: own, running: 0, folders });
  await page.goto("./?section=settings&settings=general");
  const choices = page.getByRole("radiogroup", { name: "При закрытии окна" });
  await expect(choices.getByRole("radio")).toHaveCount(3);
  await expect(
    choices.getByRole("radio", { name: "Оставить агентов работать" }),
  ).toBeChecked();
  const ask = choices.getByRole("radio", { name: "Спрашивать каждый раз" });
  await ask.check();

  const close = () =>
    page.evaluate(() => {
      (
        window as unknown as { ADE_FAKE_REQUEST_CLOSE: () => void }
      ).ADE_FAKE_REQUEST_CLOSE();
    });
  const dialog = page.getByRole("dialog", { name: "При закрытии окна" });
  const remember = dialog.getByRole("switch", { name: "Запомнить выбор" });
  await close();
  await remember.check();
  await dialog.getByRole("button", { name: "Отменить закрытие окна" }).click();
  await expect(dialog).toBeHidden();
  await expect(ask).toBeChecked();

  await close();
  await expect(remember).not.toBeChecked();
  await remember.check();
  await page.keyboard.press("Escape");
  await expect(dialog).toBeHidden();
  await expect(ask).toBeChecked();

  await close();
  await remember.check();
  await dialog.getByRole("button", { name: "Остановить всех агентов" }).click();
  await expect(dialog.getByText("Fixture role")).toBeVisible();
  await expect(
    dialog.getByText("Отправлена команда прервать работу"),
  ).toBeVisible();
  await dialog.getByRole("button", { name: "Оставить работать" }).click();
  await expect(dialog).toBeHidden();
  await expect(
    choices.getByRole("radio", { name: "Остановить всех агентов" }),
  ).toBeChecked();

  await close();
  await expect(dialog.getByText("Fixture role")).toBeVisible();
  await dialog.getByRole("button", { name: "Закрыть всё равно" }).click();
  await expect
    .poll(() =>
      page.evaluate(
        () =>
          (window as unknown as { ADE_FAKE_CLOSE_CALLS: string[] })
            .ADE_FAKE_CLOSE_CALLS,
      ),
    )
    .toEqual([
      "ack",
      "release",
      "ack",
      "release",
      "ack",
      "prepare",
      "cancel",
      "release",
      "ack",
      "prepare",
      "stop",
    ]);
});

for (const { width, height } of [
  { width: 390, height: 844 },
  { width: 1440, height: 900 },
])
  test(`closing the window names a role with a line that may be unsent at ${width}px`, async ({
    page,
  }, info) => {
    await page.addInitScript(fakeDesktop, {
      own,
      old: own,
      running: 1,
      folders,
      draft: true,
    });
    await page.setViewportSize({ width, height });
    await page.goto("./?section=settings&settings=general");
    await page
      .getByRole("radio", { name: "Спрашивать каждый раз" })
      .first()
      .check();
    await page.evaluate(() => {
      (
        window as unknown as { ADE_FAKE_REQUEST_CLOSE: () => void }
      ).ADE_FAKE_REQUEST_CLOSE();
    });
    const dialog = page.getByRole("dialog", { name: "При закрытии окна" });
    await dialog
      .getByRole("button", { name: "Остановить всех агентов" })
      .click();
    await expect(dialog.getByRole("alert")).toHaveText(
      "Эти агенты не остановлены.",
    );
    await expect(dialog.getByRole("listitem")).toHaveText(
      "Fixture role · Возможно, неотправленный текст в терминале",
    );
    expect(
      await page.evaluate(() => document.documentElement.scrollWidth),
    ).toBeLessThanOrEqual(width);
    await capture(page, info, `ade-531-window-close-ru-${width}`);
  });

test(
  "a window that could not stop the agents says that they work and stays open on request",
  { tag: "@chromium" },
  async ({ page }, info) => {
    await page.addInitScript(fakeDesktop, {
      own,
      old: own,
      running: 1,
      folders,
      stopRefused: true,
    });
    await page.setViewportSize({ width: 1440, height: 900 });
    await page.goto("./?section=settings&settings=general");
    await page
      .getByRole("radio", { name: "Спрашивать каждый раз" })
      .first()
      .check();
    const dialog = page.getByRole("dialog", { name: "При закрытии окна" });
    const close = async () => {
      await page.evaluate(() => {
        (
          window as unknown as { ADE_FAKE_REQUEST_CLOSE: () => void }
        ).ADE_FAKE_REQUEST_CLOSE();
      });
      await dialog
        .getByRole("button", { name: "Остановить всех агентов" })
        .click();
      await expect(dialog.getByRole("alert")).toHaveText(
        "Не удалось остановить агентов. Они продолжают работать.",
      );
    };
    const calls = () =>
      page.evaluate(
        () =>
          (window as unknown as { ADE_FAKE_CLOSE_CALLS: string[] })
            .ADE_FAKE_CLOSE_CALLS,
      );

    await close();
    await expect(dialog.getByRole("button")).toHaveText([
      "Не закрывать окно",
      "Закрыть, не останавливая агентов",
    ]);
    await capture(page, info, "ade-739-agents-go-on-ru-1440");
    await dialog.getByRole("button", { name: "Не закрывать окно" }).click();
    await expect(dialog).toBeHidden();
    expect(await calls()).toEqual(["ack", "prepare", "release"]);

    await close();
    await dialog
      .getByRole("button", { name: "Закрыть, не останавливая агентов" })
      .click();
    await expect
      .poll(calls)
      .toEqual(["ack", "prepare", "release", "ack", "prepare", "keep"]);
  },
);

test(
  "Settings reflects the core's screen-reader preference without reloading",
  { tag: "@nightly-webkit" },
  async ({ page }) => {
    await page.addInitScript(fakeDesktop, {
      own,
      old: own,
      running: 0,
      folders,
    });
    await page.goto("./?section=settings&settings=general");
    const mode = page.locator(".terminal-screen-reader input");
    await expect(mode).not.toBeChecked();
    await expect(
      page.locator(".terminal-screen-reader .muted"),
    ).not.toBeEmpty();
    await page.evaluate(() => {
      (
        window as unknown as {
          ADE_FAKE_SCREEN_READER: (enabled: boolean) => void;
        }
      ).ADE_FAKE_SCREEN_READER(true);
    });
    await expect(mode).toBeChecked();
  },
);

async function expectWaitBelowHeaderControls(
  status: Locator,
  hasBell: boolean,
) {
  const { withWait, withoutWait, messageTop } = await status.evaluate(
    async (message, hasBell) => {
      await document.fonts.ready;
      const notice = message.closest<HTMLElement>(".topbar-demo");
      const header = message.closest(".topbar");
      const search = header?.querySelector(".topbar-search-field");
      const action = header?.querySelector(
        hasBell ? ".topbar-bell" : ".topbar-actions > button",
      );
      if (!notice || !search || !action)
        throw new Error("Missing header controls");
      const measure = () => {
        const field = search.getBoundingClientRect();
        const button = action.getBoundingClientRect();
        return {
          searchWidth: field.width,
          searchTop: field.top,
          searchBottom: field.bottom,
          buttonTop: button.top,
        };
      };
      const withWait = measure();
      const messageTop = message.getBoundingClientRect().top;
      // Measure the same header with just its status row absent.
      const display = notice.style.display;
      try {
        notice.style.display = "none";
        return { withWait, withoutWait: measure(), messageTop };
      } finally {
        notice.style.display = display;
      }
    },
    hasBell,
  );
  expect(withWait.searchWidth).toBeGreaterThan(0);
  expect(withWait).toEqual(withoutWait);
  expect(withWait.buttonTop).toBe(withWait.searchTop);
  expect(messageTop).toBeGreaterThanOrEqual(withWait.searchBottom);
}

test("ADE-971 startup explains the previous adehq wait @webkit", async ({
  page,
}, info) => {
  await page.addInitScript(fakeDesktop, {
    own,
    old,
    running: 0,
    folders,
    holdOpen: true,
  });
  await page.setViewportSize({ width: 800, height: 600 });
  await page.goto("./");
  const waiting = page.getByText(
    "adehq ещё закрывается после прошлого запуска.",
  );
  await expect(waiting).toBeVisible();
  await expectWaitBelowHeaderControls(waiting, false);
  await capture(page, info, "ade-971-waiting-start-ru-800");
  await page.evaluate(() => {
    const ended = Reflect.get(
      window,
      "ADE_FAKE_PREVIOUS_CORE_ENDED",
    ) as () => void;
    ended();
  });
  await expect(waiting).toBeHidden();
  await expect(page.locator('[data-core="other-build"]')).toBeVisible();
});

test("the wait for the last adehq stands as one text of two sentences @webkit", async ({
  page,
}) => {
  await page.addInitScript(fakeDesktop, {
    own,
    old,
    running: 0,
    folders,
    holdOpen: true,
  });
  await page.setViewportSize({ width: 1024, height: 768 });
  await page.goto("./");
  const strip = page.locator('[data-core="waiting-for-previous"]');
  await expect(strip).toHaveText(
    "adehq ещё закрывается после прошлого запуска.Это займёт до минуты, потом он откроется сам.",
  );
  // The words and not their boxes: a box that grows keeps its distance while the words drift apart.
  const words = await strip.locator("p").evaluateAll((sentences) =>
    sentences.map((sentence) => {
      const range = document.createRange();
      range.selectNodeContents(sentence);
      const lines = [...range.getClientRects()];
      return {
        lines: lines.length,
        top: lines[0]?.top,
        left: lines[0]?.left ?? 0,
        right: lines.at(-1)?.right ?? 0,
      };
    }),
  );
  const [first, second] = words;
  if (!first || !second) throw new Error("Missing sentences");
  expect([first.lines, second.lines]).toEqual([1, 1]);
  expect(second.top).toBe(first.top);
  // The gap of --space-4 between them, and none that grows with the window.
  expect(second.left - first.right).toBeCloseTo(16, 0);
});

test.describe("ADE-971 update", () => {
  test.use({ locale: "en-US", viewport: { width: 1200, height: 800 } });

  test("names the held client while the window waits @webkit", async ({
    page: window,
  }, info) => {
    await window.addInitScript(fakeDesktop, {
      own,
      old,
      running: 0,
      folders,
      shutdownProgress: true,
      restoreSummary: [
        {
          role_id: "01a254bc-f780-7001-8001-5eed00000001",
          project_id: "01a254bc-f780-7002-8002-5eed00000002",
          terminal_id: "01a254bc-f780-7003-8003-5eed00000003",
          title: "Development",
          generation: 1,
          client: "codex",
          account_label: null,
          state: "interrupted",
        },
      ],
    } satisfies FakeDesktop);
    await window.goto("./");
    await expect(window.locator(".topbar-bell")).toBeVisible();
    const notice = window.locator('[data-core="other-build"]');
    await notice.getByRole("button", { name: "Restart core" }).click();
    await notice.getByRole("button", { name: "Yes, restart" }).click();
    const restarts = () =>
      window.evaluate(() =>
        Reflect.get(globalThis.window, "ADE_FAKE_RESTARTS"),
      );
    await expect.poll(restarts).toEqual(["restart"]);

    const progress = (status: { held_client?: string }) =>
      window.evaluate((status) => {
        const update = Reflect.get(
          globalThis.window,
          "ADE_FAKE_SHUTDOWN_PROGRESS",
        ) as (value: { held_client?: string }) => void;
        update(status);
      }, status);
    const waiting = window.locator('[data-core="restarting"]');
    await progress({ held_client: "claude_code" });
    await expect(waiting).toHaveText(
      "The agents have stopped. Waiting for Claude Code to finish checking sign-in. This can take up to 35 seconds.",
    );
    await expectWaitBelowHeaderControls(waiting, true);
    await capture(window, info, "ade-971-update-en-1200");
    await progress({ held_client: "codex" });
    await expect(waiting).toContainText("Codex");
    await progress({ held_client: "unknown" });
    await expect(waiting).toHaveText(
      "The agents have stopped. Waiting for the core to close…",
    );
  });
});

const previousCoreWaits = (page: Page) =>
  page.evaluate(() => {
    const waits = Reflect.get(
      window,
      "ADE_FAKE_PREVIOUS_CORE_WAITS",
    ) as () => number;
    return waits();
  });

test("ADE-971 retry keeps the previous core timeout visible @webkit", async ({
  page,
}) => {
  await page.addInitScript(fakeDesktop, {
    own,
    old,
    running: 0,
    folders,
    previousCoreWait: "startup",
  } satisfies FakeDesktop);
  await page.clock.install();
  await page.goto("./");
  const waiting = page.locator('[data-core="waiting-for-previous"]');
  await expect(waiting).toBeVisible();
  const now = await page.evaluate(() => Date.now());
  await page.clock.pauseAt(now + 5_000);
  await page.evaluate(() => {
    const fail = Reflect.get(
      window,
      "ADE_FAKE_PREVIOUS_CORE_TIMEOUT",
    ) as () => void;
    fail();
  });

  const failure = page.locator(
    '[data-core="failed"][data-cause="previous_core"]',
  );
  const reason = failure.getByText("Прежнее ядро adehq ещё закрывается.");
  const guidance = failure.getByText(
    "Подождите минуту. Если не проходит, перезагрузите компьютер.",
  );
  const retry = failure.getByRole("button", { name: "Повторить сейчас" });
  await expect(reason).toBeVisible();
  await expect(guidance).toBeVisible();
  await expect(retry).toBeEnabled();

  await page.clock.runFor(1_000);
  await expect.poll(() => previousCoreWaits(page)).toBe(2);
  await expect(
    retry,
    "Retry stays visible during the next native wait",
  ).toBeVisible();
  await expect(reason).toBeVisible();
  await expect(guidance).toBeVisible();
  await expect(failure.getByText("Пробуем ещё раз…")).toBeVisible();
  await expect(waiting).toBeHidden();
});

test("ADE-971 retry keeps the restart failure visible @webkit", async ({
  page,
}) => {
  await page.addInitScript(fakeDesktop, {
    own,
    old,
    running: 0,
    folders,
    previousCoreWait: "restart",
  } satisfies FakeDesktop);
  await page.goto("./");
  const notice = page.locator('[data-core="other-build"]');
  await notice.getByRole("button", { name: "Перезапустить ядро" }).click();
  await notice.getByRole("button", { name: "Да, перезапустить" }).click();

  await expect.poll(() => previousCoreWaits(page)).toBe(1);
  const failure = page.locator('[data-core="restart-failed"]');
  await expect(
    failure.getByRole("button", { name: "Подключиться снова" }),
    "Reconnect stays visible during the next native wait",
  ).toBeVisible();
  await expect(failure.getByText("Ядро не перезапустилось.")).toBeVisible();
  await expect(page.locator('[data-core="waiting-for-previous"]')).toBeHidden();
});
