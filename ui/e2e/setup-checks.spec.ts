import { expect, test, type Page, type TestInfo } from "@playwright/test";
import { once, type EventEmitter } from "node:events";
import { createServer, type IncomingMessage, type Server } from "node:http";
import { createRequire } from "node:module";
import type {
  Common_Account,
  Common_Project,
  Common_Grant,
} from "../src/ipc/wire.generated";
import {
  addCoreBridge,
  fixtureBuild,
  shot,
  type FixtureBuild,
} from "./support/core-build";

const at = "2026-01-01T00:00:00.000Z";
const later = "2026-01-01T00:00:01.000Z";
const epoch = "01a254bc-f780-7000-8000-5eed00000000";
const root = "/synthetic/projects";
const project: Common_Project = {
  id: "01a254bc-f780-7001-8001-5eed00000001",
  key: "sample",
  name: "Sample project",
  path: root + "/sample",
  canonical_path: root + "/sample",
  common_dir: root + "/sample/.git",
  default_branch: "main",
  state: "ok",
  summary: {
    worktrees: {
      total: 1,
      sibling: 0,
      external: 0,
      missing: 0,
      possible_survivors: 0,
    },
    terminals: { running: 0 },
  },
  added_at: at,
  agent_mode: "single",
};
const account: Common_Account = {
  id: "01a254bc-f780-7002-8002-5eed00000002",
  client: "codex",
  label: "Synthetic account detail",
  kind: "subscription",
  overage: "none",
  home: {
    path: "/synthetic/account-home",
    canonical_path: "/synthetic/account-home",
    location: "ade",
    origin: "created",
    state: "ok",
  },
  is_default: true,
  sign_in: {
    state: "configured",
    source: "credential_present",
    method: null,
    checked_at: null,
    identity: null,
    plan: null,
    expires_at: null,
  },
  limits: null,
  projection: "none",
  created_at: at,
  updated_at: at,
};
const limits = {
  max_frame_bytes: 4_194_304,
  max_inflight: 64,
  max_input_bytes: 65_536,
  input_queue_bytes: 1_048_576,
  max_snapshot_bytes: 2_097_152,
  max_outbound_bytes: 16_777_216,
  journal_events: 10_000,
  journal_ms: 600_000,
  max_sub_pending: 2000,
  hello_timeout_ms: 5000,
};
type Request = { t: string; id?: number; op?: string; args?: unknown };
type Options = {
  candidate?: boolean;
  creation?: boolean;
  existing?: boolean;
  phone?: boolean;
  ops?: Common_Grant["ops"];
  holdFirstDetection?: boolean;
  refresh?: "stale" | "fail" | "profile-output" | "fallback";
  windowsStub?: boolean;
  registrationPath?: string;
  client?: { installed: boolean; program: string };
};

const profileOutput = "The login-shell profile wrote output";

function fixture(options: Options = {}) {
  const requests: Request[] = [];
  const core = {
    version: "0.1.0",
    build: fixtureBuild().build,
    instance_id: epoch,
    boot: "fixture",
    state: "ready",
    started_at: at,
  };
  const environment = (read_at: string) => ({
    source:
      read_at === later && options.refresh === "fallback"
        ? "inherited"
        : "login_shell",
    warning:
      read_at === later && options.refresh === "fallback"
        ? profileOutput + ". The login-shell probe timed out"
        : read_at === later && options.refresh === "profile-output"
          ? profileOutput
          : null,
    read_at,
  });
  let installed = Boolean(options.existing);
  let readAt = at;
  let projectsRoot = root;
  let ev = 1;
  const status = () => ({
    core,
    store: {
      state: "ok",
      schema_version: 27,
      path: "/synthetic/store",
      last_backup: null,
    },
    environment: environment(readAt),
    git: { available: installed, version: null },
    projects_root: projectsRoot,
  });
  let release = () => {};
  const held = new Promise<void>((resolve) => {
    release = resolve;
  });
  let detections = 0;
  let heldStatus: Promise<void> | undefined;

  async function answer(frame: Request) {
    if (frame.t === "hello")
      return {
        t: "welcome",
        protocol: 1,
        core,
        features: options.creation
          ? ["accounts", "create_project"]
          : ["accounts"],
        limits,
        principal: options.phone
          ? { kind: "phone", via: "phone-session" }
          : { kind: "owner", via: "peer" },
        grants: [{ ops: options.ops ?? ["*"], scope: { kind: "all" } }],
      };
    if (frame.t !== "req") return;
    requests.push(frame);
    const reply = (result: object) => ({
      t: "res",
      id: frame.id,
      ok: true,
      ev,
      result,
    });
    const error = (code: string) => ({
      t: "res",
      id: frame.id,
      ok: false,
      ev,
      error: {
        code,
        message: "Synthetic failure at /synthetic/program",
        retryable: false,
        admitted: false,
        details: {},
      },
    });
    switch (frame.op) {
      case "core.status": {
        const result = { ...status(), limits };
        const wait = heldStatus;
        heldStatus = undefined;
        if (wait) await wait;
        return reply(result);
      }
      case "core.reload_environment":
        if (options.windowsStub) return error("os_error");
        if (options.refresh === "fail") return error("timeout");
        if (options.refresh !== "stale") readAt = later;
        return reply({ environment: environment(later) });
      case "events.subscribe":
        return reply({
          sub: 1,
          cursor: { epoch, ev },
          snapshot: {
            core: status(),
            projects: options.existing ? [project] : [],
            terminals: [],
            operations: [],
            worktrees: [],
            accounts: [],
          },
        });
      case "events.unsubscribe":
        return reply({ sub: 1 });
      case "account.client_icons":
        return reply({ icons: [] });
      case "account.list":
        return reply({ accounts: installed ? [account] : [] });
      case "account.detect": {
        if (options.windowsStub) return error("unsupported");
        const present = installed;
        if (++detections === 1 && options.holdFirstDetection) await held;
        return reply({
          clients: [
            {
              client: "codex",
              installed: present,
              launch_available: true,
              program: present ? "/synthetic/program" : null,
              version: null,
              home_variable: null,
              default_home: "/synthetic/client-home",
              multi_account: true,
              checked_at: readAt,
              ...options.client,
            },
          ],
          candidates: [],
          scan_partial: false,
        });
      }
      case "terminal.list":
        return reply({ terminals: [] });
      case "project.register": {
        const { registrationPath } = options;
        const args = frame.args as { path?: string } | undefined;
        if (!registrationPath || args?.path !== registrationPath)
          return error("unsupported");
        return reply({
          outcome: "registered",
          project: {
            ...project,
            path: registrationPath,
            canonical_path: registrationPath,
            common_dir: `${registrationPath}/.git`,
          },
        });
      }
      default:
        return error("unsupported");
    }
  }
  return {
    requests,
    answer,
    changeProjectsRoot(path: string) {
      projectsRoot = path;
      return {
        t: "evt",
        sub: 1,
        ev: ++ev,
        name: "core.updated",
        data: status(),
      };
    },
    release: () => release(),
    holdNextStatus() {
      let respond = () => {};
      heldStatus = new Promise<void>((resolve) => {
        respond = resolve;
      });
      return respond;
    },
    fix: () => {
      installed = true;
    },
  };
}

type Bridge = FixtureBuild & { candidate: boolean; project: Common_Project };
function desktopBridge({ desktop, candidate, project }: Bridge) {
  const receive = window as typeof window & {
    adeSetupFrame: (request: Request) => Promise<object | undefined>;
    adeSetupDisconnect?: () => void;
    adeSetupDetectionsDelivered?: number;
    adeSetupLastStatusDelivered?: number;
    adeSetupRefreshRequested?: boolean;
    adeSetupEvent?: (frame: object) => void;
  };
  const callbacks = new Map<number, (message: unknown) => void>();
  let nextCallback = 1;
  let channel: ((message: unknown) => void) | undefined;
  let index = 0;
  let disconnected = false;
  const encoder = new TextEncoder();
  const decoder = new TextDecoder();
  function send(type: number, frame: object) {
    const payload = encoder.encode(JSON.stringify(frame));
    const message = new Uint8Array(payload.length + 1);
    message[0] = type;
    message.set(payload, 1);
    channel?.({ index: index++, message });
  }
  receive.adeSetupDisconnect = () => {
    disconnected = true;
    send(255, { reason: "fixture" });
  };
  receive.adeSetupEvent = (frame) => send(0, frame);
  Object.assign(window, {
    isTauri: true,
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
          case "desktop_build":
            return desktop;
          case "list_repositories":
            return candidate
              ? [{ name: project.name, path: project.path }]
              : [];
          case "core_open": {
            if (disconnected) throw new Error("Synthetic core disconnected");
            const { channel: opened } = args as { channel: { id: number } };
            channel = callbacks.get(opened.id);
            index = 0;
            return { conn: 1 };
          }
          case "core_send": {
            const body = args as Uint8Array;
            const frame = JSON.parse(
              decoder.decode(body.subarray(1)),
            ) as Request;
            if (frame.op === "core.reload_environment")
              receive.adeSetupRefreshRequested = true;
            void receive.adeSetupFrame(frame).then((response) => {
              if (!response || disconnected) return;
              send(0, response);
              if (frame.op === "core.status")
                receive.adeSetupLastStatusDelivered = frame.id;
              if (frame.op === "account.detect")
                receive.adeSetupDetectionsDelivered =
                  (receive.adeSetupDetectionsDelivered ?? 0) + 1;
            });
            return null;
          }
          default:
            return null;
        }
      },
    },
  });
}

async function openDesktop(page: Page, options: Options = {}) {
  const core = fixture(options);
  await page.exposeFunction("adeSetupFrame", core.answer);
  await addCoreBridge(page, desktopBridge, {
    candidate: Boolean(options.candidate),
    project,
  });
  await page.goto("/");
  await expect(page.locator("#projects")).toBeVisible();
  await expect(page.locator("[data-new-project]")).toBeEnabled();
  return core;
}

async function capture(
  page: Page,
  info: TestInfo,
  locale: string,
  width: number,
  suffix = "",
) {
  await page.evaluate(() => document.fonts.ready.then(() => undefined));
  await shot(page, {
    path: info.outputPath(
      `setup-${info.project.name}-${locale}-${width}${suffix}.png`,
    ),
    fullPage: width === 390,
    animations: "disabled",
  });
}

function panel(page: Page) {
  return page.locator(".setup-checks");
}

type PairedSocket = {
  protocol: string;
  on(event: "message", receive: (message: Buffer) => Promise<void>): void;
  on(event: "error", receive: () => void): void;
  send(message: string, done: (error?: Error) => void): void;
  terminate(): void;
};

type PairedServer = EventEmitter & {
  clients: ReadonlySet<PairedSocket>;
  close(done: () => void): void;
};

function pairedServer(listener: Server) {
  // A mock-only WebSocketRoute copies the offered protocol into its fake
  // socket. Use Playwright's pinned WebSocket server for a real HTTP upgrade.
  const require = createRequire(import.meta.url);
  const fromTest = createRequire(
    require.resolve("@playwright/test/package.json"),
  );
  const fromPlaywright = createRequire(
    fromTest.resolve("playwright/package.json"),
  );
  const { wsServer } = fromPlaywright("playwright-core/lib/utilsBundle") as {
    wsServer: new (options: {
      server: Server;
      path: string;
      handleProtocols: (protocols: Set<string>) => string | false;
      verifyClient: (
        info: { req: IncomingMessage },
        done: (accepted: boolean, status: number) => void,
      ) => void;
    }) => PairedServer;
  };
  return new wsServer({
    server: listener,
    path: "/core",
    handleProtocols: (protocols) =>
      protocols.has("ade-core.1") ? "ade-core.1" : false,
    verifyClient: ({ req }, done) => {
      const address = listener.address();
      const host =
        address && typeof address !== "string"
          ? `${address.address}:${address.port}`
          : null;
      done(
        host !== null &&
          req.headers.host === host &&
          req.headers.origin === `http://${host}`,
        403,
      );
    },
  });
}

const pairedTest = test.extend<{
  paired: {
    origin: string;
    negotiated: string[];
    core: ReturnType<typeof fixture>;
  };
}>({
  async paired({ baseURL }, use, info) {
    if (!baseURL)
      throw new Error("The paired setup fixture needs the preview origin");
    const preview = new URL(baseURL);
    if (
      preview.protocol !== "http:" ||
      preview.hostname !== "127.0.0.1" ||
      preview.username ||
      preview.password
    )
      throw new Error("The paired setup fixture needs a loopback preview");

    const core = fixture({
      phone: true,
      ops: [
        "core.status",
        "events.subscribe",
        "account.detect",
        "core.reload_environment",
      ],
    });
    const negotiated: string[] = [];
    let hellos = 0;
    let welcomes = 0;
    let stage = "listener startup";
    let fixtureFailed = false;
    const assets = new AbortController();
    const listener = createServer(async (request, response) => {
      if (request.method !== "GET" && request.method !== "HEAD") {
        response.writeHead(405, { Allow: "GET, HEAD" }).end();
        return;
      }
      try {
        const target = request.url;
        if (!target?.startsWith("/") || target.startsWith("//")) {
          response.writeHead(400).end();
          return;
        }
        const upstream = new URL(target, preview);
        if (upstream.origin !== preview.origin) {
          response.writeHead(400).end();
          return;
        }
        if (upstream.pathname === "/core") {
          response
            .writeHead(426, { Connection: "Upgrade", Upgrade: "websocket" })
            .end();
          return;
        }
        const asset = await fetch(upstream, {
          headers: { Connection: "close" },
          redirect: "error",
          signal: assets.signal,
        });
        let body = Buffer.from(await asset.arrayBuffer());
        if (upstream.pathname === "/" && asset.ok) {
          const html = body.toString("utf8");
          if (!html.includes("<head>")) throw new Error("Missing preview head");
          body = Buffer.from(
            html.replace(
              "<head>",
              '<head><meta name="ade-core" content="lan">',
            ),
          );
          stage = "index served";
        }
        response.writeHead(asset.status, {
          "Content-Type":
            asset.headers.get("content-type") ?? "application/octet-stream",
          "Content-Length": body.length,
          "Cache-Control": "no-store",
        });
        response.end(request.method === "HEAD" ? undefined : body);
      } catch {
        if (assets.signal.aborted) return;
        stage = "preview response failed";
        response.writeHead(502).end();
      }
    });
    const server = pairedServer(listener);
    server.on("error", () => {
      stage = "listener error";
    });
    server.on("connection", (socket: PairedSocket) => {
      negotiated.push(socket.protocol);
      stage = "upgraded";
      socket.on("error", () => {
        stage = "socket error";
      });
      socket.on("message", async (message) => {
        try {
          const frame = JSON.parse(message.toString()) as Request;
          const hello = frame.t === "hello";
          if (hello) {
            hellos += 1;
            stage = "hello received";
          }
          const response = await core.answer(frame);
          if (response) {
            socket.send(JSON.stringify(response), (error) => {
              if (hello) {
                if (!error) welcomes += 1;
                stage = error ? "welcome send failed" : "welcome sent";
              }
            });
          }
        } catch {
          stage = "frame handling failed";
          socket.terminate();
        }
      });
    });

    try {
      listener.listen(0, "127.0.0.1");
      await once(listener, "listening");
      const address = listener.address();
      if (!address || typeof address === "string")
        throw new Error("The paired setup fixture has no loopback port");
      stage = "listener ready";
      await use({
        origin: `http://127.0.0.1:${address.port}`,
        negotiated,
        core,
      });
    } catch (error) {
      fixtureFailed = true;
      throw error;
    } finally {
      assets.abort();
      for (const socket of server.clients) socket.terminate();
      const closed = Promise.all([
        new Promise<void>((resolve) => server.close(resolve)),
        new Promise<void>((resolve) => listener.close(() => resolve())),
      ]);
      listener.closeAllConnections();
      await closed;
      if (fixtureFailed || info.status !== info.expectedStatus) {
        await info.attach("paired-fixture-stage", {
          body: JSON.stringify({
            stage,
            connections: negotiated.length,
            hellos,
            welcomes,
          }),
          contentType: "application/json",
        });
      }
    }
  },
});

for (const [locale, check, missing] of [
  ["en-US", "Check setup", "Missing"],
  ["ru-RU", "Проверить", "Не найдено"],
] as const) {
  const ru = locale === "ru-RU";
  const intro = ru
    ? `Git-репозитории, найденные прямо в ${root}. Добавьте нужные в список adehq.`
    : `adehq found these Git repositories directly under ${root}. Add the ones you want to see in the project list.`;
  const settingsHint = ru
    ? "Папку проектов можно изменить в «Настройках»."
    : "You can change the projects folder in Settings.";
  const empty = ru
    ? `В ${root} нет Git-репозиториев. Укажите путь через «Добавить существующий».`
    : `No Git repositories found in ${root}. Use Add existing to enter a path.`;

  for (const width of [390, 1024, 1200, 1440]) {
    test.describe(`setup at ${width}px in ${locale}`, () => {
      test.use({
        locale,
        viewport: { width, height: width === 390 ? 844 : 900 },
        hasTouch: width === 390,
        isMobile: width === 390,
        userAgent: "Mozilla/5.0 (X11; Linux x86_64)",
      });
      test("shows guidance within the projects rail", async ({
        page,
      }, info) => {
        const core = await openDesktop(page);
        const button = panel(page).getByRole("button", { name: check });
        if (width === 390) await button.tap();
        else {
          await button.focus();
          await page.keyboard.press("Enter");
        }
        await expect(
          panel(page).getByText(missing, { exact: true }),
        ).toHaveCount(2);
        await expect(
          panel(page).locator('[data-setup-result="reportedUnavailable"]'),
        ).toBeVisible();
        await expect(panel(page)).not.toContainText("/synthetic");
        expect(
          core.requests.filter(({ op }) => op === "core.reload_environment"),
        ).toEqual([]);
        expect(
          await page.evaluate(() => document.documentElement.scrollWidth),
        ).toBeLessThanOrEqual(width);
        expect(
          await panel(page).evaluate(
            (element) => element.scrollWidth - element.clientWidth,
          ),
        ).toBe(0);
        if (width >= 1200)
          await expect(page.locator(".workspace > .sections")).toBeVisible();
        const discovery = page.locator(".first-run");
        await expect(discovery.getByText(empty, { exact: true })).toBeVisible();
        await expect(discovery.getByText(intro, { exact: true })).toHaveCount(
          0,
        );
        await expect(discovery.locator("[data-projects-root-hint]")).toHaveText(
          settingsHint,
        );
        await expect(discovery.getByRole("button")).toHaveCount(0);
        await capture(page, info, locale, width);
        if (width === 1024) {
          await page.locator(".topbar-menu").click();
          await expect(page.locator(".drawer[open]")).toBeVisible();
          await capture(page, info, locale, width, "-navigation");
        }
      });

      test("offers to add discovered repositories", async ({ page }, info) => {
        await openDesktop(page, { candidate: true });
        const discovery = page.locator(".first-run");
        await expect(discovery.getByText(intro, { exact: true })).toBeVisible();
        await expect(discovery.getByText(empty, { exact: true })).toHaveCount(
          0,
        );
        await expect(discovery.locator("[data-projects-root-hint]")).toHaveText(
          settingsHint,
        );
        await expect(
          discovery.getByRole("button", {
            name: ru
              ? `Добавить ${project.name} в adehq`
              : `Add ${project.name} to adehq`,
            exact: true,
          }),
        ).toBeVisible();
        expect(
          await page.evaluate(() => document.documentElement.scrollWidth),
        ).toBeLessThanOrEqual(width);
        await capture(page, info, locale, width, "-candidates");
      });
    });
  }

  // What no language changes runs in one.
  if (ru)
    test(`an empty scan offers New project when creation is available in ${locale}`, async ({
      page,
    }, info) => {
      await page.setViewportSize({ width: 390, height: 844 });
      await page.addInitScript(
        (lang) => localStorage.setItem("ade.ui.language.v1", lang),
        "ru",
      );
      await openDesktop(page, { creation: true });
      const discovery = page.locator(".first-run");
      const emptyWithCreation = `В ${root} нет Git-репозиториев. Создайте проект или укажите папку через «Новый проект».`;
      await expect(
        discovery.getByText(emptyWithCreation, { exact: true }),
      ).toBeVisible();
      await expect(discovery.getByText(empty, { exact: true })).toHaveCount(0);
      await expect(discovery.getByText(intro, { exact: true })).toHaveCount(0);
      await expect(discovery.locator("[data-projects-root-hint]")).toHaveText(
        settingsHint,
      );
      await expect(discovery.getByRole("button")).toHaveCount(0);
      await capture(page, info, locale, 390, "-creation");
    });
}

test.describe("setup behavior", () => {
  test.use({ locale: "en-US", viewport: { width: 1440, height: 900 } });

  test("Add existing clears its hint and path on Cancel, Escape, and success", async ({
    page,
  }) => {
    const currentRoot = "/synthetic/current-root";
    const registrationPath = `${currentRoot}/sample`;
    const core = await openDesktop(page, { registrationPath });
    const open = page.getByRole("button", {
      name: "Add existing",
      exact: true,
    });
    const dialog = page.locator("#projects .rail-heading dialog.core-dialog");
    const path = dialog.locator('input[name="path"]');
    const hint = dialog.getByText(/^Choose a Git repository under /);
    const registrations = () =>
      core.requests.filter(({ op }) => op === "project.register");

    async function expectClosed() {
      await expect(dialog).toBeHidden();
      await expect(hint).toHaveCount(0);
      await expect(path).toHaveValue("");
    }

    async function openAt(projectsRoot: string) {
      await open.click();
      await expect(
        page.getByRole("dialog", { name: "Add existing" }),
      ).toBeVisible();
      await expect(hint).toHaveText(
        `Choose a Git repository under ${projectsRoot}, outside .worktrees.`,
      );
      await expect(path).toHaveValue(`${projectsRoot}/`);
    }

    await expectClosed();
    await openAt(root);
    await path.fill(`${root}/cancelled`);
    await dialog.getByRole("button", { name: "Cancel", exact: true }).click();
    await expectClosed();
    expect(registrations()).toHaveLength(0);

    await page.evaluate((event) => {
      const receive = window as typeof window & {
        adeSetupEvent: (frame: object) => void;
      };
      receive.adeSetupEvent(event);
    }, core.changeProjectsRoot(currentRoot));
    await expect(page.locator(".first-run")).toContainText(currentRoot);
    await expectClosed();
    await openAt(currentRoot);
    await path.fill(`${currentRoot}/escaped`);
    await path.press("Escape");
    await expectClosed();
    expect(registrations()).toHaveLength(0);

    await openAt(currentRoot);
    await path.fill(`  ${registrationPath}  `);
    await dialog.getByRole("button", { name: "Add", exact: true }).click();
    await expectClosed();
    expect(registrations().map(({ args }) => args)).toEqual([
      { path: registrationPath },
    ]);
    await openAt(currentRoot);
    await dialog.getByRole("button", { name: "Cancel", exact: true }).click();
    await expectClosed();
    expect(registrations()).toHaveLength(1);
  });

  for (const input of ["double-click", "repeated Enter"] as const) {
    test(`keeps the first check read-only on ${input}`, async ({ page }) => {
      const core = await openDesktop(page, { holdFirstDetection: true });
      const setup = panel(page);
      const check = setup.getByRole("button", {
        name: /^Check (setup|again)$/,
      });
      await expect(check).toBeVisible();
      const before = await check.boundingBox();
      if (input === "double-click") await check.dblclick();
      else {
        await check.focus();
        await page.keyboard.down("Enter");
        await page.keyboard.down("Enter");
        await page.keyboard.up("Enter");
        await expect(check).toBeFocused();
      }
      const refresh = setup.getByRole("button", {
        name: "Refresh environment and check",
      });
      await expect(refresh).toBeEnabled();
      await expect(check).toBeDisabled();
      // The pressed button springs back past its place: wait until it rests.
      await check.evaluate(async (button) => {
        await Promise.allSettled(
          button.getAnimations().map((animation) => animation.finished),
        );
      });
      expect((await check.boundingBox())?.y).toBe(before?.y);
      expect((await refresh.boundingBox())?.y).toBeGreaterThan(before?.y ?? 0);
      core.release();
      await expect(setup.getByText("Missing", { exact: true })).toHaveCount(2);
      expect(
        core.requests.filter(({ op }) => op === "account.detect"),
      ).toHaveLength(1);
      expect(
        core.requests.filter(({ op }) => op === "core.reload_environment"),
      ).toHaveLength(0);
    });
  }

  test("explicit refresh verifies Git and rechecks clients without applying an older reply", async ({
    page,
  }) => {
    const core = await openDesktop(page, {
      candidate: true,
      holdFirstDetection: true,
    });
    const setup = panel(page);
    const discovery = page.getByRole("heading", {
      name: "Repositories in the projects folder",
    });
    await expect(discovery).toBeVisible();
    await expect(
      page.getByRole("button", { name: "Add Sample project to adehq" }),
    ).toBeVisible();
    await setup.getByRole("button", { name: "Check setup" }).click();
    await expect
      .poll(
        () => core.requests.filter(({ op }) => op === "account.detect").length,
      )
      .toBe(1);
    await expect(setup.getByText("Last reported unavailable")).toBeVisible();
    core.fix();
    await setup
      .getByRole("button", { name: "Refresh environment and check" })
      .click();
    await expect(setup.getByText("Found", { exact: true })).toHaveCount(3);
    expect(
      core.requests
        .filter(({ op }) => op === "account.detect")
        .map(({ args }) => args),
    ).toEqual([{ rescan: true }, { rescan: true }]);
    const ops = core.requests.map(({ op }) => op);
    const refresh = ops.indexOf("core.reload_environment");
    expect(refresh).toBeGreaterThan(0);
    expect(ops.lastIndexOf("core.status")).toBeGreaterThan(refresh);
    expect(ops.lastIndexOf("account.detect")).toBeGreaterThan(refresh);
    core.release();
    await expect
      .poll(() =>
        page.evaluate(() => Reflect.get(window, "adeSetupDetectionsDelivered")),
      )
      .toBe(2);
    await expect(setup.getByText("Found", { exact: true })).toHaveCount(3);
    await expect(setup).not.toContainText(
      /Synthetic account detail|\/synthetic/,
    );
    await setup.getByRole("button", { name: "Skip" }).click();
    await expect(setup).toHaveCount(0);
    await expect(discovery).toBeVisible();
    expect(
      core.requests.filter(({ op }) => op === "core.reload_environment"),
    ).toHaveLength(1);
  });

  test("confirms Git and rescans clients after nonfatal login-shell profile output", async ({
    page,
  }) => {
    const core = await openDesktop(page, { refresh: "profile-output" });
    const setup = panel(page);
    await setup.getByRole("button", { name: "Check setup" }).click();
    await expect(setup.getByText("Missing", { exact: true })).toHaveCount(2);
    core.fix();
    await setup
      .getByRole("button", { name: "Refresh environment and check" })
      .click();
    await expect(setup.getByText("Found", { exact: true })).toHaveCount(3);
    await expect(setup).not.toContainText(profileOutput);
    expect(
      core.requests
        .filter(({ op }) => op === "account.detect")
        .map(({ args }) => args),
    ).toEqual([{ rescan: true }, { rescan: true }]);
    const ops = core.requests.map(({ op }) => op);
    const refresh = ops.indexOf("core.reload_environment");
    expect(refresh).toBeGreaterThan(0);
    expect(ops.lastIndexOf("account.detect")).toBeGreaterThan(refresh);
  });

  for (const refresh of ["stale", "fail", "fallback"] as const) {
    test(`reports unknown Git after a ${refresh} refresh outcome`, async ({
      page,
    }) => {
      const core = await openDesktop(page, { refresh });
      const setup = panel(page);
      await setup.getByRole("button", { name: "Check setup" }).click();
      await expect(setup.getByText("Last reported unavailable")).toBeVisible();
      core.fix();
      await setup
        .getByRole("button", { name: "Refresh environment and check" })
        .click();
      await expect(
        setup.getByText("Could not confirm Git after the environment refresh."),
      ).toBeVisible();
      await expect(setup.getByText("Last reported unavailable")).toHaveCount(0);
      await expect(setup.getByText("Unknown", { exact: true })).toHaveCount(2);
      expect(
        core.requests.filter(({ op }) => op === "account.detect"),
      ).toHaveLength(1);
    });
  }

  test.describe("Windows desktop setup", () => {
    test.use({ userAgent: "Mozilla/5.0 (Windows NT 10.0; Win64; x64)" });

    test("keeps PowerShell guidance when the environment refresh fails", async ({
      page,
    }) => {
      const core = await openDesktop(page, { windowsStub: true });
      const setup = panel(page);
      await setup.getByRole("button", { name: "Check setup" }).click();
      await expect(setup.getByText("Unavailable", { exact: true })).toHaveCount(
        2,
      );
      await setup
        .getByRole("button", { name: "Refresh environment and check" })
        .click();
      await expect(setup.getByText("Unknown", { exact: true })).toHaveCount(2);
      await expect(
        setup.getByText("Could not confirm Git after the environment refresh."),
      ).toBeVisible();
      await expect(
        setup.getByText(/git --version in PowerShell/),
      ).toBeVisible();
      await expect(
        setup.getByText(/verify it starts from PowerShell/),
      ).toBeVisible();
      await expect(setup.getByText("Found", { exact: true })).toHaveCount(0);
      await expect(setup).not.toContainText("/synthetic/program");
      expect(
        core.requests.filter(({ op }) => op === "core.reload_environment"),
      ).toHaveLength(1);
      expect(
        core.requests.filter(({ op }) => op === "account.detect"),
      ).toHaveLength(1);
    });
  });

  test("skipping during the pre-refresh status prevents the reload after the reply", async ({
    page,
  }) => {
    const core = await openDesktop(page);
    const setup = panel(page);
    await setup.getByRole("button", { name: "Check setup" }).click();
    await expect(setup.getByText("Missing", { exact: true })).toHaveCount(2);
    const nextRequest = core.requests.length;
    const respond = core.holdNextStatus();
    await setup
      .getByRole("button", { name: "Refresh environment and check" })
      .click();
    const baselineId = () =>
      core.requests.slice(nextRequest).find(({ op }) => op === "core.status")
        ?.id;
    await expect.poll(baselineId).toBeDefined();
    expect(
      core.requests.some(({ op }) => op === "core.reload_environment"),
    ).toBe(false);

    await setup.getByRole("button", { name: "Skip" }).click();
    await expect(setup).toHaveCount(0);
    respond();
    await expect
      .poll(() =>
        page.evaluate(() => Reflect.get(window, "adeSetupLastStatusDelivered")),
      )
      .toBe(baselineId());
    expect(
      await page.evaluate(() =>
        Reflect.get(window, "adeSetupRefreshRequested"),
      ),
    ).toBeUndefined();
    expect(
      core.requests.some(({ op }) => op === "core.reload_environment"),
    ).toBe(false);
  });

  test("allows skip before checking with zero candidates and remembers it in this window", async ({
    page,
  }) => {
    const core = await openDesktop(page);
    await expect(page.getByText(/No Git repositories found/)).toBeVisible();
    await panel(page).getByRole("button", { name: "Skip" }).click();
    await expect(panel(page)).toHaveCount(0);
    await expect(page.locator("#projects-heading")).toBeFocused();
    expect(
      core.requests.some(({ op }) =>
        ["core.reload_environment", "account.detect", "account.list"].includes(
          op ?? "",
        ),
      ),
    ).toBe(false);
    await page.reload();
    await expect(page.getByText(/No Git repositories found/)).toBeVisible();
    await expect(panel(page)).toHaveCount(0);
  });

  test("leaves an established project list and setup alone", async ({
    page,
  }) => {
    const core = await openDesktop(page, { existing: true, candidate: true });
    await expect(
      page.getByRole("link", { name: "Sample project", exact: true }),
    ).toBeVisible();
    await expect(panel(page)).toHaveCount(0);
    expect(
      core.requests.some(
        ({ op }) => op === "account.detect" || op === "core.reload_environment",
      ),
    ).toBe(false);
  });

  test("clears results on disconnect and keeps skip available", async ({
    page,
  }) => {
    const core = await openDesktop(page, { holdFirstDetection: true });
    await panel(page).getByRole("button", { name: "Check setup" }).click();
    await expect(
      panel(page).getByText("Last reported unavailable"),
    ).toBeVisible();
    await page.evaluate(() => Reflect.get(window, "adeSetupDisconnect")());
    await expect(
      panel(page).getByRole("button", { name: "Check again" }),
    ).toBeDisabled();
    await expect(panel(page).getByRole("status")).toContainText("disconnected");
    core.release();
    await expect(
      panel(page).getByText("Last reported unavailable"),
    ).toHaveCount(0);
    await panel(page).getByRole("button", { name: "Skip" }).click();
    await expect(panel(page)).toHaveCount(0);
  });

  test("allows a local owner with only read grants to recheck without refreshing", async ({
    page,
  }) => {
    const core = await openDesktop(page, {
      ops: ["core.status", "events.subscribe", "account.list"],
    });
    const setup = panel(page);
    await setup.getByRole("button", { name: "Check setup" }).click();
    await expect(setup.getByText("Unavailable", { exact: true })).toBeVisible();
    await expect(
      setup.getByRole("link", { name: "Open Accounts" }),
    ).toHaveAttribute("href", /settings=accounts/);
    await setup.getByRole("button", { name: "Check again" }).click();
    await expect
      .poll(
        () => core.requests.filter(({ op }) => op === "account.list").length,
      )
      .toBe(2);
    expect(
      core.requests.some(
        ({ op }) => op === "account.detect" || op === "core.reload_environment",
      ),
    ).toBe(false);
  });

  pairedTest(
    "a paired browser uses only granted reads and never offers refresh",
    async ({ page, paired: { origin, negotiated, core } }) => {
      await page.addInitScript(() =>
        localStorage.setItem("ade.lan.device.v1", "fixture-session"),
      );
      await page.goto(origin);
      const setup = panel(page);
      await setup.getByRole("button", { name: "Check setup" }).click();
      expect(negotiated).toEqual(["ade-core.1", "ade-core.1"]);
      await expect(setup.getByText("Missing", { exact: true })).toBeVisible();
      await expect(
        setup.getByText("Unavailable", { exact: true }),
      ).toBeVisible();
      await expect(
        setup.getByRole("button", { name: "Refresh environment and check" }),
      ).toHaveCount(0);
      await expect(page.locator("#projects")).not.toContainText(
        "/synthetic/projects",
      );
      await setup.getByRole("button", { name: "Check again" }).click();
      await expect
        .poll(
          () =>
            core.requests.filter(({ op }) => op === "account.detect").length,
        )
        .toBe(2);
      expect(
        core.requests.some(
          ({ op }) => op === "account.list" || op === "core.reload_environment",
        ),
      ).toBe(false);
      await page
        .getByRole("button", { name: "Add existing", exact: true })
        .click();
      const dialog = page.getByRole("dialog", { name: "Add existing" });
      await expect(dialog).toBeVisible();
      await expect(dialog).not.toContainText(root);
      await expect(dialog.getByRole("textbox")).toHaveValue("");
      await dialog.getByRole("button", { name: "Cancel", exact: true }).click();
      await expect(dialog).toBeHidden();
      expect(core.requests.some(({ op }) => op === "project.register")).toBe(
        false,
      );
    },
  );
});

for (const [language, width] of [
  ["en", 390],
  ["en", 1440],
  ["ru", 390],
  ["ru", 1440],
] as const) {
  const ru = language === "ru";
  const program = String.raw`C:\Users\me\AppData\Local\Programs\nodejs\npm-global\codex.cmd`;
  const cannotStart = ru
    ? "adehq нашёл Codex, но программа не запускается. Выполните node.exe --version в PowerShell на компьютере с adehq. Если ответа нет, установите Node.js. Если команда ответила, переустановите программу через npm или установщик поставщика."
    : "adehq found Codex, but it cannot start. Run node.exe --version in PowerShell on the computer running adehq. If it returns no output, install Node.js. If it responds, reinstall the program using npm or the vendor’s installer.";
  const missingAdvice = ru
    ? "Установите Codex, Claude Code или другую поддерживаемую программу агента"
    : "Install Codex, Claude Code, or another supported agent program";

  test.describe(`a client npm installed on Windows at ${width}px in ${language}`, () => {
    test.use({
      locale: ru ? "ru-RU" : "en-US",
      viewport: { width, height: width === 390 ? 844 : 900 },
      hasTouch: width === 390,
      isMobile: width === 390,
      userAgent: "Mozilla/5.0 (Windows NT 10.0; Win64; x64)",
    });

    for (const { name, installed, result, state, lines } of [
      {
        name: "found",
        installed: true,
        result: "ready",
        state: ru ? "Найдено" : "Found",
        lines: [`Codex: ${program}`],
      },
      {
        name: "cannot-start",
        installed: false,
        result: "cannotStart",
        state: ru ? "Не запускается" : "Does not start",
        lines: [`Codex: ${program}`, cannotStart],
      },
    ]) {
      test(`names its program: ${name}`, async ({ page }, info) => {
        const core = await openDesktop(page, {
          client: { installed, program },
        });
        // Git and an account are there, so the client's row is the only news.
        core.fix();
        const setup = panel(page);
        await setup
          .getByRole("button", { name: ru ? "Проверить" : "Check setup" })
          .click();
        const row = setup.locator(".setup-check-row").filter({
          has: page.getByText(ru ? "Программы агентов" : "Agent programs", {
            exact: true,
          }),
        });
        await expect(row.locator(`[data-setup-result="${result}"]`)).toHaveText(
          state,
        );
        await expect(row.locator("p")).toHaveText(lines);
        await expect(row.locator("code")).toHaveText(program);
        await expect(setup).not.toContainText(missingAdvice);
        expect(
          await page.evaluate(() => document.documentElement.scrollWidth),
        ).toBeLessThanOrEqual(width);
        expect(
          await setup.evaluate(
            (element) => element.scrollWidth - element.clientWidth,
          ),
        ).toBe(0);

        await page.evaluate(() => document.fonts.ready.then(() => undefined));
        await row.evaluate((element) =>
          element.scrollIntoView({ block: "center" }),
        );
        for (const line of await row.locator("p").all())
          await expect(line).toBeInViewport({ ratio: 0.99 });
        await shot(page, {
          path: info.outputPath(`ade-454-${name}-${language}-${width}.png`),
          animations: "disabled",
        });
      });
    }
  });
}

for (const [width, height] of [
  [390, 844],
  [800, 600],
] as const) {
  test.describe(`Russian Windows check at ${width}px`, () => {
    test.use({
      locale: "ru-RU",
      viewport: { width, height },
      userAgent: "Mozilla/5.0 (Windows NT 10.0; Win64; x64)",
    });

    test(`@webkit ADE-889 frame setup failure at ${width}px`, async ({
      page,
    }, info) => {
      const core = await openDesktop(page, {
        client: {
          installed: false,
          program: String.raw`C:\Users\me\AppData\Local\Programs\nodejs\npm-global\codex.cmd`,
        },
      });
      core.fix();
      const setup = panel(page);
      await setup
        .getByRole("button", { name: "Проверить", exact: true })
        .click();
      const failure = setup.getByText(
        "adehq нашёл Codex, но программа не запускается. Выполните node.exe --version в PowerShell на компьютере с adehq. Если ответа нет, установите Node.js. Если команда ответила, переустановите программу через npm или установщик поставщика.",
        { exact: true },
      );
      await expect(failure).toBeVisible();
      await failure.scrollIntoViewIfNeeded();
      await expect(failure).toBeInViewport({ ratio: 0.99 });
      await capture(page, info, "ru", width, "-ade-889-cannot-start");
    });
  });
}
