// ADE-23e: every place that names an agent client shows its mark beside the
// name, one size everywhere and smaller than ADE's own mark. The public build
// ships neutral marks for Claude, Qwen and Antigravity and OpenAI's own mark
// for Codex; a core that serves the owner's own icon (`account.client_icons`,
// core-ipc 14) replaces the shipped mark. The core here is a bridge in the
// page: no real core, client or account is involved.
import {
  expect,
  test,
  type Locator,
  type Page,
  type TestInfo,
} from "@playwright/test";
import {
  addCoreBridge,
  shot as checkedShot,
  type FixtureBuild,
} from "./support/core-build";
import type {
  Common_Account,
  Common_ClientIcon,
  Common_Project,
  Common_Terminal,
} from "../src/ipc/wire.generated";

const projectId = "01a254bc-f780-7001-8001-1c0000000001";
const terminalId = "01a254bc-f780-7002-8002-1c0000000002";
const roleId = "01a254bc-f780-7003-8003-1c0000000003";
const claudeId = "01a254bc-f780-7004-8004-1c0000000004";
const codexId = "01a254bc-f780-7005-8005-1c0000000005";
const epoch = "01a254bc-f780-7000-8000-1c0000000000";
const at = "2026-12-10T04:00:00.000Z";

const project: Common_Project = {
  id: projectId,
  key: "fixture",
  name: "Рабочий проект",
  path: "/projects/fixture",
  canonical_path: "/projects/fixture",
  common_dir: "/projects/fixture/.git",
  default_branch: "main",
  state: "ok",
  summary: {
    worktrees: {
      total: 0,
      sibling: 0,
      external: 0,
      missing: 0,
      possible_survivors: 0,
    },
    terminals: { running: 1 },
  },
  added_at: at,
};

function account(
  id: string,
  client: Common_Account["client"],
  label: string,
  home: string,
): Common_Account {
  return {
    id,
    client,
    label,
    kind: "subscription",
    overage: "none",
    home: {
      path: home,
      canonical_path: home,
      location: "client_default",
      origin: "adopted",
      state: "ok",
    },
    is_default: true,
    sign_in: {
      state: "signed_out",
      source: "none",
      method: null,
      identity: null,
      plan: null,
      expires_at: null,
      checked_at: at,
    },
    limits: null,
    projection: "none",
    created_at: at,
    updated_at: at,
  };
}

const accounts = [
  account(claudeId, "claude_code", "Claude рабочий", "/fixture/.claude"),
  account(codexId, "codex", "Codex рабочий", "/fixture/.codex"),
];

const terminal: Common_Terminal = {
  id: terminalId,
  project_id: projectId,
  worktree_id: null,
  cwd: project.path,
  shell: { program: "/usr/bin/claude", args: [] },
  title: "Агент",
  title_user: "Агент",
  title_program: null,
  size: { cols: 80, rows: 24 },
  state: "running",
  generation: 1,
  process: null,
  exit: null,
  survivors: "none",
  output_epoch: epoch,
  seq_head: 0,
  attached: 0,
  position: 0,
  created_at: at,
  accounts: [
    { client: "claude_code", account_id: claudeId, resolved_by: "role" },
  ],
  agent: {
    role_id: roleId,
    client: "claude_code",
    session_mode: "new",
    model: "opus",
    effort: "high",
    state: "waiting_input",
    state_since: at,
    session: {
      client: "claude_code",
      id: "7d1908e8-0f34-4ec7-9435-f6c3e4ccb37a",
      bound_by: "launch",
      verification: "verified",
      resumable: true,
    },
    last_error: null,
    idle_confirmed_at: null,
    limit: null,
    usage: null,
    notes: [],
  },
};

/** An icon drawn for this test, standing in for the owner's own file. */
const ownIcon: Common_ClientIcon = {
  client: "claude_code",
  media_type: "image/svg+xml",
  data: Buffer.from(
    '<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 16 16"><rect width="16" height="16" rx="4" fill="#3a7"/></svg>',
  ).toString("base64"),
};

/** A PNG whose bytes break off after the signature, as a damaged file would. */
function damagedIcon(client: Common_ClientIcon["client"]): Common_ClientIcon {
  return {
    client,
    media_type: "image/png",
    data: Buffer.from("\x89PNG\r\n\x1a\ndamaged", "latin1").toString("base64"),
  };
}

type Setup = {
  project: Common_Project;
  terminals: Common_Terminal[];
  accounts: Common_Account[];
  icons: Common_ClientIcon[];
  epoch: string;
  at: string;
} & FixtureBuild;

/** The core's side of the desktop bridge, in the page before the app loads. */
function coreBridge(setup: Setup) {
  const core = {
    version: "0.1.0",
    instance_id: setup.epoch,
    boot: "fixture",
    state: "ready",
    started_at: setup.at,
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
    environment: { source: "inherited", warning: null, read_at: setup.at },
    git: { available: true, version: null },
    projects_root: "/projects",
  };
  const clients = ["claude_code", "codex", "qwen_code", "antigravity"].map(
    (client) => ({
      client,
      installed: client === "claude_code" || client === "codex",
      program:
        client === "claude_code" || client === "codex"
          ? `/usr/bin/${client === "codex" ? "codex" : "claude"}`
          : null,
      version: client === "claude_code" ? "2.1.340" : null,
      home_variable: null,
      default_home: null,
      multi_account: client !== "antigravity",
      checked_at: setup.at,
    }),
  );
  const callbacks = new Map<number, (message: unknown) => void>();
  let channel: ((message: unknown) => void) | undefined;
  let index = 0;
  const ev = 1;
  const asked: string[] = [];
  const encoder = new TextEncoder();
  const decoder = new TextDecoder();
  const send = (frame: object) => {
    const payload = encoder.encode(JSON.stringify(frame));
    const message = new Uint8Array(payload.length + 1);
    message.set(payload, 1);
    channel?.({ index: index++, message });
  };
  const reply = (id: number, result: object) =>
    send({ t: "res", id, ev, ok: true, result });
  const refuse = (id: number, code: string, details: object) =>
    send({
      t: "res",
      id,
      ev,
      ok: false,
      error: {
        code,
        message: code,
        retryable: false,
        admitted: false,
        details,
      },
    });
  Object.assign(window, {
    isTauri: true,
    ADE_CORE_ASKED: asked,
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
        switch (command) {
          case "core_open":
            channel = callbacks.get(
              (args as { channel: { id: number } }).channel.id,
            );
            index = 0;
            return { conn: 1 };
          case "desktop_build":
            return setup.desktop;
          case "list_repositories":
            return [];
          case "core_send": {
            const body = args as Uint8Array;
            const frame = JSON.parse(decoder.decode(body.subarray(1))) as {
              t: string;
              id: number;
              op: string;
              args: Record<string, unknown>;
            };
            if (frame.t === "hello")
              send({
                t: "welcome",
                protocol: 1,
                core,
                features: ["agents", "accounts"],
                limits,
                principal: { kind: "owner", via: "peer" },
                grants: [{ ops: ["*"], scope: { kind: "all" } }],
              });
            if (frame.t !== "req") return null;
            asked.push(frame.op);
            switch (frame.op) {
              case "core.status":
                reply(frame.id, { ...status, limits });
                break;
              case "events.subscribe":
                reply(frame.id, {
                  sub: 1,
                  cursor: { epoch: setup.epoch, ev },
                  snapshot: {
                    core: status,
                    projects: [setup.project],
                    terminals: setup.terminals,
                    operations: [],
                    worktrees: [],
                    accounts: setup.accounts,
                  },
                });
                break;
              case "terminal.list":
                reply(frame.id, { terminals: setup.terminals });
                break;
              case "worktree.list":
                reply(frame.id, { worktrees: [] });
                break;
              case "account.list":
                reply(frame.id, { accounts: setup.accounts });
                break;
              case "account.detect":
                reply(frame.id, { clients, candidates: [] });
                break;
              case "account.client_icons":
                reply(frame.id, { icons: setup.icons });
                break;
              case "account.resolve": {
                const found = setup.accounts.find(
                  (item) => item.client === frame.args.client,
                );
                if (found)
                  reply(frame.id, {
                    account: found,
                    binding: {
                      client: found.client,
                      account_id: found.id,
                      resolved_by: "client_default",
                    },
                  });
                else
                  refuse(frame.id, "no_account", { client: frame.args.client });
                break;
              }
              default:
                refuse(frame.id, "unsupported", {});
            }
            return null;
          }
          default:
            return null;
        }
      },
    },
  });
}

async function open(
  page: Page,
  width: number,
  path: string,
  setup: Partial<Pick<Setup, "terminals" | "icons">> = {},
) {
  await page.setViewportSize({ width, height: width === 390 ? 844 : 900 });
  await addCoreBridge(page, coreBridge, {
    project,
    terminals: setup.terminals ?? [],
    accounts,
    icons: setup.icons ?? [],
    epoch,
    at,
  });
  await page.goto(path);
}

/** The neutral letter ADE draws, or the image's address; with its plate's colour. */
async function mark(scope: Locator) {
  const found = scope.locator(".client-mark").first();
  await expect(found).toBeVisible();
  return found.evaluate((element) => {
    const box = element.getBoundingClientRect();
    const size = { width: box.width, height: box.height };
    const plate = getComputedStyle(element).backgroundColor;
    return element instanceof HTMLImageElement
      ? {
          kind: "image",
          src: element.currentSrc || element.src,
          loaded: element.complete && element.naturalWidth > 0,
          size,
          plate,
        }
      : {
          kind: "neutral",
          letter: element.getAttribute("data-letter"),
          size,
          plate,
        };
  });
}

/** A theme token's colour as the page computes a background in it. */
async function token(page: Page, name: `--${string}`) {
  return page.evaluate((name) => {
    const probe = document.createElement("i");
    probe.style.backgroundColor = `var(${name})`;
    document.body.append(probe);
    const colour = getComputedStyle(probe).backgroundColor;
    probe.remove();
    return colour;
  }, name);
}

/**
 * How far each drawn letter in view stands out from its own plate (WCAG). The
 * plate is opaque, so the ground around it does not count.
 */
async function letterContrasts(scope: Locator): Promise<number[]> {
  return scope.locator("svg.client-mark").evaluateAll((marks) => {
    const luminance = (colour: string) => {
      const parts = /^rgb\((\d+), (\d+), (\d+)\)$/.exec(colour);
      if (!parts) throw new Error(`not an opaque colour: ${colour}`);
      const [r, g, b] = parts.slice(1).map((part) => {
        const channel = Number(part) / 255;
        return channel <= 0.04045
          ? channel / 12.92
          : ((channel + 0.055) / 1.055) ** 2.4;
      });
      return 0.2126 * r! + 0.7152 * g! + 0.0722 * b!;
    };
    return marks
      .filter((mark) => mark.checkVisibility())
      .map((mark) => {
        const style = getComputedStyle(mark);
        const [light = 0, dark = 0] = [
          luminance(style.color),
          luminance(style.backgroundColor),
        ].sort((a, b) => b - a);
        return (light + 0.05) / (dark + 0.05);
      });
  });
}

async function noSideScroll(page: Page, width: number) {
  expect(
    await page.evaluate(() => document.documentElement.scrollWidth),
  ).toBeLessThanOrEqual(width);
}

async function shot(page: Page, scope: Locator, path: string) {
  await page.evaluate(() => document.fonts.ready);
  await checkedShot(scope, { path, animations: "disabled" });
}

for (const width of [390, 1440]) {
  test(`the start form shows the client's mark at ${width}px`, async ({
    page,
  }, info) => {
    await open(page, width, `/?project=${projectId}`);
    // ADE-73: before its start the agent is one row; «Запустить» opens the form.
    await page
      .locator(".single-agent")
      .getByRole("button", { name: "Запустить агента", exact: true })
      .click();
    const form = page.locator(".single-agent-start");
    const start = form.getByRole("button", {
      name: "Запустить Claude Code",
      exact: true,
    });
    await expect(start).toBeEnabled();
    // ADE-73: the native select became the app's dropdown, whose hidden
    // input carries the value the form sends.
    await expect(form.locator('input[name="client"]')).toHaveValue(
      "claude_code",
    );
    const chosen = await mark(form.locator(".client-select"));
    expect(chosen).toMatchObject({ kind: "neutral", letter: "C" });
    expect(chosen.size).toEqual({ width: 20, height: 20 });
    expect(await mark(start)).toMatchObject({ kind: "neutral", letter: "C" });
    await noSideScroll(page, width);
    const agent = page.locator(".single-agent");
    await agent.scrollIntoViewIfNeeded();
    await shot(page, agent, info.outputPath(`client-icons-start-${width}.png`));
  });

  test(`the role tab header shows the client's mark at ${width}px`, async ({
    page,
  }, info) => {
    await open(
      page,
      width,
      `/?project=${projectId}&tab=terminals&terminal=${terminalId}`,
      { terminals: [terminal] },
    );
    const header = page.getByRole("region", { name: "Агент", exact: true });
    if (width === 390) {
      const details = header.getByRole("button", { name: /^Об агенте(?:$|,)/ });
      await expect(details).toBeVisible();
      await expect(header.locator(".role-tab-title .client-name")).toBeHidden();
      await details.click();
    }
    await expect(
      header.getByRole("heading", { level: 5, name: terminal.title }),
    ).toHaveAttribute("title", terminal.title);
    await expect(
      header.getByText("Claude Code", { exact: true }),
    ).toBeVisible();
    const shown = await mark(header.locator(".role-tab-title"));
    expect(shown).toMatchObject({ kind: "neutral", letter: "C" });
    expect(shown.size).toEqual({ width: 20, height: 20 });
    await noSideScroll(page, width);
    await shot(page, header, info.outputPath(`client-icons-role-${width}.png`));
  });

  test(`the Accounts screen marks each client at ${width}px`, async ({
    page,
  }, info) => {
    await open(page, width, "/?section=settings&settings=accounts");
    const screen = page.getByRole("region", { name: "Аккаунты агентов" });
    const heading = (name: string) =>
      screen.getByRole("heading", { name, exact: true });
    // `has` is matched inside each section, so its locator starts at the page.
    const section = (name: string) =>
      screen.locator("section.accounts-client").filter({
        has: page.getByRole("heading", { name, exact: true }),
      });
    // ADE-98: the shipped marks sit on the theme's raised surface.
    const themePlate = await token(page, "--surface-raised");
    for (const [name, letter] of [
      ["Claude Code", "C"],
      ["Qwen Code", "Q"],
      ["Antigravity", "A"],
    ] as const)
      expect(await mark(heading(name))).toMatchObject({
        kind: "neutral",
        letter,
        size: { width: 20, height: 20 },
        plate: themePlate,
      });
    // Codex: OpenAI's own mark as shipped, loaded and the same 20 px.
    const codex = await mark(heading("Codex"));
    expect(codex).toMatchObject({
      kind: "image",
      loaded: true,
      plate: themePlate,
    });
    expect(codex.size).toEqual({ width: 20, height: 20 });
    // The sign-in button carries its client's mark too; ADE-73: it is in
    // the account's «⋯».
    const more = section("Codex")
      .getByRole("button", { name: /^Действия: / })
      .first();
    await more.click();
    const signIn = section("Codex").getByRole("button", {
      name: "Войти",
      exact: true,
    });
    expect(await mark(signIn)).toMatchObject({ kind: "image", loaded: true });
    await more.click();
    // ADE's own mark stays larger than any client's.
    const ade = page.locator(".topbar .ade-mark");
    if (await ade.isVisible()) {
      const box = await ade.boundingBox();
      expect(box?.width ?? 0).toBeGreaterThan(codex.size.width);
    }
    await noSideScroll(page, width);
    await shot(
      page,
      screen,
      info.outputPath(`client-icons-accounts-${width}.png`),
    );
  });

  test(`the command palette marks its launch commands at ${width}px`, async ({
    page,
  }, info) => {
    await open(page, width, `/?project=${projectId}`);
    // ADE-73: before its start the agent is one row; «Запустить» opens the form.
    await page
      .locator(".single-agent")
      .getByRole("button", { name: "Запустить агента", exact: true })
      .click();
    await expect(
      page.locator(".single-agent-start").getByRole("button", {
        name: "Запустить Claude Code",
        exact: true,
      }),
    ).toBeEnabled();
    await page.keyboard.press("Control+K");
    const palette = page.getByRole("dialog", { name: "Палитра команд" });
    await expect(palette).toBeVisible();
    // The palette slides in: its boxes are exact once its own movement ends.
    await palette.evaluate(async (sheet) => {
      await Promise.allSettled(
        sheet.getAnimations().map((animation) => animation.finished),
      );
    });
    const option = (name: string) =>
      palette.getByRole("option", { name, exact: true });
    const claude = await mark(option("Запустить Claude"));
    expect(claude).toMatchObject({ kind: "neutral", letter: "C" });
    expect(claude.size).toEqual({ width: 20, height: 20 });
    expect(await mark(option("Запустить Codex"))).toMatchObject({
      kind: "image",
      loaded: true,
      size: { width: 20, height: 20 },
    });
    // A command that starts no client has no mark.
    await expect(
      palette
        .getByRole("option")
        .filter({ hasNot: page.locator(".client-mark") }),
    ).not.toHaveCount(0);
    await noSideScroll(page, width);
    await shot(
      page,
      palette,
      info.outputPath(`client-icons-palette-${width}.png`),
    );
  });
}

// ADE-608: a drawn letter took the colour of the button around it, white on
// the selected tab, and was lost on its plate in the light theme.
for (const theme of ["dark", "light"] as const)
  for (const width of [390, 1440]) {
    const at = `ru-${String(width)}-${theme}`;
    const readable = async (scope: Locator) => {
      // On a phone the list of projects, with a mark of its own, is hidden.
      const inView = scope.locator("svg.client-mark").filter({ visible: true });
      await expect(inView.first()).toBeVisible();
      for (const contrast of await letterContrasts(scope))
        expect(contrast).toBeGreaterThanOrEqual(4.5);
    };
    const show = async (page: Page, url: string, own?: Common_Terminal[]) => {
      await page.addInitScript(
        (value) => localStorage.setItem("ade.ui.theme.v1", value),
        theme,
      );
      await open(page, width, url, { terminals: own });
      await expect(page.locator("html")).toHaveAttribute("data-theme", theme);
    };
    const capture = async (page: Page, info: TestInfo, name: string) => {
      await noSideScroll(page, width);
      await page.evaluate(() => document.fonts.ready.then(() => undefined));
      await checkedShot(page, {
        path: info.outputPath(`ade-608-mark-${name}-${at}.png`),
        animations: "disabled",
      });
    };

    test(`a drawn letter reads on the selected tab and in the menu beside it, ${at}`, async ({
      page,
    }, info) => {
      await show(
        page,
        `/?project=${projectId}&tab=terminals&terminal=${terminalId}`,
        [terminal],
      );
      await readable(
        page.locator(".terminal-tabs").getByRole("tab", { selected: true }),
      );
      await page.getByRole("button", { name: "Терминал с агентом" }).click();
      await readable(page.getByRole("group", { name: "Терминал с агентом" }));
      await readable(page.locator("body"));
      await capture(page, info, "tab-menu");
    });

    test(`a drawn letter reads on the start button and in the list of clients, ${at}`, async ({
      page,
    }, info) => {
      await show(page, `/?project=${projectId}`);
      await page
        .locator(".single-agent")
        .getByRole("button", { name: "Запустить агента", exact: true })
        .click();
      const form = page.locator(".single-agent-start");
      const start = form.getByRole("button", {
        name: "Запустить Claude Code",
        exact: true,
      });
      await expect(start).toBeEnabled();
      await readable(start);
      await start.scrollIntoViewIfNeeded();
      await capture(page, info, "start");
      await form.locator(".client-select").getByRole("combobox").click();
      await readable(page.getByRole("listbox"));
      await readable(page.locator("body"));
      await capture(page, info, "start-menu");
    });
  }

test("an icon the core serves replaces the shipped mark", async ({ page }) => {
  await open(
    page,
    1440,
    `/?project=${projectId}&tab=terminals&terminal=${terminalId}`,
    { terminals: [terminal], icons: [ownIcon] },
  );
  const header = page.getByRole("region", { name: "Агент", exact: true });
  await expect(
    header.getByRole("heading", { level: 5, name: terminal.title }),
  ).toHaveAttribute("title", terminal.title);
  // ADE-98: the owner's icon, vendor artwork made for a light page, sits on
  // a light plate.
  const lightPlate = await token(page, "--text");
  await expect
    .poll(async () => mark(header.locator(".role-tab-title")))
    .toMatchObject({
      kind: "image",
      src: `data:image/svg+xml;base64,${ownIcon.data}`,
      loaded: true,
      size: { width: 20, height: 20 },
      plate: lightPlate,
    });
  expect(
    await page.evaluate(() => Reflect.get(window, "ADE_CORE_ASKED") as unknown),
  ).toContain("account.client_icons");
  // A client the core sent nothing for keeps its shipped mark.
  await page.goto("/?section=settings&settings=accounts");
  const screen = page.getByRole("region", { name: "Аккаунты агентов" });
  const qwen = screen.getByRole("heading", { name: "Qwen Code", exact: true });
  expect(await mark(qwen)).toMatchObject({
    kind: "neutral",
    letter: "Q",
    plate: await token(page, "--surface-raised"),
  });
});

test("an icon that fails to load gives way to the shipped mark", async ({
  page,
}) => {
  const qwen: Common_ClientIcon = { ...ownIcon, client: "qwen_code" };
  await open(page, 1440, "/?section=settings&settings=accounts", {
    icons: [damagedIcon("claude_code"), damagedIcon("codex"), qwen],
  });
  const screen = page.getByRole("region", { name: "Аккаунты агентов" });
  const heading = (name: string) =>
    screen.getByRole("heading", { name, exact: true });
  // The core's answer has arrived once Qwen shows the icon it served.
  await expect
    .poll(async () => mark(heading("Qwen Code")))
    .toMatchObject({ kind: "image", loaded: true });
  // Claude's damaged file leaves the neutral letter, Codex's OpenAI's mark.
  await expect
    .poll(async () => mark(heading("Claude Code")))
    .toMatchObject({ kind: "neutral", letter: "C" });
  const damaged = `data:image/png;base64,${damagedIcon("codex").data}`;
  await expect
    .poll(async () => {
      const shown = await mark(heading("Codex"));
      return shown.kind === "image" && shown.src !== damaged && shown.loaded;
    })
    .toBe(true);
});
