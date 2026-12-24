import { readFile } from "node:fs/promises";
import { expect, test, type Page } from "@playwright/test";
import { fixtureWelcome } from "../src/ipc/fake/core";
import type { ClientFrame } from "../src/ipc/wire";
import type {
  Common_Project,
  Common_StoreInfo,
  Wire,
} from "../src/ipc/wire.generated";
import { addCoreBridge, shot, type FixtureBuild } from "./support/core-build";

type StoreState = Common_StoreInfo["state"];
type FixtureState = StoreState | "offline";

declare global {
  interface Window {
    ADE_TEST_STORE: {
      state(next: FixtureState): void;
      disconnect(): void;
      requests: string[];
    };
    ADE_TEST_DIAGNOSTICS_CLIPBOARD: {
      writes: string[];
      finish(allowed: boolean): void;
    };
  }
}

const pathCanary = "/fixture/private-canary";
const secretCanary = "synthetic-sensitive-marker";
const project: Common_Project = {
  id: "01a254bc-f780-7001-8001-000000000001",
  key: "startup-fixture",
  name: "Startup fixture",
  path: `${pathCanary}/project`,
  canonical_path: `${pathCanary}/project`,
  common_dir: `${pathCanary}/project/.git`,
  default_branch: "main",
  state: "ok",
  origin: { kind: "local" },
  summary: {
    worktrees: {
      total: 0,
      sibling: 0,
      external: 0,
      missing: 0,
      possible_survivors: 0,
    },
    terminals: { running: 0 },
  },
  added_at: fixtureWelcome.core.started_at,
};

function fakeCore(
  options: FixtureBuild & {
    initial: FixtureState;
    desktopMode?: boolean;
    restartInto?: StoreState;
    backupMissing?: boolean;
    backup?: "reported" | "unknown";
    lang: "en" | "ru";
    welcome: Wire["welcome"];
    project: Common_Project;
    pathCanary: string;
    secretCanary: string;
  },
) {
  const { welcome, project, pathCanary, secretCanary } = options;
  const requests: string[] = [];
  let state = options.initial;
  const targetBuild = "0.1.0-8+8e1a3c5b7d9f";
  const desktopBuild = options.restartInto
    ? { ...options.desktop, own: targetBuild, sibling: targetBuild }
    : options.desktop;
  let build = options.restartInto
    ? "0.1.0-7+3c5e7a9b1d2f"
    : options.desktopMode
      ? options.build
      : welcome.core.build;
  let disconnect: (() => void) | undefined;
  const core = () => ({
    ...welcome.core,
    build,
    state:
      state === "ok"
        ? "ready"
        : state === "opening" || state === "migrating"
          ? "starting"
          : "degraded",
  });
  const status = () => ({
    core: core(),
    store: {
      state,
      schema_version: 26,
      path: `${pathCanary}/store.sqlite3`,
      last_backup:
        options.backupMissing || options.backup === "reported"
          ? `${pathCanary}/backup.sqlite3`
          : null,
      last_backup_missing:
        options.backup === "unknown"
          ? undefined
          : (options.backupMissing ?? false),
    },
    projects_root: pathCanary,
    git: { available: true, version: null },
    environment: { source: "inherited", warning: secretCanary },
    limits: welcome.limits,
  });

  localStorage.setItem("ade.ui.language.v1", options.lang);
  window.ADE_TEST_STORE = {
    state(next) {
      state = next;
    },
    disconnect: () => disconnect?.(),
    requests,
  };

  function receive(payload: string, send: (response: object) => void) {
    const frame = JSON.parse(payload) as ClientFrame;
    if (frame.t === "hello") {
      send({
        ...welcome,
        core: core(),
        principal: options.desktopMode
          ? welcome.principal
          : { kind: "phone", via: "phone-session" },
        grants: options.desktopMode
          ? welcome.grants
          : [
              {
                ops: ["core.status", "events.subscribe", "events.unsubscribe"],
                scope: { kind: "all" },
              },
            ],
      });
      return;
    }
    if (frame.t !== "req") return;
    requests.push(frame.op);
    const response = { t: "res", id: frame.id, ev: 1 };
    if (frame.op === "core.status") {
      send({ ...response, ok: true, result: status() });
    } else if (
      options.restartInto &&
      state === "ok" &&
      frame.op === "terminal.list"
    ) {
      send({ ...response, ok: true, result: { terminals: [] } });
    } else if (state === "ok" && frame.op === "events.subscribe") {
      send({
        ...response,
        ok: true,
        result: {
          sub: 1,
          cursor: { epoch: welcome.core.instance_id, ev: 1 },
          snapshot: {
            core: status(),
            projects: [project],
            worktrees: [],
            terminals: [],
            operations: [],
          },
        },
      });
    } else {
      send({
        ...response,
        ok: false,
        error: {
          code: state === "ok" ? "permission_denied" : "store_unavailable",
          message: secretCanary,
          details: { path: pathCanary },
          retryable: false,
          admitted: false,
        },
      });
    }
  }

  if (!options.desktopMode) {
    localStorage.setItem("ade.lan.device.v1", "fixture-phone-grant");
    class FixtureSocket {
      static OPEN = 1;
      readyState = 0;
      protocol = "ade-core.1";
      onopen?: () => void;
      onmessage?: (message: { data: string }) => void;
      onclose?: (event: { code: number }) => void;

      constructor() {
        disconnect = () => this.close();
        queueMicrotask(() => {
          if (state === "offline") this.close();
          else {
            this.readyState = FixtureSocket.OPEN;
            this.onopen?.();
          }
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
    Object.assign(window, { WebSocket: FixtureSocket });
    return;
  }

  Object.defineProperty(navigator, "platform", { value: "Linux x86_64" });
  const callbacks = new Map<number, (message: unknown) => void>();
  let channel: ((message: unknown) => void) | undefined;
  let index = 0;
  const send = (frame: object, type = 0) => {
    const payload = new TextEncoder().encode(JSON.stringify(frame));
    const message = new Uint8Array(payload.length + 1);
    message[0] = type;
    message.set(payload, 1);
    channel?.({ message, index: index++ });
  };
  Object.assign(window, {
    isTauri: true,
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
        if (command === "desktop_build") return desktopBuild;
        if (command === "core_restart" && options.restartInto) {
          state = options.restartInto;
          build = desktopBuild.own;
          send({ reason: "core_stopped" }, 0xff);
          return null;
        }
        if (command === "core_open") {
          const { channel: opened } = args as { channel: { id: number } };
          channel = callbacks.get(opened.id);
          index = 0;
          if (state === "offline") throw new Error("Core endpoint unavailable");
          return { conn: 1 };
        }
        if (command === "core_send") {
          const body = args as Uint8Array;
          receive(new TextDecoder().decode(body.subarray(1)), send);
        }
        return null;
      },
    },
  });
}

async function openStore(
  page: Page,
  options: Pick<
    Parameters<typeof fakeCore>[0],
    | "initial"
    | "desktopMode"
    | "restartInto"
    | "backupMissing"
    | "backup"
    | "lang"
  >,
) {
  if (!options.desktopMode) {
    await page.route("**/*", async (route) => {
      if (route.request().resourceType() !== "document")
        return route.fallback();
      const response = await route.fetch();
      const body = (await response.text()).replace(
        "<head>",
        '<head><meta name="ade-core" content="lan">',
      );
      await route.fulfill({ response, body });
    });
  }
  await addCoreBridge(page, fakeCore, {
    ...options,
    project,
    welcome: fixtureWelcome,
    pathCanary,
    secretCanary,
  });
  await page.goto(
    options.restartInto ? "/" : `/?project=${project.id}&tab=worktree`,
  );
}

async function stubClipboard(page: Page, legacy?: "accept" | "refuse") {
  await page.addInitScript((legacyMode) => {
    const writes: string[] = [];
    let finishWrite: ((allowed: boolean) => void) | undefined;
    window.ADE_TEST_DIAGNOSTICS_CLIPBOARD = {
      writes,
      finish(allowed) {
        if (!finishWrite) throw new Error("No pending clipboard write");
        finishWrite(allowed);
        finishWrite = undefined;
      },
    };

    Object.defineProperty(navigator, "clipboard", {
      configurable: true,
      value: legacyMode
        ? undefined
        : {
            writeText(value: string) {
              writes.push(value);
              return new Promise<void>((resolve, reject) => {
                finishWrite = (allowed) => {
                  if (allowed) resolve();
                  else
                    reject(
                      new DOMException("Clipboard refused", "NotAllowedError"),
                    );
                };
              });
            },
          },
    });
    if (legacyMode)
      document.execCommand = (command) => {
        const field = document.activeElement;
        if (command !== "copy" || !(field instanceof HTMLTextAreaElement))
          throw new Error("Expected copy from the diagnostics field");
        writes.push(
          field.value.slice(field.selectionStart, field.selectionEnd),
        );
        return legacyMode === "accept";
      };
  }, legacy);
}

function clipboardWrites(page: Page) {
  return page.evaluate(() => window.ADE_TEST_DIAGNOSTICS_CLIPBOARD.writes);
}

function finishClipboard(page: Page, allowed: boolean) {
  return page.evaluate(
    (result) => window.ADE_TEST_DIAGNOSTICS_CLIPBOARD.finish(result),
    allowed,
  );
}

test("a paired phone shows a failed migration before projects and exports on request", async ({
  page,
}) => {
  const downloads: string[] = [];
  page.on("download", (file) => downloads.push(file.suggestedFilename()));
  await page.setViewportSize({ width: 390, height: 844 });
  await openStore(page, { initial: "migration_failed", lang: "en" });
  const card = page.locator('[data-store-state="migration_failed"]');
  await expect(card.getByRole("heading")).toHaveText(
    "The database update could not finish",
  );
  await expect(
    card.getByText("The core did not report a pre-upgrade database backup.", {
      exact: true,
    }),
  ).toBeVisible();
  await expect(card.getByRole("button", { name: /restore/i })).toHaveCount(0);
  await expect(page.locator("[download]")).toHaveCount(0);
  const exportButton = card.getByRole("button", { name: "Export diagnostics" });
  await exportButton.click();
  const dialog = page.getByRole("dialog", { name: "Database diagnostics" });
  await expect(dialog).toBeVisible();
  await page.keyboard.press("Escape");
  await expect(dialog).toBeHidden();
  await expect(exportButton).toBeFocused();
  await expect(page.locator("[download]")).toHaveCount(0);
  expect(downloads).toEqual([]);

  await exportButton.click();
  const [file] = await Promise.all([
    page.waitForEvent("download"),
    dialog.getByRole("link", { name: "Download JSON" }).click(),
  ]);
  expect(file.suggestedFilename()).toBe("ade-database-diagnostics.json");
  const json = await readFile(await file.path(), "utf8");
  expect(JSON.parse(json)).toEqual({
    version: 1,
    core_state: "degraded",
    store_state: "migration_failed",
    schema_version: 26,
    backup_status: "unreported",
  });
  expect(json).not.toContain(pathCanary);
  expect(json).not.toContain(secretCanary);
  expect(await page.evaluate(() => window.ADE_TEST_STORE.requests)).toEqual([
    "core.status",
  ]);
});

test(
  "startup recovers after reconnect and drops stale diagnostics on disconnect",
  { tag: "@nightly-webkit" },
  async ({ page }) => {
    await stubClipboard(page);
    await openStore(page, { initial: "opening", lang: "en" });
    const card = page.locator(".store-startup");
    await expect(card.getByRole("heading")).toHaveText("Opening the database");
    await page.evaluate(() => window.ADE_TEST_STORE.state("migrating"));
    await expect(card.getByRole("heading")).toHaveText("Updating the database");
    await expect(
      card.getByRole("button", { name: "Export diagnostics" }),
    ).toHaveCount(0);
    await page.evaluate(() => window.ADE_TEST_STORE.state("unavailable"));
    await expect(card.getByRole("heading")).toHaveText(
      "The core could not open the database",
    );
    await card.getByRole("button", { name: "Export diagnostics" }).click();
    const dialog = page.getByRole("dialog");
    await expect(dialog).toBeVisible();
    await dialog.getByRole("button", { name: "Copy diagnostics" }).click();
    await page.evaluate(() => {
      window.ADE_TEST_STORE.state("offline");
      window.ADE_TEST_STORE.disconnect();
    });
    const failed = page.locator('[data-core="failed"]');
    await expect(failed).toBeVisible();
    await expect(card).toHaveCount(0);
    await expect(page.locator(".store-export-dialog")).toHaveCount(0);
    await finishClipboard(page, false);
    await expect(page.getByText(/Could not copy automatically/)).toHaveCount(0);
    // Keep automatic reconnects offline until the user actually activates Retry.
    await page.evaluate(() => {
      window.addEventListener(
        "click",
        (event) => {
          if (
            event.target instanceof Element &&
            event.target.closest('[data-core="failed"] button')
          ) {
            window.ADE_TEST_STORE.state("ok");
          }
        },
        { capture: true, once: true },
      );
    });
    await failed.getByRole("button").click();
    await expect(page.locator("#project-title")).toHaveText(project.name);
    await expect(page).toHaveURL(/tab=worktree/);
    await expect(card).toHaveCount(0);
  },
);

test(
  "Reconnect from a degraded core opens the original project",
  { tag: "@nightly-webkit" },
  async ({ page }) => {
    await openStore(page, { initial: "unavailable", lang: "en" });
    const card = page.locator(".store-startup");
    await expect(card.getByRole("heading")).toHaveText(
      "The core could not open the database",
    );
    await page.evaluate(() => window.ADE_TEST_STORE.state("ok"));
    await card.getByRole("button", { name: "Reconnect", exact: true }).click();
    await expect(page.locator("#project-title")).toHaveText(project.name);
    await expect(page).toHaveURL(/tab=worktree/);
    await expect(card).toHaveCount(0);
    const requests = await page.evaluate(() => window.ADE_TEST_STORE.requests);
    expect(
      requests.filter((op) => op === "core.status").length,
    ).toBeGreaterThanOrEqual(2);
    expect(requests).toContain("events.subscribe");
  },
);

test(
  "a window open all the time shows the projects once the core opens a held store",
  { tag: "@nightly-webkit" },
  async ({ page }) => {
    await openStore(page, { initial: "locked", lang: "ru" });
    const card = page.locator('[data-store-state="locked"]');
    await expect(card.getByRole("heading")).toHaveText("База данных занята");
    await expect(card).toContainText(
      "Её держит другая копия adehq или другая программа. Закройте её. adehq пробует снова сам и откроет базу, когда она освободится.",
    );
    await page.evaluate(() => window.ADE_TEST_STORE.state("ok"));
    await expect(page.locator("#project-title")).toHaveText(project.name);
    await expect(page.locator(".store-startup")).toHaveCount(0);
  },
);

test(
  "a held store's card leaves out the backup and the schema version",
  {
    tag: "@webkit",
    annotation: [
      { type: "why-widths", description: "frames of the card" },
      { type: "why-languages", description: "each language has its own lines" },
    ],
  },
  async ({ page }, info) => {
    const english = await page.context().newPage();
    for (const [view, lang, widths] of [
      [page, "ru", [390, 1440]],
      [english, "en", [390]],
    ] as const) {
      await openStore(view, { initial: "locked", lang });
      const card = view.locator('[data-store-state="locked"]');
      await expect(card.getByRole("heading")).toHaveText(
        lang === "ru" ? "База данных занята" : "The database is in use",
      );
      await expect(card).not.toContainText(
        lang === "ru" ? "копии базы" : "database backup",
      );
      await expect(card).not.toContainText(
        lang === "ru" ? "Версия схемы" : "schema version",
      );
      for (const width of widths) {
        await view.setViewportSize({
          width,
          height: width === 390 ? 844 : 900,
        });
        await view.evaluate(() => document.fonts.ready);
        await shot(view, {
          path: info.outputPath(`store-held-${lang}-${width}.png`),
          animations: "disabled",
        });
      }
    }
  },
);

for (const chooseProject of [true, false]) {
  test(`a degraded desktop upgrade has one recovery and returns to ${chooseProject ? "the selected project" : "Settings"}`, async ({
    page,
  }) => {
    await page.setViewportSize({ width: 1440, height: 900 });
    await openStore(page, {
      initial: "ok",
      desktopMode: true,
      restartInto: "migration_failed",
      lang: "en",
    });
    const settings = page
      .locator(".sections")
      .getByRole("link", { name: "Settings", exact: true });
    await page
      .getByRole("button", { name: "Restart core", exact: true })
      .click();
    await settings.click();
    await expect(page.locator("#section-title")).toHaveText("Settings");
    await page.getByRole("button", { name: "Yes, restart" }).click();

    const card = page.locator(".store-startup");
    await expect(card).toBeVisible();
    await expect(page.locator('[data-core="restarting"]')).toHaveCount(0);
    const reconnect = page.getByRole("button", {
      name: "Reconnect",
      exact: true,
    });
    await expect(reconnect).toHaveCount(1);
    await expect(
      card.getByRole("button", { name: "Reconnect", exact: true }),
    ).toBeVisible();
    const restartFailed = page.locator('[data-core="restart-failed"]');
    await expect(restartFailed).toHaveCount(0);
    if (chooseProject) {
      const cached = page
        .locator("#projects")
        .getByRole("link", { name: project.name, exact: true });
      await cached.press("Enter");
      await expect(page).toHaveURL(new RegExp(`project=${project.id}`));
    }

    await page.evaluate(() => window.ADE_TEST_STORE.state("ok"));
    await reconnect.click();
    await expect(page.locator(".sections .system-state")).toHaveText(
      "Core online",
    );
    await expect(card).toHaveCount(0);
    if (chooseProject) {
      await expect(page.locator("#project-title")).toHaveText(project.name);
    } else {
      await expect(page.locator("#section-title")).toHaveText("Settings");
      await expect(settings).toHaveAttribute("aria-current", "page");
    }
    await expect(restartFailed).toHaveCount(0);
  });
}

test("copy waits for an explicit gesture and for clipboard completion", async ({
  page,
}) => {
  await stubClipboard(page);
  await openStore(page, { initial: "migration_failed", lang: "en" });
  const showExport = page.getByRole("button", { name: "Export diagnostics" });
  await expect(showExport).toBeVisible();
  expect(await clipboardWrites(page)).toEqual([]);
  await showExport.click();
  const dialog = page.getByRole("dialog", { name: "Database diagnostics" });
  await dialog.getByRole("button", { name: "Cancel" }).click();
  await expect(showExport).toBeFocused();
  await showExport.click();
  expect(await clipboardWrites(page)).toEqual([]);

  const json = await dialog.getByRole("textbox").inputValue();
  const copy = dialog.getByRole("button", { name: "Copy diagnostics" });
  await copy.click();
  expect(await clipboardWrites(page)).toEqual([json]);
  expect(Object.keys(JSON.parse(json))).toEqual([
    "version",
    "core_state",
    "store_state",
    "schema_version",
    "backup_status",
  ]);
  expect(json).not.toContain(pathCanary);
  expect(json).not.toContain(secretCanary);
  await expect(copy).toBeDisabled();
  await expect(copy).toHaveCSS("cursor", "wait");
  await expect(copy).toHaveCSS("opacity", "0.65");
  await copy.dispatchEvent("click");
  expect(await clipboardWrites(page)).toEqual([json]);
  await expect(dialog.getByRole("status")).toBeEmpty();
  await finishClipboard(page, true);
  await expect(dialog.getByRole("status")).toHaveText("Diagnostics copied.");
  await expect(copy).toBeEnabled();
  await expect(copy).not.toHaveCSS("cursor", "wait");
  await expect(copy).toHaveCSS("opacity", "1");
  await expect(
    dialog.getByRole("link", { name: "Download JSON" }),
  ).toBeVisible();
});

test("refused clipboard writes leave the exact JSON selected for manual copy", async ({
  page,
}) => {
  await stubClipboard(page);
  await openStore(page, { initial: "migration_failed", lang: "en" });
  const showExport = page.getByRole("button", { name: "Export diagnostics" });
  await showExport.click();
  const dialog = page.getByRole("dialog", { name: "Database diagnostics" });
  const field = dialog.getByRole("textbox");
  const json = await field.inputValue();
  expect(await clipboardWrites(page)).toEqual([]);
  await dialog.getByRole("button", { name: "Copy diagnostics" }).click();
  expect(await clipboardWrites(page)).toEqual([json]);
  await finishClipboard(page, false);
  await expect(dialog.getByRole("status")).toHaveText(
    "Could not copy automatically. Select and copy the JSON manually.",
  );
  await expect(field).toBeFocused();
  expect(
    await field.evaluate((el) => {
      if (!(el instanceof HTMLTextAreaElement)) return null;
      return el.value.slice(el.selectionStart, el.selectionEnd);
    }),
  ).toBe(json);
  await page.keyboard.press("Escape");
  await expect(showExport).toBeFocused();
});

test("late clipboard success and refusal leave the reopened preview untouched", async ({
  page,
}) => {
  await stubClipboard(page);
  await openStore(page, { initial: "foreign", lang: "en" });
  const showExport = page.getByRole("button", { name: "Export diagnostics" });
  const dialog = page.getByRole("dialog", { name: "Database diagnostics" });
  const cancel = dialog.getByRole("button", { name: "Cancel" });
  await showExport.click();
  for (const allowed of [true, false]) {
    await dialog.getByRole("button", { name: "Copy diagnostics" }).click();
    await cancel.click();
    await expect(showExport).toBeFocused();
    await showExport.click();
    await finishClipboard(page, allowed);
    await expect(dialog).toBeVisible();
    await expect(dialog.getByRole("status")).toBeEmpty();
    await expect(cancel).toBeFocused();
  }
});

for (const mode of ["accept", "refuse"] as const) {
  test(`the legacy clipboard can ${mode} an explicit copy gesture`, async ({
    page,
  }) => {
    await stubClipboard(page, mode);
    await openStore(page, { initial: "unavailable", lang: "en" });
    await page.getByRole("button", { name: "Export diagnostics" }).click();
    const dialog = page.getByRole("dialog", { name: "Database diagnostics" });
    const field = dialog.getByRole("textbox");
    const copy = dialog.getByRole("button", { name: "Copy diagnostics" });
    const json = await field.inputValue();
    expect(await clipboardWrites(page)).toEqual([]);
    await copy.click();
    expect(await clipboardWrites(page)).toEqual([json]);
    if (mode === "accept") {
      await expect(dialog.getByRole("status")).toHaveText(
        "Diagnostics copied.",
      );
      await expect(copy).toBeFocused();
    } else {
      await expect(dialog.getByRole("status")).toContainText(
        "copy the JSON manually",
      );
      await expect(field).toBeFocused();
    }
  });
}

test("Linux desktop offers selectable diagnostics and reports a missing backup", async ({
  page,
}) => {
  await openStore(page, {
    initial: "migration_failed",
    desktopMode: true,
    backupMissing: true,
    lang: "en",
  });
  const card = page.locator(".store-startup");
  await expect(
    card.getByText(
      "The last recorded pre-upgrade database backup file is missing.",
      {
        exact: true,
      },
    ),
  ).toBeVisible();
  await card.getByRole("button", { name: "Export diagnostics" }).click();
  const dialog = page.getByRole("dialog", { name: "Database diagnostics" });
  await expect(dialog.getByText(/File download is unavailable/)).toBeVisible();
  await expect(dialog.getByRole("link")).toHaveCount(0);
  const output = dialog.getByRole("textbox");
  await expect(output).toHaveValue(/"backup_status": "missing"/);
  await expect(output).toHaveAttribute("readonly", "");
  await dialog.getByRole("button", { name: "Close" }).click();
  await expect(
    card.getByRole("button", { name: "Export diagnostics" }),
  ).toBeFocused();
});

test(
  "an absent desktop core shows the existing connection recovery",
  { tag: "@nightly-webkit" },
  async ({ page }) => {
    await openStore(page, {
      initial: "offline",
      desktopMode: true,
      lang: "en",
    });
    await expect(page.locator('[data-core="failed"]')).toBeVisible();
    await expect(page.locator(".store-startup")).toHaveCount(0);
    await expect(
      page.getByRole("button", { name: "Export diagnostics" }),
    ).toHaveCount(0);
    expect(await page.evaluate(() => window.ADE_TEST_STORE.requests)).toEqual(
      [],
    );
  },
);

for (const lang of ["en", "ru"] as const) {
  for (const [status, en, ru] of [
    [
      "missing",
      "The last recorded pre-upgrade database backup file is missing.",
      "Файл последней учтённой копии базы перед обновлением отсутствует.",
    ],
    [
      "reported",
      "The core reported a database backup made before an upgrade. Its availability for recovery is unconfirmed.",
      "Ядро сообщило о копии базы перед обновлением. Возможность восстановления из неё не подтверждена.",
    ],
    [
      "unreported",
      "The core did not report a pre-upgrade database backup.",
      "Ядро не сообщило о копии базы перед обновлением.",
    ],
    [
      "unknown",
      "The status of the pre-upgrade database backup is unknown.",
      "Состояние копии базы перед обновлением неизвестно.",
    ],
  ] as const) {
    test(
      `describes a ${status} pre-upgrade backup in ${lang}`,
      { tag: "@nightly-webkit" },
      async ({ page }) => {
        await openStore(page, {
          initial: "migration_failed",
          desktopMode: true,
          backupMissing: status === "missing",
          backup:
            status === "reported" || status === "unknown" ? status : undefined,
          lang,
        });
        const card = page.locator(".store-startup-card");
        await expect(
          card.getByText(lang === "en" ? en : ru, { exact: true }),
        ).toBeVisible();
        await card
          .getByRole("button", {
            name: lang === "en" ? "Export diagnostics" : "Экспорт диагностики",
            exact: true,
          })
          .click();
        const dialog = page.getByRole("dialog");
        const output = await dialog.getByRole("textbox").inputValue();
        expect(JSON.parse(output)).toEqual({
          version: 1,
          core_state: "degraded",
          store_state: "migration_failed",
          schema_version: 26,
          backup_status: status,
        });
      },
    );
  }

  for (const held of [false, true]) {
    test(`startup diagnostics${held ? " of a held store" : ""} fit the shell in ${lang}`, async ({
      page,
    }, info) => {
      await openStore(page, {
        initial: held ? "locked" : "store_too_new",
        lang,
      });
      const card = page.locator(".store-startup-card");
      await expect(card.getByRole("heading")).toHaveText(
        held
          ? lang === "en"
            ? "The database is in use"
            : "База данных занята"
          : lang === "en"
            ? "This database needs a newer version of ADE"
            : "Для этой базы данных нужна более новая версия ADE",
      );
      for (const width of [390, 1024, 1200, 1440]) {
        await page.setViewportSize({
          width,
          height: width === 390 ? 844 : 900,
        });
        await expect(card).toBeVisible();
        await expect
          .poll(() => card.evaluate((el) => el.scrollWidth <= el.clientWidth))
          .toBe(true);
        if (width >= 1024)
          await expect(page.locator("main > .rail")).toBeVisible();
        if (width >= 1200)
          await expect(page.locator(".sections")).toBeVisible();
        await shot(page, {
          path: info.outputPath(
            `${info.project.name}-store-${held ? "locked-" : ""}${lang}-${width}.png`,
          ),
          animations: "disabled",
        });
        if (width === 1024) {
          await page.locator(".topbar-menu").click();
          await expect(page.getByRole("dialog")).toBeVisible();
          await shot(page, {
            path: info.outputPath(
              `${info.project.name}-store-${held ? "locked-" : ""}${lang}-1024-menu.png`,
            ),
            animations: "disabled",
          });
          await page.keyboard.press("Escape");
          await expect(page.getByRole("dialog")).toBeHidden();
        }
        const showExport = card.getByRole("button", {
          name: lang === "en" ? "Export diagnostics" : "Экспорт диагностики",
        });
        await showExport.click();
        const dialog = page.getByRole("dialog", {
          name:
            lang === "en" ? "Database diagnostics" : "Диагностика базы данных",
        });
        await expect(
          dialog.getByRole("button", {
            name:
              lang === "en" ? "Copy diagnostics" : "Скопировать диагностику",
          }),
        ).toBeVisible();
        await expect
          .poll(() => dialog.evaluate((el) => el.scrollWidth <= el.clientWidth))
          .toBe(true);
        await shot(page, {
          path: info.outputPath(
            `${info.project.name}-store-export-${held ? "locked-" : ""}${lang}-${width}.png`,
          ),
          animations: "disabled",
        });
        await page.keyboard.press("Escape");
        await expect(dialog).toBeHidden();
        await expect(showExport).toBeFocused();
      }
    });
  }
}
