import { expect, test, type Locator, type Page } from "@playwright/test";
import type { DailyCopy } from "../src/core/daily-backups";
import { fixtureWelcome } from "../src/ipc/fake/core";
import type { ClientFrame } from "../src/ipc/wire";
import type { Wire } from "../src/ipc/wire.generated";
import { addCoreBridge, shot, type FixtureBuild } from "./support/core-build";
import { teamProject } from "./support/control-core";

const newer = { id: "fixture-copy-a", date: "2026-12-20", schema: 27 };
const older = { id: "fixture-copy-b", date: "2026-12-18", schema: 26 };
const interrupted = {
  id: "fixture-pending-only",
  date: "2026-12-17",
  schema: 26,
};
const empty = { status: "ready", choices: [] };
const ready = { status: "ready", choices: [newer, older] };
const pending = { status: "pending", choices: [interrupted] };

type FixtureReply = { status: string; choices: DailyCopy[] };
type BackupCall = { command: string; args: unknown };
type FixtureConnection = "online" | "degraded" | "offline";
type Setup = FixtureBuild & {
  lang: "en" | "ru";
  mode: "desktop" | "windows" | "phone" | "browser";
  connection: FixtureConnection;
  replies: Record<string, (FixtureReply | "hold" | "reject")[]>;
  welcome: Wire["welcome"];
  project: typeof teamProject;
};

declare global {
  interface Window {
    ADE_TEST_DAILY: {
      calls: BackupCall[];
      finish: (reply: FixtureReply) => void;
      connect: (mode: FixtureConnection | "replacement") => void;
      coreRequests: string[];
    };
  }
}

function fakeDesktop(setup: Setup) {
  const { mode, welcome, project } = setup;
  let connection = setup.connection;
  let instance = welcome.core.instance_id;
  let finish: ((reply: FixtureReply) => void) | undefined;
  let disconnect: (() => void) | undefined;
  const coreRequests: string[] = [];
  const calls: BackupCall[] = [];
  localStorage.setItem("ade.ui.language.v1", setup.lang);

  window.ADE_TEST_DAILY = {
    calls,
    coreRequests,
    finish: (reply) => {
      if (!finish) throw new Error("No deferred fake reply");
      const send = finish;
      finish = undefined;
      send(reply);
    },
    connect(next) {
      connection = next === "replacement" ? "online" : next;
      if (next === "replacement")
        instance = "01a254bc-f780-7000-8000-5eed00000050";
      disconnect?.();
    },
  };

  function receive(payload: string, send: (frame: object) => void) {
    const frame = JSON.parse(payload) as ClientFrame;
    const degraded = connection === "degraded";
    const core = {
      ...welcome.core,
      instance_id: instance,
      build: setup.build,
      state: degraded ? "degraded" : welcome.core.state,
    };
    const status = {
      core,
      store: {
        state: degraded ? "unavailable" : "ok",
        schema_version: 27,
        last_backup: null,
      },
      projects_root: "/fixture",
      git: { available: true, version: null },
      environment: { source: "inherited", warning: null },
      limits: welcome.limits,
    };
    if (frame.t === "hello") {
      send({
        ...welcome,
        core,
        principal:
          mode === "phone"
            ? { kind: "phone", via: "phone-session" }
            : welcome.principal,
      });
      return;
    }
    if (frame.t !== "req") return;
    coreRequests.push(frame.op);
    const response = { t: "res", id: frame.id, ev: 1 };
    switch (frame.op) {
      case "core.status":
        send({ ...response, ok: true, result: status });
        break;
      case "events.subscribe":
        send({
          ...response,
          ok: true,
          result: {
            sub: 1,
            cursor: { epoch: instance, ev: 1 },
            snapshot: {
              core: status,
              projects: [project],
              worktrees: [],
              terminals: [],
              operations: [],
            },
          },
        });
        break;
      case "project.list":
        send({
          ...response,
          ok: true,
          result: { projects: [project], creations: [] },
        });
        break;
      default:
        send({
          ...response,
          ok: false,
          error: {
            code: "permission_denied",
            message: "fixture refusal",
            details: {},
            retryable: false,
            admitted: false,
          },
        });
    }
  }

  if (mode === "phone") {
    localStorage.setItem("ade.lan.device.v1", "synthetic-phone-token");
    class Socket {
      static OPEN = 1;
      readyState = 0;
      protocol = "ade-core.1";
      onopen?: () => void;
      onmessage?: (event: { data: string }) => void;
      onclose?: (event: { code: number }) => void;

      constructor() {
        queueMicrotask(() => {
          this.readyState = Socket.OPEN;
          this.onopen?.();
        });
      }

      send(payload: string) {
        receive(payload, (frame) =>
          this.onmessage?.({ data: JSON.stringify(frame) }),
        );
      }

      close() {
        this.readyState = 3;
        this.onclose?.({ code: 1006 });
      }
    }
    Object.assign(window, { WebSocket: Socket });
  }

  if (mode === "browser" || mode === "phone") {
    Object.assign(window, {
      __TAURI_INTERNALS__: {
        invoke(command: string, args: unknown) {
          calls.push({ command, args });
          throw new Error("Unexpected bridge invocation");
        },
      },
    });
    return;
  }

  const callbacks = new Map<number, (message: unknown) => void>();
  let nextCallback = 1;
  let index = 0;
  let channel: ((message: unknown) => void) | undefined;
  const send = (frame: object, type = 0) => {
    const body = new TextEncoder().encode(JSON.stringify(frame));
    const bytes = new Uint8Array(body.length + 1);
    bytes[0] = type;
    bytes.set(body, 1);
    channel?.({ message: bytes, index: index++ });
  };
  Object.assign(window, {
    isTauri: true,
    __ADE_DESKTOP__: {
      locale: setup.lang,
      ownFrame: false,
      editorSupported: true,
    },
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
        if (command === "desktop_build") return setup.desktop;
        if (command === "editor_options") return [];
        if (command === "core_open") {
          if (connection === "offline")
            throw new Error("Fixture endpoint unavailable");
          const { channel: opened } = args as { channel: { id: number } };
          channel = callbacks.get(opened.id);
          index = 0;
          disconnect = () => send({ reason: "core_stopped" }, 0xff);
          return { conn: 1 };
        }
        if (command === "core_send") {
          receive(
            new TextDecoder().decode((args as Uint8Array).subarray(1)),
            send,
          );
          return null;
        }
        if (command.startsWith("daily_backup_") || command === "core_restart") {
          calls.push({ command, args });
          const result = setup.replies[command]?.shift();
          if (result === "hold")
            return new Promise<FixtureReply>((resolve) => (finish = resolve));
          if (result === "reject")
            throw new Error("/fixture/private-store-path");
          if (result) return result;
          if (mode === "windows") return { status: "unsupported", choices: [] };
          return { status: "failed", choices: [] };
        }
        return null;
      },
    },
  });
}

async function install(
  page: Page,
  options: Partial<
    Omit<Setup, keyof FixtureBuild | "welcome" | "project">
  > = {},
) {
  if (options.mode === "phone") {
    await page.route("**/*", async (route) => {
      if (route.request().resourceType() !== "document")
        return route.fallback();
      const response = await route.fetch();
      await route.fulfill({
        response,
        body: (await response.text()).replace(
          "<head>",
          '<head><meta name="ade-core" content="lan">',
        ),
      });
    });
  }
  await addCoreBridge(page, fakeDesktop, {
    welcome: fixtureWelcome,
    project: teamProject,
    lang: "en",
    mode: "desktop",
    connection: "online",
    replies: { daily_backup_status: [empty] },
    ...options,
  });
  await page.goto("/");
  await expect(page.locator("[data-ui-ready]")).toBeVisible();
}

async function navigate(page: Page, section: "settings" | "projects") {
  const menu = page.locator(".topbar-menu");
  if (await menu.isVisible()) await menu.click();
  const link =
    section === "settings"
      ? '.sections-nav a[href*="section=settings"]:visible'
      : ".sections-nav li:first-child a:visible";
  await page.locator(link).first().click();
}

async function openGeneral(page: Page) {
  await navigate(page, "settings");
  await page.locator('[data-settings-section="general"]').click();
  await expect(page.locator('[data-settings="general"]')).toBeVisible();
}

const picker = (page: Page) => page.locator(".daily-backups");
const recovery = (page: Page) => page.locator(".daily-recovery");
const confirmation = (page: Page) =>
  page.getByRole("dialog").filter({ has: page.locator(".daily-warning") });
const restoreCalls = async (page: Page) =>
  (await page.evaluate(() => window.ADE_TEST_DAILY.calls)).filter(
    ({ command }) =>
      command === "daily_backup_restore" || command === "core_restart",
  );
const callNames = (page: Page) =>
  page.evaluate(() =>
    window.ADE_TEST_DAILY.calls.map(({ command }) => command),
  );

async function browse(page: Page) {
  await picker(page)
    .getByRole("button", { name: "List daily backups" })
    .click();
}

async function reviewOlder(page: Page) {
  const row = picker(page)
    .getByRole("listitem")
    .filter({ hasText: "Dec 18, 2026" });
  const review = row.getByRole("button", { name: "Review restore" });
  await review.click();
  await expect(confirmation(page)).toContainText("Dec 18, 2026");
  return review;
}

test("restore targets one copy, cancels by keyboard and reports a new connection separately", async ({
  page,
}) => {
  await install(page, {
    replies: {
      daily_backup_status: [empty],
      daily_backup_list: [ready, ready],
      daily_backup_restore: ["hold"],
    },
  });
  await expect(
    page.locator("main .rail").getByText(teamProject.name, { exact: true }),
  ).toBeVisible();
  await openGeneral(page);
  await browse(page);
  const review = await reviewOlder(page);
  const dialog = confirmation(page);
  await expect(dialog).toContainText("stops the core and interrupts sessions");
  await expect(dialog).toContainText("keeps the prior store");
  await expect(dialog.getByRole("button", { name: "Cancel" })).toBeFocused();
  await page.keyboard.press("Escape");
  await expect(review).toBeFocused();
  expect(await restoreCalls(page)).toEqual([]);
  await review.click();
  const confirm = dialog.getByRole("button", { name: "Restore backup" });
  await confirm.evaluate((el) => {
    el.dispatchEvent(new MouseEvent("click", { bubbles: true }));
    el.dispatchEvent(new MouseEvent("click", { bubbles: true }));
  });
  await expect(recovery(page)).toContainText(
    "Restoring the confirmed daily backup",
  );
  expect(await restoreCalls(page)).toEqual([
    { command: "daily_backup_restore", args: { id: older.id } },
  ]);
  await navigate(page, "projects");
  await page.evaluate(() => window.ADE_TEST_DAILY.connect("offline"));
  await expect(page.locator("main")).toHaveAttribute("data-daily-offline", "");
  await expect(
    page.locator("main > .rail").getByText(teamProject.name, { exact: true }),
  ).toBeVisible();
  await page.evaluate(() =>
    window.ADE_TEST_DAILY.finish({ status: "restored", choices: [] }),
  );
  await expect(recovery(page)).toContainText("Waiting for a new connection");
  await expect(recovery(page)).not.toContainText("reconnected");
  await page.evaluate(() => window.ADE_TEST_DAILY.connect("replacement"));
  await expect(recovery(page)).toContainText("adehq reconnected to the core");
  expect(await restoreCalls(page)).toHaveLength(1);
});

test(
  "a changed list or a confirmation detached by navigation never starts restore",
  { tag: "@nightly-webkit" },
  async ({ page }) => {
    await install(page, {
      replies: {
        daily_backup_status: [empty, empty],
        daily_backup_list: [
          ready,
          "hold",
          ready,
          { status: "ready", choices: [newer] },
        ],
      },
    });
    await openGeneral(page);
    await browse(page);
    await reviewOlder(page);
    await confirmation(page)
      .getByRole("button", { name: "Restore backup" })
      .click();
    await expect
      .poll(() => callNames(page))
      .toEqual([
        "daily_backup_status",
        "daily_backup_list",
        "daily_backup_list",
      ]);
    await navigate(page, "projects");
    await page.evaluate((reply) => window.ADE_TEST_DAILY.finish(reply), ready);
    expect(await restoreCalls(page)).toEqual([]);
    await openGeneral(page);
    await browse(page);
    await reviewOlder(page);
    await confirmation(page)
      .getByRole("button", { name: "Restore backup" })
      .click();
    await expect(recovery(page)).toContainText("no longer match");
    expect(await restoreCalls(page)).toEqual([]);
  },
);

test(
  "a safe preflight refusal can be dismissed before a fresh list",
  { tag: "@nightly-webkit" },
  async ({ page }) => {
    const unavailable = { status: "unavailable", choices: [] };
    await install(page, {
      replies: {
        daily_backup_status: [empty, "hold"],
        daily_backup_list: [ready, unavailable, ready],
      },
    });
    await openGeneral(page);
    await browse(page);
    await reviewOlder(page);
    await confirmation(page)
      .getByRole("button", { name: "Restore backup" })
      .click();
    const section = recovery(page);
    await expect(section).toContainText(
      "matching desktop backup helper is unavailable",
    );
    const dismiss = section.getByRole("button", { name: "Dismiss" });
    await expect(dismiss).toBeEnabled();
    await expect(
      picker(page).getByRole("button", { name: "List daily backups" }),
    ).toBeDisabled();

    await section.getByRole("button", { name: "Check backup status" }).click();
    await expect(dismiss).toBeDisabled();
    await page.evaluate(
      (reply) => window.ADE_TEST_DAILY.finish(reply),
      unavailable,
    );
    await dismiss.click();
    await expect(section).toHaveCount(0);
    await browse(page);
    await expect(picker(page).getByRole("listitem")).toHaveCount(2);
    expect(await restoreCalls(page)).toEqual([]);
    expect(await callNames(page)).toEqual([
      "daily_backup_status",
      "daily_backup_list",
      "daily_backup_list",
      "daily_backup_status",
      "daily_backup_list",
    ]);
  },
);

for (const next of ["pending", "ready"] as const) {
  test(
    `a failed restore stays unconfirmed while busy and can resolve to ${next}`,
    { tag: "@nightly-webkit" },
    async ({ page }) => {
      await install(page, {
        replies: {
          daily_backup_status: [
            empty,
            { status: "busy", choices: [] },
            next === "pending" ? pending : empty,
            pending,
          ],
          daily_backup_list: [ready, ready],
          daily_backup_restore: [
            "reject",
            { status: "restart_failed", choices: [] },
          ],
        },
      });
      await openGeneral(page);
      await browse(page);
      await reviewOlder(page);
      await confirmation(page)
        .getByRole("button", { name: "Restore backup" })
        .click();
      const section = recovery(page);
      await expect(section).toContainText(
        "could not confirm the restore outcome",
      );
      await expect(
        section.getByRole("button", { name: "Dismiss" }),
      ).toHaveCount(0);
      await expect(page.locator("body")).not.toContainText(
        "/fixture/private-store-path",
      );
      await navigate(page, "projects");
      await expect(section).toBeVisible();
      expect(await callNames(page)).toEqual([
        "daily_backup_status",
        "daily_backup_list",
        "daily_backup_list",
        "daily_backup_restore",
      ]);
      const recheck = section.getByRole("button", {
        name: "Check backup status",
      });
      await recheck.click();
      await expect(section).toContainText("helper is busy");
      await expect(
        section.getByRole("button", { name: "Dismiss" }),
      ).toHaveCount(0);
      await expect(section).toContainText(
        "could not confirm the restore outcome",
      );
      expect(await restoreCalls(page)).toHaveLength(1);
      await recheck.click();
      if (next === "ready") {
        await expect(section).toContainText(
          "cannot identify which copy is installed",
        );
        await expect(section).not.toContainText("was restored");
        await expect(
          section.getByRole("button", { name: "Dismiss" }),
        ).toBeEnabled();
        expect(await restoreCalls(page)).toHaveLength(1);
        return;
      }
      await expect(section).toContainText("A restore was interrupted");
      expect(await restoreCalls(page)).toHaveLength(1);
      await section
        .getByRole("button", { name: "Review pending restore" })
        .click();
      await confirmation(page)
        .getByRole("button", { name: "Retry restore" })
        .click();
      await expect(section).toContainText(
        "verified backup was restored. The core could not start",
      );
      await expect(section).not.toContainText("reconnected");
      expect(await restoreCalls(page)).toEqual([
        { command: "daily_backup_restore", args: { id: older.id } },
        { command: "daily_backup_restore", args: { id: interrupted.id } },
      ]);
    },
  );
}

test("an initial status failure can be rechecked before any core reply", async ({
  page,
}) => {
  await install(page, {
    connection: "offline",
    replies: {
      daily_backup_status: [
        { status: "failed", choices: [] },
        pending,
        { status: "unavailable", choices: [] },
      ],
    },
  });
  const section = recovery(page);
  await expect(section).toContainText(
    "could not read daily backup information",
  );
  await expect(confirmation(page)).toHaveCount(0);
  await expect(section.getByRole("button", { name: "Dismiss" })).toHaveCount(0);
  expect(await callNames(page)).toEqual(["daily_backup_status"]);

  await section.getByRole("button", { name: "Check backup status" }).click();
  await expect(section).toContainText("before the database opens");
  await expect(section).toContainText("Dec 17, 2026");
  await expect(confirmation(page)).toHaveCount(0);
  expect(await page.evaluate(() => window.ADE_TEST_DAILY.coreRequests)).toEqual(
    [],
  );
  expect(await callNames(page)).toEqual([
    "daily_backup_status",
    "daily_backup_status",
  ]);

  const review = section.getByRole("button", {
    name: "Review pending restore",
  });
  await review.click();
  await expect(confirmation(page)).toContainText("Dec 17, 2026");
  await confirmation(page).getByRole("button", { name: "Cancel" }).click();
  await expect(review).toBeFocused();
  expect(await callNames(page)).toEqual([
    "daily_backup_status",
    "daily_backup_status",
  ]);
  await section.getByRole("button", { name: "Check backup status" }).click();
  await expect(section).toContainText(
    "matching desktop backup helper is unavailable",
  );
  await expect(section.getByRole("button", { name: "Dismiss" })).toHaveCount(0);
  expect(await restoreCalls(page)).toEqual([]);
});

for (const [status, message] of [
  ["unavailable", "The matching desktop backup helper is unavailable."],
  ["mismatch", "its build does not match the core build"],
] as const) {
  test(
    `an offline startup can recheck an initial ${status} reply`,
    { tag: "@nightly-webkit" },
    async ({ page }) => {
      await install(page, {
        connection: "offline",
        replies: { daily_backup_status: [{ status, choices: [] }, pending] },
      });
      const panel = recovery(page);
      await expect(panel).toContainText(message);
      await expect(panel.getByRole("button", { name: "Dismiss" })).toHaveCount(
        0,
      );
      expect(await callNames(page)).toEqual(["daily_backup_status"]);

      await panel.getByRole("button", { name: "Check backup status" }).click();
      await expect(panel).toContainText("A restore was interrupted");
      await expect(confirmation(page)).toHaveCount(0);
      await panel
        .getByRole("button", { name: "Review pending restore" })
        .click();
      await expect(confirmation(page)).toContainText("Dec 17, 2026");
      await confirmation(page).getByRole("button", { name: "Cancel" }).click();
      expect(await callNames(page)).toEqual([
        "daily_backup_status",
        "daily_backup_status",
      ]);
      expect(
        await page.evaluate(() => window.ADE_TEST_DAILY.coreRequests),
      ).toEqual([]);
    },
  );
}

for (const unresolved of [false, true]) {
  test(
    `an unsupported recheck ${unresolved ? "preserves unresolved recovery" : "allows dismissal after a startup failure"}`,
    { tag: "@nightly-webkit" },
    async ({ page }) => {
      await install(page, {
        mode: "windows",
        connection: "offline",
        replies: {
          daily_backup_status: [
            unresolved ? pending : { status: "failed", choices: [] },
            "hold",
          ],
        },
      });
      const panel = recovery(page);
      const recheck = panel.getByRole("button", {
        name: "Check backup status",
      });
      const dismiss = panel.getByRole("button", { name: "Dismiss" });
      await recheck.click();
      await expect(
        panel.getByRole("button", { name: "Checking daily backups…" }),
      ).toBeDisabled();
      await expect(dismiss).toHaveCount(0);
      await page.evaluate(() =>
        window.ADE_TEST_DAILY.finish({ status: "unsupported", choices: [] }),
      );
      await expect(panel).toContainText("cannot safely hold the core stopped");
      await expect(recheck).toHaveCount(0);
      if (unresolved) {
        await expect(dismiss).toHaveCount(0);
        await expect(page.locator("main[data-daily-offline]")).toBeVisible();
      } else {
        await dismiss.click();
        await expect(panel).toHaveCount(0);
        await expect(page.locator("main[data-daily-offline]")).toHaveCount(0);
        await expect(page.locator('[data-core="failed"]')).toBeVisible();
      }
      expect(await callNames(page)).toEqual([
        "daily_backup_status",
        "daily_backup_status",
      ]);
    },
  );
}

test(
  "a healthy startup does not show a recovery banner after a helper status failure",
  { tag: "@nightly-webkit" },
  async ({ page }) => {
    await install(page, {
      replies: {
        daily_backup_status: [{ status: "failed", choices: [] }],
        daily_backup_list: [empty],
      },
    });
    await expect(
      page.locator("main .rail").getByText(teamProject.name, { exact: true }),
    ).toBeVisible();
    await expect.poll(() => callNames(page)).toEqual(["daily_backup_status"]);
    await expect(recovery(page)).toHaveCount(0);
    await openGeneral(page);
    await browse(page);
    await expect(picker(page)).toContainText(
      "There are no verified daily backups",
    );
    await expect(recovery(page)).toHaveCount(0);
  },
);

for (const failureBeforeSnapshot of [true, false]) {
  test(`cached project stays mounted on disconnect with helper failure ${failureBeforeSnapshot ? "before" : "after"} the first snapshot`, async ({
    page,
  }) => {
    await install(page, {
      connection: failureBeforeSnapshot ? "offline" : "online",
      replies: { daily_backup_status: ["hold"] },
    });
    await expect.poll(() => callNames(page)).toEqual(["daily_backup_status"]);
    const cachedProject = page
      .locator("main .rail")
      .getByRole("link", { name: teamProject.name });
    const finishFailure = () =>
      page.evaluate(() =>
        window.ADE_TEST_DAILY.finish({ status: "failed", choices: [] }),
      );
    if (failureBeforeSnapshot) {
      await finishFailure();
      await expect(recovery(page)).toContainText(
        "could not read daily backup information",
      );
      await page.evaluate(() => window.ADE_TEST_DAILY.connect("online"));
    }
    await cachedProject.click();
    const title = page.locator("#project-title");
    await expect(title).toHaveText(teamProject.name);
    if (!failureBeforeSnapshot) await finishFailure();
    await expect(recovery(page)).toHaveCount(0);
    await title.focus();

    await page.evaluate(() => window.ADE_TEST_DAILY.connect("offline"));
    const disconnected = page.locator('[data-core="failed"]');
    await expect(disconnected).toBeVisible();
    await expect(page.locator("main[data-daily-offline]")).toHaveCount(0);
    await expect(recovery(page)).toHaveCount(0);
    await expect(title).toBeFocused();
    await expect(cachedProject).toBeVisible();

    await page.evaluate(() => window.ADE_TEST_DAILY.connect("online"));
    await expect(page.locator("[data-core]")).toHaveCount(0);
    await expect(title).toHaveText(teamProject.name);
    expect(await callNames(page)).toEqual(["daily_backup_status"]);
  });
}

for (const recheckBeforeSnapshot of [true, false]) {
  test(`cached project survives disconnect after a startup recheck fails ${recheckBeforeSnapshot ? "before" : "after"} the first snapshot`, async ({
    page,
  }) => {
    const failed = { status: "failed", choices: [] };
    await install(page, {
      connection: "offline",
      replies: {
        daily_backup_status: [failed, "hold"],
        daily_backup_list: [empty],
      },
    });
    const panel = recovery(page);
    const recheck = panel.getByRole("button", { name: "Check backup status" });
    await expect(panel).toContainText(
      "could not read daily backup information",
    );
    await recheck.click();
    await expect(
      panel.getByRole("button", { name: "Checking daily backups…" }),
    ).toBeDisabled();
    const statusCalls = ["daily_backup_status", "daily_backup_status"];
    expect(await callNames(page)).toEqual(statusCalls);
    expect(
      await page.evaluate(() => window.ADE_TEST_DAILY.coreRequests),
    ).toEqual([]);
    const finishRecheck = () =>
      page.evaluate((reply) => window.ADE_TEST_DAILY.finish(reply), failed);
    if (recheckBeforeSnapshot) {
      await finishRecheck();
      await expect(recheck).toBeEnabled();
      await expect(panel).toContainText(
        "could not read daily backup information",
      );
      await expect(panel.getByRole("button", { name: "Dismiss" })).toHaveCount(
        0,
      );
    }

    await page.evaluate(() => window.ADE_TEST_DAILY.connect("online"));
    const cachedProject = page
      .locator("main .rail")
      .getByRole("link", { name: teamProject.name });
    await cachedProject.click();
    const title = page.locator("#project-title");
    await expect(title).toHaveText(teamProject.name);
    await title.focus();
    if (!recheckBeforeSnapshot) await finishRecheck();
    await expect(panel).toHaveCount(0);

    await page.evaluate(() => window.ADE_TEST_DAILY.connect("offline"));
    await expect(page.locator('[data-core="failed"]')).toBeVisible();
    await expect(page.locator("main[data-daily-offline]")).toHaveCount(0);
    await expect(panel).toHaveCount(0);
    await expect(title).toBeFocused();
    await expect(cachedProject).toBeVisible();
    expect(await callNames(page)).toEqual(statusCalls);

    await page.evaluate(() => window.ADE_TEST_DAILY.connect("online"));
    await expect(page.locator("[data-core]")).toHaveCount(0);
    await openGeneral(page);
    await browse(page);
    await expect(picker(page)).toContainText(
      "There are no verified daily backups",
    );
    expect(await callNames(page)).toEqual([
      ...statusCalls,
      "daily_backup_list",
    ]);
  });
}

test(
  "a pending restore is reachable before any core reply and requires its own confirmation",
  { tag: "@nightly-webkit" },
  async ({ page }) => {
    await install(page, {
      connection: "offline",
      replies: {
        daily_backup_status: [pending, pending],
        daily_backup_restore: [{ status: "restored", choices: [] }],
      },
    });
    const section = recovery(page);
    await expect(section).toContainText("before the database opens");
    await expect(section).toContainText("Dec 17, 2026");
    await expect(page.locator("body")).not.toContainText(interrupted.id);
    expect(
      await page.evaluate(() => window.ADE_TEST_DAILY.coreRequests),
    ).toEqual([]);
    const retry = section.getByRole("button", {
      name: "Review pending restore",
    });
    await retry.click();
    await confirmation(page).getByRole("button", { name: "Cancel" }).click();
    expect(await callNames(page)).toEqual(["daily_backup_status"]);
    await retry.click();
    await confirmation(page)
      .getByRole("button", { name: "Retry restore" })
      .click();
    await expect(section).toContainText("Waiting for a new connection");
    expect(await callNames(page)).toEqual([
      "daily_backup_status",
      "daily_backup_status",
      "daily_backup_restore",
    ]);
    expect(await restoreCalls(page)).toEqual([
      { command: "daily_backup_restore", args: { id: interrupted.id } },
    ]);
  },
);

test(
  "an empty verified list differs from an unavailable helper",
  { tag: "@nightly-webkit" },
  async ({ page }) => {
    await install(page, {
      replies: {
        daily_backup_status: [empty],
        daily_backup_list: [empty, { status: "unavailable", choices: [] }],
      },
    });
    await openGeneral(page);
    await browse(page);
    await expect(picker(page)).toContainText(
      "There are no verified daily backups",
    );
    await picker(page).getByRole("button", { name: "Refresh list" }).click();
    await expect(picker(page)).toContainText(
      "matching desktop backup helper is unavailable",
    );
    await expect(picker(page)).not.toContainText(
      "There are no verified daily backups",
    );
    await expect(recovery(page)).toHaveCount(0);
    expect(await restoreCalls(page)).toEqual([]);
  },
);

test(
  "Windows explains why daily recovery is unavailable",
  { tag: "@nightly-webkit" },
  async ({ page }) => {
    await install(page, { mode: "windows", replies: {} });
    await openGeneral(page);
    await expect(picker(page)).toContainText(
      "cannot safely hold the core stopped",
    );
    await expect(
      picker(page).getByRole("button", { name: "List daily backups" }),
    ).toBeDisabled();
    expect(await callNames(page)).toEqual(["daily_backup_status"]);
  },
);

for (const mode of ["phone", "browser"] as const) {
  test(
    `${mode} gets no daily commands or metadata`,
    { tag: "@nightly-webkit" },
    async ({ page }) => {
      await install(page, {
        mode,
        replies: { daily_backup_status: [pending], daily_backup_list: [ready] },
      });
      await openGeneral(page);
      await expect(picker(page)).toHaveCount(0);
      await expect(recovery(page)).toHaveCount(0);
      expect(await callNames(page)).toEqual([]);
      expect(
        await page.evaluate(() =>
          window.ADE_TEST_DAILY.coreRequests.filter((op) =>
            op.includes("daily"),
          ),
        ),
      ).toEqual([]);
    },
  );
}

async function fit(target: Locator) {
  await expect(target).toBeVisible();
  await expect
    .poll(() => target.evaluate((el) => el.scrollWidth <= el.clientWidth))
    .toBe(true);
  await expect
    .poll(() =>
      target.evaluate((el) => {
        const words = document.createTreeWalker(el, NodeFilter.SHOW_TEXT);
        const range = document.createRange();
        for (let node = words.nextNode(); node; node = words.nextNode()) {
          for (const word of (node.textContent ?? "").matchAll(
            /[\p{L}\p{N}]+/gu,
          )) {
            range.setStart(node, word.index);
            range.setEnd(node, word.index + word[0].length);
            if (range.getClientRects().length > 1) return false;
          }
        }
        return true;
      }),
    )
    .toBe(true);
}

test("degraded recovery preserves cached navigation and the diagnostic reconnect", async ({
  page,
}) => {
  await install(page, {
    replies: {
      daily_backup_status: ["hold", pending],
      daily_backup_restore: [{ status: "restored", choices: [] }],
    },
  });
  const cachedProject = page
    .locator("main > .rail")
    .getByRole("link", { name: teamProject.name });
  await expect(cachedProject).toBeVisible();
  await page.evaluate(() => window.ADE_TEST_DAILY.connect("degraded"));
  const diagnostics = page.locator(".store-startup");
  await expect(diagnostics).toHaveAttribute("data-store-state", "unavailable");
  await page.evaluate((reply) => window.ADE_TEST_DAILY.finish(reply), pending);
  const panel = recovery(page);
  await expect(panel).toContainText("A restore was interrupted");

  const statusReads = () =>
    page.evaluate(
      () =>
        window.ADE_TEST_DAILY.coreRequests.filter((op) => op === "core.status")
          .length,
    );
  const previous = await statusReads();
  await diagnostics.getByRole("button", { name: "Reconnect" }).click();
  await expect.poll(statusReads).toBeGreaterThan(previous);
  await expect(diagnostics).toHaveAttribute("data-store-state", "unavailable");
  expect(await callNames(page)).toEqual(["daily_backup_status"]);

  await cachedProject.click();
  await expect(page).toHaveURL(new RegExp(`project=${teamProject.id}`));
  const review = panel.getByRole("button", { name: "Review pending restore" });
  await review.click();
  await expect(confirmation(page)).toBeVisible();
  await page.goBack();
  await expect(confirmation(page)).toHaveCount(0);
  expect(await restoreCalls(page)).toEqual([]);

  await review.click();
  await confirmation(page)
    .getByRole("button", { name: "Retry restore" })
    .click();
  await expect(panel).toContainText("Waiting for a new connection");
  await expect(panel).not.toContainText("reconnected");
  await expect(diagnostics).toHaveAttribute("data-store-state", "unavailable");
  expect(await callNames(page)).toEqual([
    "daily_backup_status",
    "daily_backup_status",
    "daily_backup_restore",
  ]);
  expect(await restoreCalls(page)).toEqual([
    { command: "daily_backup_restore", args: { id: interrupted.id } },
  ]);
});

for (const lang of ["en", "ru"] as const) {
  for (const width of [390, 1024, 1200, 1440]) {
    test(`daily backup picker, warning and offline retry fit at ${width}px in ${lang}`, async ({
      page,
      context,
    }, info) => {
      const viewport = { width, height: width === 390 ? 844 : 900 };
      const capture = (target: Page, name: string) =>
        shot(target, {
          path: info.outputPath(
            `${info.project.name}-daily-${name}-${lang}-${width}.png`,
          ),
          animations: "disabled",
        });

      await page.setViewportSize(viewport);
      await install(page, {
        lang,
        replies: { daily_backup_status: [empty], daily_backup_list: [ready] },
      });
      await expect(page.locator("main .rail")).toBeVisible();
      await openGeneral(page);
      if (width >= 1200) await expect(page.locator(".sections")).toBeVisible();

      const panel = picker(page);
      await panel.getByRole("button").click();
      await expect(panel.getByRole("listitem")).toHaveCount(2);
      await panel.scrollIntoViewIfNeeded();
      await fit(panel);
      await capture(page, "picker");

      await panel
        .getByRole("listitem")
        .last()
        .getByRole("button", {
          name:
            lang === "en" ? "Review restore" : "К подтверждению восстановления",
          exact: true,
        })
        .click();
      const dialog = confirmation(page);
      await fit(dialog);
      await expect(dialog.locator(".daily-warning")).toBeVisible();
      await expect(dialog.locator("time")).toBeVisible();
      await expect(dialog.locator("time")).toHaveAttribute(
        "datetime",
        older.date,
      );
      await expect(dialog.locator(".daily-warning")).toHaveText(
        lang === "en"
          ? "adehq stops the core and interrupts sessions. It replaces stored state with this copy and keeps the prior store."
          : "adehq остановит ядро и прервёт сессии. Данные будут заменены данными из этой копии. Прежняя база сохранится.",
      );
      await expect(
        dialog.getByRole("button", {
          name: lang === "en" ? "Cancel" : "Отмена",
        }),
      ).toBeFocused();
      await expect(
        dialog.getByRole("button", {
          name: lang === "en" ? "Restore backup" : "Восстановить из копии",
          exact: true,
        }),
      ).toBeEnabled();
      expect(await restoreCalls(page)).toEqual([]);
      await capture(page, "stop-warning");
      await page.keyboard.press("Escape");
      expect(await restoreCalls(page)).toEqual([]);

      const offline = await context.newPage();
      await offline.setViewportSize(viewport);
      await install(offline, {
        lang,
        connection: "offline",
        replies: { daily_backup_status: [pending] },
      });
      const card = recovery(offline);
      await fit(card);
      if (width >= 1024)
        await expect(offline.locator("main > .rail")).toBeVisible();
      if (width >= 1200)
        await expect(offline.locator(".sections")).toBeVisible();
      await capture(offline, "offline-pending");
      if (width === 1024) {
        await offline.locator(".topbar-menu").click();
        await expect(offline.getByRole("dialog")).toBeVisible();
        await capture(offline, "offline-navigation");
        await offline.keyboard.press("Escape");
      }
      await card
        .getByRole("button", {
          name:
            lang === "en"
              ? "Review pending restore"
              : "Продолжить восстановление",
        })
        .click();
      await fit(confirmation(offline));
      await capture(offline, "offline-confirm");
      expect(await callNames(offline)).toEqual(["daily_backup_status"]);
      await offline.close();
    });

    test(`daily recovery and diagnostics fit together at ${width}px in ${lang}`, async ({
      page,
    }, info) => {
      await page.setViewportSize({ width, height: width === 390 ? 844 : 900 });
      await install(page, {
        lang,
        connection: "degraded",
        replies: {
          daily_backup_status: [{ status: "failed", choices: [] }, pending],
        },
      });
      const capture = (name: string) =>
        shot(page, {
          path: info.outputPath(
            `${info.project.name}-daily-${name}-${lang}-${width}.png`,
          ),
          animations: "disabled",
        });
      const diagnostics = page.locator(".store-startup");
      await expect(diagnostics).toHaveAttribute(
        "data-store-state",
        "unavailable",
      );
      await expect(
        diagnostics.getByText(
          lang === "en"
            ? "The status of the pre-upgrade database backup is unknown."
            : "Состояние копии базы перед обновлением неизвестно.",
          { exact: true },
        ),
      ).toBeVisible();
      const panel = recovery(page);
      const recheck = panel.getByRole("button", {
        name:
          lang === "en"
            ? "Check backup status"
            : "Проверить состояние восстановления",
      });
      const rail = page.locator("main > .rail");
      if (width >= 1024) await expect(rail).toBeVisible();
      else await expect(rail).toBeHidden();
      if (width >= 1200) await expect(page.locator(".sections")).toBeVisible();

      const fitsBesideDiagnostics = () =>
        page.evaluate((wide) => {
          const left = document
            .querySelector("main > .rail")
            ?.getBoundingClientRect();
          const backup = document
            .querySelector("main > .daily-recovery")
            ?.getBoundingClientRect();
          const store = document
            .querySelector("main > .store-startup")
            ?.getBoundingClientRect();
          if (!backup || !store || backup.bottom > store.top) return false;
          return (
            !wide ||
            (!!left &&
              left.right <= store.left &&
              left.right <= backup.left &&
              left.top <= backup.top)
          );
        }, width >= 1024);
      await expect(recheck).toBeVisible();
      await expect.poll(fitsBesideDiagnostics).toBe(true);
      const skip = page.locator(".skip-link");
      await expect(skip).toHaveAttribute("href", "#daily-recovery-title");
      await skip.focus();
      await page.keyboard.press("Enter");
      await expect(panel.getByRole("heading")).toBeFocused();
      await capture("degraded-recheck");
      expect(await callNames(page)).toEqual(["daily_backup_status"]);

      await recheck.click();
      const review = panel.getByRole("button", {
        name:
          lang === "en"
            ? "Review pending restore"
            : "Продолжить восстановление",
      });
      await expect(review).toBeVisible();
      await fit(panel);
      await fit(diagnostics.locator(".store-startup-card"));
      await expect.poll(fitsBesideDiagnostics).toBe(true);
      await capture("degraded-pending");

      const exportButton = diagnostics.getByRole("button", {
        name: lang === "en" ? "Export diagnostics" : "Экспорт диагностики",
      });
      await exportButton.click();
      const exported = page.getByRole("dialog", {
        name:
          lang === "en" ? "Database diagnostics" : "Диагностика базы данных",
      });
      await expect(exported.getByRole("textbox")).toHaveValue(
        /"store_state"\s*:\s*"unavailable"/,
      );
      await page.keyboard.press("Escape");
      await expect(exportButton).toBeFocused();

      await review.click();
      await fit(confirmation(page));
      await expect(confirmation(page).locator(".daily-warning")).toBeVisible();
      await capture("degraded-confirm");
      await page.keyboard.press("Escape");
      await expect(review).toBeFocused();
      expect(await callNames(page)).toEqual([
        "daily_backup_status",
        "daily_backup_status",
      ]);
    });
  }
}
