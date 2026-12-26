// ADE-82: a screen shows what is already known at once and refreshes it in
// the background. The Worktree tab shows the list the core published while Git
// is still being read; «Агенты» lists the core's live roles; a sign-in that
// cannot run names the reason. The core here is a bridge in the page: no real
// core, client or account is involved.
import { expect, test, type Page } from "@playwright/test";
import { expectColumns } from "./support/columns";
import { addCoreBridge, shot, type FixtureBuild } from "./support/core-build";
import type {
  Common_Account,
  Common_AdapterRole,
  Common_Project,
  Common_Terminal,
  Common_Worktree,
  Projects_ci_run,
} from "../src/ipc/wire.generated";

const projectId = "01a254bc-f780-7001-8001-82000000001a";
const leadId = "01a254bc-f780-7002-8002-82000000002a";
const workerId = "01a254bc-f780-7002-8002-82000000002b";
const leadRole = "01a254bc-f780-7003-8003-82000000003a";
const workerRole = "01a254bc-f780-7003-8003-82000000003b";
const claudeId = "01a254bc-f780-7004-8004-82000000004a";
const codexId = "01a254bc-f780-7004-8004-82000000004b";
const mainTree = "01a254bc-f780-7005-8005-82000000005a";
const linkedTree = "01a254bc-f780-7005-8005-82000000005b";
const addedTree = "01a254bc-f780-7005-8005-82000000005c";
const epoch = "01a254bc-f780-7000-8000-820000000000";
const at = "2026-12-11T04:00:00.000Z";

const project: Common_Project = {
  id: projectId,
  key: "fixture",
  name: "Рабочий проект",
  path: "/projects/fixture",
  canonical_path: "/projects/fixture",
  common_dir: "/projects/fixture/.git",
  default_branch: "main",
  agent_mode: "team",
  state: "ok",
  summary: {
    worktrees: {
      total: 2,
      sibling: 1,
      external: 0,
      missing: 0,
      possible_survivors: 0,
    },
    terminals: { running: 2 },
  },
  added_at: at,
};

function tree(
  id: string,
  location: Common_Worktree["location"],
  path: string,
  task: string | null,
  branch: string,
): Common_Worktree {
  return {
    id,
    project_id: projectId,
    path,
    canonical_path: path,
    location,
    origin: "ade",
    task,
    branch,
    head: "a".repeat(40),
    base_commit: "a".repeat(40),
    state: "ready",
    locked: null,
    prunable: null,
    path_issue: null,
    holders: [],
    created_at: at,
    updated_at: at,
  };
}

const worktrees = [
  tree(mainTree, "main", "/projects/fixture", null, "main"),
  tree(
    linkedTree,
    "sibling",
    "/projects/.worktrees/fixture/known-list",
    "known-list",
    "known-list",
  ),
];
const addedByGit = tree(
  addedTree,
  "sibling",
  "/projects/.worktrees/fixture/found-by-git",
  "found-by-git",
  "found-by-git",
);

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
      state: "signed_in",
      source: "vendor_status",
      method: "claude.ai",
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

function role(
  id: string,
  roleId: string,
  title: string,
  client: "claude_code" | "codex",
  accountId: string,
  model: string,
  position: number,
): Common_Terminal {
  return {
    id,
    project_id: projectId,
    worktree_id: null,
    cwd: project.path,
    shell: {
      program: client === "codex" ? "/usr/bin/codex" : "/usr/bin/claude",
      args: [],
    },
    title,
    title_user: title,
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
    position,
    created_at: at,
    accounts: [{ client, account_id: accountId, resolved_by: "role" }],
    agent: {
      role_id: roleId,
      client,
      session_mode: "new",
      model,
      effort: "high",
      state: "running",
      state_since: at,
      session: {
        client,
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
}

const roles = [
  role(leadId, leadRole, "Лид разработки", "claude_code", claudeId, "opus", 0),
  role(workerId, workerRole, "Воркер 1", "codex", codexId, "gpt-5", 1),
];

type Setup = {
  project: Common_Project;
  terminals: Common_Terminal[];
  pm?: Common_AdapterRole;
  worktrees: Common_Worktree[];
  /** What `worktree.list` answers once its delay is over. */
  listed: Common_Worktree[];
  accounts: Common_Account[];
  /** How long Git takes to answer `worktree.list`. */
  listDelayMs: number;
  /** The reason `account.sign_in` refuses with, when it does. */
  signInRefusal: string | null;
  startRefusals?: Partial<
    Record<
      Common_Account["client"],
      "no_account" | "client_not_installed" | "signed_out" | "unavailable"
    >
  >;
  ciRuns?: Projects_ci_run[];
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
    // The window's own build, so the build warning stays out of the shots.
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
      version: null,
      home_variable: null,
      default_home: null,
      multi_account: client !== "antigravity",
      checked_at: setup.at,
    }),
  );
  const callbacks = new Map<number, (message: unknown) => void>();
  let channel: ((message: unknown) => void) | undefined;
  let index = 0;
  let ev = 1;
  const state = {
    listAsked: 0,
    listAnswered: 0,
    /** How long the next account.resolve and account.project.get take. */
    resolveDelayMs: 0,
    projectGetDelayMs: 0,
    registered: [] as unknown[],
    removed: [] as unknown[],
    down: false,
    /** Pushes an event, as the core does. */
    emit(name: string, data: object) {
      // The core answers from the registry the event changed.
      if (name === "account.updated") {
        const { account } = data as { account: Common_Account };
        const at = setup.accounts.findIndex((item) => item.id === account.id);
        if (at >= 0) setup.accounts[at] = account;
      }
      send({ t: "evt", sub: 1, ev: ++ev, name, data });
    },
    /** Ends the connection and keeps the core unreachable. */
    disconnect() {
      state.down = true;
      const body = encoder.encode(JSON.stringify({ reason: "closed" }));
      const message = new Uint8Array(body.length + 1);
      message[0] = 0xff;
      message.set(body, 1);
      channel?.({ index: index++, message });
    },
  };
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
    ADE_BRIDGE: state,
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
            if (state.down) throw new Error("core unreachable");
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
                features: [
                  "agents",
                  "accounts",
                  ...(setup.pm ? ["tasks"] : []),
                ],
                limits,
                principal: { kind: "owner", via: "peer" },
                grants: [{ ops: ["*"], scope: { kind: "all" } }],
              });
            if (frame.t !== "req") return null;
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
                    worktrees: setup.worktrees,
                    accounts: setup.accounts,
                  },
                });
                break;
              case "terminal.list":
                reply(frame.id, { terminals: setup.terminals });
                break;
              case "role.list":
                if (setup.pm) reply(frame.id, { roles: [setup.pm] });
                else refuse(frame.id, "unsupported", {});
                break;
              case "task.list":
                reply(frame.id, { tasks: [], next: null });
                break;
              case "mail.list":
                reply(frame.id, { messages: [], next: null });
                break;
              case "project.ci":
                if (setup.ciRuns) {
                  reply(frame.id, { state: "ready", runs: setup.ciRuns });
                } else {
                  refuse(frame.id, "unsupported", {});
                }
                break;
              case "worktree.list": {
                state.listAsked++;
                setTimeout(() => {
                  for (const worktree of setup.listed)
                    if (
                      !setup.worktrees.some((known) => known.id === worktree.id)
                    )
                      send({
                        t: "evt",
                        sub: 1,
                        ev: ++ev,
                        name: "worktree.added",
                        data: { worktree },
                      });
                  state.listAnswered++;
                  reply(frame.id, { worktrees: setup.listed });
                }, setup.listDelayMs);
                break;
              }
              case "account.list":
                reply(frame.id, { accounts: setup.accounts });
                break;
              case "account.detect":
                reply(frame.id, { clients, candidates: [] });
                break;
              case "account.client_icons":
                reply(frame.id, { icons: [] });
                break;
              case "account.resolve": {
                const reason =
                  setup.startRefusals?.[
                    frame.args.client as Common_Account["client"]
                  ];
                const found = setup.accounts.find(
                  (item) => item.client === frame.args.client,
                );
                setTimeout(() => {
                  if (
                    reason === "client_not_installed" ||
                    reason === "signed_out"
                  ) {
                    refuse(frame.id, "account_unusable", {
                      account_id: found?.id,
                      reason,
                    });
                    return;
                  }
                  if (reason) {
                    refuse(frame.id, reason, { client: frame.args.client });
                    return;
                  }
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
                    refuse(frame.id, "no_account", {
                      client: frame.args.client,
                    });
                }, state.resolveDelayMs);
                break;
              }
              case "account.project.get":
                setTimeout(
                  () =>
                    reply(frame.id, {
                      settings: {
                        project_id: setup.project.id,
                        auto_move: false,
                        allowed: [],
                      },
                    }),
                  state.projectGetDelayMs,
                );
                break;
              case "account.register": {
                state.registered.push(frame.args);
                const [first] = setup.accounts;
                const account = {
                  ...first,
                  id: "01a254bc-f780-7004-8004-82000000004c",
                  label: frame.args.label,
                  is_default: false,
                  home: {
                    ...first?.home,
                    path: frame.args.path,
                    canonical_path: frame.args.path,
                    state: "ok",
                  },
                };
                setup.accounts.push(account as Common_Account);
                state.emit("account.added", { account });
                reply(frame.id, { account, outcome: "registered" });
                break;
              }
              case "account.remove":
                state.removed.push(frame.args);
                reply(frame.id, {});
                break;
              case "account.sign_in":
                refuse(frame.id, "account_unusable", {
                  account_id: setup.accounts[0]?.id,
                  reason: setup.signInRefusal,
                });
                break;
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
  url: string,
  setup: Partial<Omit<Setup, keyof FixtureBuild>> = {},
) {
  await page.setViewportSize({ width, height: width === 390 ? 844 : 900 });
  await addCoreBridge(page, coreBridge, {
    project,
    terminals: roles,
    worktrees,
    listed: [...worktrees, addedByGit],
    accounts,
    listDelayMs: 0,
    signInRefusal: null,
    epoch,
    at,
    ...setup,
  });
  await page.goto(url);
}

async function expectWindow(page: Page, width: number) {
  await expectColumns(page);
  if (width > 390)
    await expect(page.locator(".rail .project-list")).toBeVisible();
}

async function overviewTextFit(page: Page) {
  return page.locator(".ov-grid").evaluate((grid) => {
    const found: string[] = [];
    for (const cell of grid.querySelectorAll(".ov-cell")) {
      const walker = document.createTreeWalker(cell, NodeFilter.SHOW_TEXT);
      const range = document.createRange();
      for (let node = walker.nextNode(); node; node = walker.nextNode()) {
        const parent = node.parentElement;
        const value = node.textContent ?? "";
        if (!parent || !value.trim() || parent.closest(".visually-hidden"))
          continue;
        range.selectNodeContents(node);
        const rects = [...range.getClientRects()].filter((rect) => rect.width);
        if (!rects.length) continue;
        const style = getComputedStyle(parent);
        if (style.visibility !== "visible") continue;
        const ellipsized =
          style.textOverflow === "ellipsis" && style.overflowX === "hidden";
        const box = parent.getBoundingClientRect();
        const bounds = cell.getBoundingClientRect();
        if (
          rects.some(
            (rect) =>
              (!ellipsized &&
                (rect.left < box.left - 1 || rect.right > box.right + 1)) ||
              rect.left < bounds.left - 1 ||
              (ellipsized ? box.right : rect.right) > bounds.right + 1,
          )
        )
          found.push(
            `${cell.getAttribute("data-block")} overflows: ${value.trim()}`,
          );
        if (style.whiteSpace !== "nowrap" && rects.length > 1) {
          for (const word of value.matchAll(/\p{L}+/gu)) {
            range.setStart(node, word.index);
            range.setEnd(node, word.index + word[0].length);
            const lines = new Set(
              [...range.getClientRects()]
                .filter((rect) => rect.width)
                .map((rect) => rect.top),
            );
            if (lines.size > 1)
              found.push(
                `${cell.getAttribute("data-block")} splits: ${word[0]}`,
              );
          }
        }
      }
    }
    return found;
  });
}

for (const width of [390, 1024, 1200, 1440]) {
  test(`Overview cards keep their text readable at ${width}px`, async ({
    page,
  }, info) => {
    await page.setViewportSize({ width, height: width === 390 ? 844 : 900 });
    await page.goto("/?data=demo&project=demo-lotos");
    await expect(page.locator(".ov-deploy")).toBeVisible();
    await page.evaluate(() => document.fonts.ready);
    await expectWindow(page, width);
    await shot(page, {
      path: info.outputPath(`overview-demo-${width}.png`),
      fullPage: true,
      animations: "disabled",
    });
    expect.soft(await overviewTextFit(page), "demo card text").toEqual([]);

    const models = ["ade-replay"];
    if (width === 1200)
      models.push("VeryLongAgentModelIdentifierWithoutAnySpacesOrSeparators");
    const fixtureProject = {
      ...project,
      name: "Песочница ADE",
      sandbox: true as const,
    };
    const [lead, worker] = roles;
    if (!lead?.agent || !worker) throw new Error("Missing fixture roles");
    for (const model of models) {
      const pm: Common_AdapterRole = {
        id: leadRole,
        project_id: projectId,
        key: "pm",
        title: "ПМ",
        client: "claude_code",
        model,
        effort: null,
        worktree_id: null,
        terminal_id: leadId,
        session: lead.agent.session,
        history: [],
        state: "running",
        created_at: at,
        updated_at: at,
        removed_at: null,
      };
      // Each navigation gets its own bridge parameters, including the PM model.
      const fixture = await page.context().newPage();
      try {
        await open(fixture, width, `/?project=${projectId}`, {
          project: fixtureProject,
          terminals: [{ ...lead, agent: { ...lead.agent, model } }, worker],
          pm,
        });
        const card = fixture.locator(".ov-pm");
        const name = card.getByText(`Claude · ${model}`, { exact: true });
        const terminal = card.getByRole("button", { name: "Открыть терминал" });
        await expect(name).toBeVisible();
        await expect(terminal).toBeVisible();
        await expect(
          fixture.getByText("Работа команды", { exact: true }),
        ).toBeVisible();
        await fixture.evaluate(() => document.fonts.ready);
        await expectWindow(fixture, width);
        await shot(fixture, {
          path: info.outputPath(
            `overview-pm-${width}-${model === "ade-replay" ? "replay" : "long"}.png`,
          ),
          fullPage: true,
          animations: "disabled",
        });
        expect.soft(await overviewTextFit(fixture), model).toEqual([]);
        await expect.soft(name).toHaveAttribute("title", `Claude · ${model}`);
        const lines = await name.evaluate((element) => {
          const range = document.createRange();
          range.selectNodeContents(element);
          return new Set(
            [...range.getClientRects()]
              .filter((rect) => rect.width)
              .map((rect) => rect.top),
          ).size;
        });
        expect.soft(lines, `${model}: PM name lines`).toBe(1);
        if (width === 1200) {
          const nameBox = await name.boundingBox();
          const buttonBox = await terminal.boundingBox();
          expect
            .soft(buttonBox?.y ?? 0, `${model}: terminal below the name`)
            .toBeGreaterThanOrEqual((nameBox?.y ?? 0) + (nameBox?.height ?? 0));
        }
      } finally {
        await fixture.close();
      }
    }
  });
}

for (const width of [390, 1440]) {
  test(`CI card and tab show workflow jobs at ${width}px`, async ({
    page,
  }, info) => {
    await page.setViewportSize({ width, height: width === 390 ? 844 : 900 });
    const card = page.getByRole("region", { name: "CI", exact: true });
    const expand = card.getByRole("button", { name: "CI", exact: true });
    const openCi = card.getByRole("link", { name: "Открыть CI", exact: true });
    const latest = page.locator(".ci-latest");

    await page.goto("/?data=demo&project=demo-lotos");
    await expand.click();
    await expect(card.locator(".ov-stage")).toHaveCount(4);
    await openCi.click();
    await expect(latest.locator(".ci-step")).toHaveCount(4);

    const longName =
      "CrossCompileForEverySupportedPlatformAndPublishArtifactsForEachArchitecture";
    const jobs: NonNullable<Projects_ci_run["jobs"]> = [
      { name: "Quick checks", status: "passed", duration_seconds: 11 },
      { name: longName, status: "running", duration_seconds: 38 },
      { name: "Unit tests", status: "failed", duration_seconds: 83 },
      { name: "Deploy", status: "skipped", duration_seconds: null },
      { name: "Package", status: "queued", duration_seconds: null },
      ...Array.from({ length: 15 }, (_, index) => ({
        name: `${longName}-${index + 1}`,
        status: "passed" as const,
        duration_seconds: 19,
      })),
    ];
    const url = `/?project=${projectId}`;
    const run: Projects_ci_run = {
      number: 42,
      workflow: "Full gate",
      branch: "main",
      head_sha: "a".repeat(40),
      status: "running",
      started_at: at,
      duration_seconds: null,
      jobs,
    };
    await open(page, width, url, { ciRuns: [run] });
    await expect(card).toContainText("#42");
    await expand.click();
    await expect(expand).toHaveAttribute("aria-expanded", "true");
    await expect(card.locator(".ov-stages-strip")).toBeHidden();
    await card.scrollIntoViewIfNeeded();
    await shot(width === 1440 ? page : card, {
      path: info.outputPath(`ci-card-list-${width}.png`),
      animations: "disabled",
    });

    await openCi.click();
    await expect(latest).toContainText("#42");
    if (width === 1440) await page.goto(`${url}&tab=ci`);
    const rows = latest.locator(".ci-step");
    await expect(rows).toHaveCount(jobs.length);
    await expect(latest.getByText(longName, { exact: true })).toBeVisible();
    await expect(
      latest.locator('[data-status="failed"].ci-step'),
    ).toContainText("1 мин 23 с");
    await expect(
      latest.locator('[data-status="skipped"].ci-step'),
    ).toContainText("Пропущен");
    expect(
      await latest.evaluate((element) => element.scrollWidth),
    ).toBeLessThanOrEqual(
      await latest.evaluate((element) => element.clientWidth + 1),
    );
    if (width === 1440) {
      await expect(rows.first()).toBeInViewport({ ratio: 1 });
      await shot(page, {
        path: info.outputPath("ci-tab-window-1440.png"),
        animations: "disabled",
      });
      await rows.last().scrollIntoViewIfNeeded();
      await expect(rows.last()).toBeInViewport({ ratio: 1 });
    } else {
      await shot(latest, {
        path: info.outputPath(`ci-tab-${width}.png`),
        animations: "disabled",
      });
    }

    await page.goto(url);
    await expand.click();
    const preview = card.locator(".ov-stage");
    await expect(preview).toHaveCount(5);
    await expect(preview.filter({ hasText: "Deploy" })).toContainText(
      "Пропущен",
    );
    await expect(preview.filter({ hasText: "Package" })).toContainText(
      "В очереди",
    );
    await expect(preview.filter({ hasText: longName })).toContainText("38 с");
    await card.getByRole("button", { name: "Показать все (20)" }).click();
    await expect(preview).toHaveCount(jobs.length);
    expect(
      await card.evaluate((element) => element.scrollWidth),
    ).toBeLessThanOrEqual(
      await card.evaluate((element) => element.clientWidth + 1),
    );

    const shortRun: Projects_ci_run = {
      ...run,
      number: 43,
      status: "passed",
      duration_seconds: 460,
      jobs: [
        { name: "Build", status: "passed", duration_seconds: 134 },
        { name: "Test", status: "passed", duration_seconds: 207 },
        { name: "Package", status: "passed", duration_seconds: 51 },
        { name: "Deploy", status: "passed", duration_seconds: 68 },
      ],
    };
    await page.evaluate(
      ({ projectId, shortRun }) => {
        const bridge = (
          window as unknown as {
            ADE_BRIDGE: { emit(name: string, data: object): void };
          }
        ).ADE_BRIDGE;
        bridge.emit("project.ci.updated", {
          project_id: projectId,
          ci: { state: "ready", runs: [shortRun] },
        });
      },
      { projectId, shortRun },
    );
    await expect(card).toContainText("#43");
    await expect(preview.locator(".ov-stage-name")).toHaveText([
      "Build",
      "Test",
      "Package",
      "Deploy",
    ]);
    await expect(preview.locator(".ov-stage-detail")).toHaveText([
      "2 мин 14 с",
      "3 мин 27 с",
      "51 с",
      "1 мин 08 с",
    ]);
    const strip = card.locator(".ov-stages-strip");
    if (width === 1440) {
      await expect(strip).toBeVisible();
      await expect(strip.locator(".ov-stage-arrow")).toHaveCount(3);
    }
    await card.scrollIntoViewIfNeeded();
    await expect(card).toBeInViewport({ ratio: 1 });
    await shot(page, {
      path: info.outputPath(`ci-card-strip-${width}.png`),
      animations: "disabled",
    });

    if (width === 1440) {
      await page.setViewportSize({ width: 320, height: 844 });
      await expect(strip).toBeHidden();
      await expect(preview).toHaveCount(4);
    }
  });

  test(`Worktree shows the known list while Git is read at ${width}px`, async ({
    page,
  }, info) => {
    await open(page, width, `/?project=${projectId}&tab=worktree`, {
      listDelayMs: 2500,
    });
    const panel = page.getByRole("tabpanel", { name: "Worktree" });
    const known = panel.locator('li.core-worktree[data-task="known-list"]');
    // The list the core published is on screen while Git is still being read.
    await expect(known).toBeVisible({ timeout: 1500 });
    expect(
      await page.evaluate(() => {
        const bridge = (
          window as unknown as {
            ADE_BRIDGE: { listAsked: number; listAnswered: number };
          }
        ).ADE_BRIDGE;
        return bridge.listAsked - bridge.listAnswered;
      }),
    ).toBe(1);
    // No loading line, no «Сверяем список с Git», no error for the reading.
    await expect(page.getByText("Загружаем worktree…")).toHaveCount(0);
    await expect(page.getByText("Сверяем список с Git")).toHaveCount(0);
    await expect(panel.getByRole("alert")).toHaveCount(0);
    await page.evaluate(() => document.fonts.ready);
    await shot(panel, {
      path: info.outputPath(`worktree-known-${width}.png`),
      animations: "disabled",
    });
    // What Git found arrives in the same list, in place.
    await expect(
      panel.locator('li.core-worktree[data-task="found-by-git"]'),
    ).toBeVisible({ timeout: 5000 });
    await expect(known).toBeVisible();
  });

  test(`a repeat visit to Worktree has no loading state at ${width}px`, async ({
    page,
  }) => {
    await open(page, width, `/?project=${projectId}`, { listDelayMs: 800 });
    const tabs = page.getByRole("tablist", { name: "Разделы проекта" });
    const panel = page.getByRole("tabpanel", { name: "Worktree" });
    const loading = page.getByText(/Загружаем worktree…|Сверяем список с Git/);
    for (let visit = 0; visit < 3; visit++) {
      await tabs.getByRole("tab", { name: "Worktree", exact: true }).click();
      await expect(
        panel.locator('li.core-worktree[data-task="known-list"]'),
      ).toBeVisible({ timeout: 1000 });
      await expect(loading).toHaveCount(0);
      await tabs.getByRole("tab", { name: "Обзор", exact: true }).click();
    }
  });

  test(`«Агенты» lists the core's running roles at ${width}px`, async ({
    page,
  }, info) => {
    await open(page, width, `/?project=${projectId}&tab=agents`);
    const panel = page.getByRole("tabpanel", { name: "Агенты" });
    const list = panel.getByRole("list", { name: "Агенты", exact: true });
    const lead = list.getByRole("button", { name: /Лид разработки/ });
    await expect(lead).toBeVisible();
    // Name, client and model, account, state: from the role's terminal.
    await expect(lead).toContainText("Claude Opus");
    await expect(lead).toContainText("Claude рабочий");
    await expect(lead).toContainText("Работает");
    const worker = list.getByRole("button", { name: /Воркер 1/ });
    await expect(worker).toContainText("Codex · GPT-5");
    await expect(worker).toContainText("Codex рабочий");
    // Nothing of the demo teams stands in for the core's roles.
    await expect(panel.getByText("Пока пусто")).toHaveCount(0);
    expect(
      await page.evaluate(() => document.documentElement.scrollWidth),
    ).toBeLessThanOrEqual(width);
    await page.evaluate(() => document.fonts.ready);
    await shot(page, {
      path: info.outputPath(`agents-live-${width}.png`),
      animations: "disabled",
    });
    // A row leads to the role's own terminal tab.
    await lead.click();
    await expect(
      page
        .getByRole("tab", { name: /Лид разработки/ })
        .and(page.locator('[aria-selected="true"]')),
    ).toBeVisible();
  });

  // ADE-42: only a core gives «Нагрузка» its «Нагрузка ПК» button, so the
  // overview of this bridge is where its head is measured.
  test(`the load card's head is as tall as Worktree's at ${width}px`, async ({
    page,
  }, info) => {
    await open(page, width, `/?project=${projectId}`);
    const panel = page.getByRole("tabpanel", { name: "Обзор" });
    const machine = panel
      .locator(".ov-load")
      .getByRole("button", { name: "Нагрузка ПК" });
    await expect(machine).toBeVisible();
    await expect(panel.locator(".ov-worktree")).toBeVisible();
    await page.evaluate(() => document.fonts.ready);
    const heads = await panel.evaluate((element) => {
      const clear = (color: string) =>
        color === "transparent" || color === "rgba(0, 0, 0, 0)";
      /** A control that draws a border or a fill is part of the head. */
      const drawn = (control: Element) => {
        const style = getComputedStyle(control);
        const border =
          Number.parseFloat(style.borderTopWidth) > 0 &&
          !clear(style.borderTopColor);
        return border || !clear(style.backgroundColor);
      };
      const measure = (area: string) => {
        const card = element.querySelector(`.ov-${area}`);
        const head = card?.querySelector(".ov-row-head");
        if (!card || !head) return null;
        const boxes = [
          head,
          ...[...head.querySelectorAll("a, button")].filter(drawn),
        ].map((box) => box.getBoundingClientRect());
        const top = Math.min(...boxes.map((box) => box.top));
        const bottom = Math.max(...boxes.map((box) => box.bottom));
        return {
          height: bottom - top,
          inset: top - card.getBoundingClientRect().top,
        };
      };
      return { load: measure("load"), worktree: measure("worktree") };
    });
    console.log(`${info.project.name} heads ${JSON.stringify(heads)}`);
    expect(heads.load).not.toBeNull();
    expect(heads.worktree).not.toBeNull();
    const load = heads.load ?? { height: 0, inset: 0 };
    const worktree = heads.worktree ?? { height: 0, inset: 0 };
    expect
      .soft(Math.abs(load.height - worktree.height), "head height")
      .toBeLessThanOrEqual(1);
    expect
      .soft(Math.abs(load.inset - worktree.inset), "space above the head")
      .toBeLessThanOrEqual(1);
    // The button keeps its 44 px target above and below its drawn box. It is
    // centred first, so the target past its box is on screen to be hit.
    await machine.evaluate((button) =>
      button.scrollIntoView({ block: "center" }),
    );
    const reach = await machine.evaluate((button) => {
      const box = button.getBoundingClientRect();
      const x = box.left + box.width / 2;
      const middle = box.top + box.height / 2;
      return [-21, 21].map(
        (offset) => document.elementFromPoint(x, middle + offset) === button,
      );
    });
    expect(reach, "the 44 px target").toEqual([true, true]);
    await shot(panel, {
      path: info.outputPath(`overview-load-head-${width}.png`),
      animations: "disabled",
    });
  });
}

test(
  "«Агенты» says so when no role runs",
  { tag: "@nightly-webkit" },
  async ({ page }) => {
    await open(page, 1440, `/?project=${projectId}&tab=agents`, {
      terminals: [],
    });
    await expect(page.getByText("Работающих ролей нет")).toBeVisible();
  },
);

const unusable = [
  {
    reason: "home_missing",
    text: "Папки аккаунта нет: её удалили, переместили или это не папка",
  },
  {
    reason: "client_not_installed",
    text: "Программа для этого аккаунта не установлена на компьютере",
  },
  { reason: "signed_out", text: "В аккаунте не выполнен вход" },
  { reason: "expired", text: "Вход в аккаунт истёк" },
] as const;

async function refusedSignIn(page: Page, reason: string) {
  await open(page, 1440, "/?section=settings&settings=accounts", {
    signInRefusal: reason,
  });
  const row = page.locator("li.account").first();
  await row.getByRole("button", { name: /^Действия: / }).click();
  await row.getByRole("button", { name: "Войти", exact: true }).click();
  return row;
}

for (const { reason, text } of unusable) {
  test(
    `a sign-in that cannot run says why: ${reason}`,
    { tag: "@nightly-webkit" },
    async ({ page }) => {
      const row = await refusedSignIn(page, reason);
      const problem = row.getByRole("alert");
      await expect(problem).toContainText(text);
      await expect(problem).not.toContainText("Аккаунт сейчас недоступен");
      if (reason === "client_not_installed") {
        const link = row.getByRole("link", {
          name: "Как установить программу",
        });
        await expect(link).toBeVisible();
        await expect(link).toHaveAttribute(
          "href",
          "https://code.claude.com/docs/en/setup",
        );
      }
      if (reason !== "home_missing" && reason !== "client_not_installed")
        await expect(row.locator(".account-fix")).toHaveCount(0);
    },
  );
}

test("a missing account folder can be added where it moved to", async ({
  page,
}) => {
  const row = await refusedSignIn(page, "home_missing");
  // The reason names the path that is gone and what to do about it.
  await expect(row).toContainText("Папки нет по пути /fixture/.claude");
  await row.getByRole("button", { name: "Добавить папку" }).click();
  const client = page.locator(
    'section.accounts-client[data-client="claude_code"]',
  );
  const path = client.locator('form input[name="account-home"]');
  await path.fill("/fixture/.claude-moved");
  await path.press("Enter");
  // The core was asked to register the folder at its new place, and the
  // form is done.
  await expect
    .poll(() =>
      page.evaluate(
        () =>
          (window as unknown as { ADE_BRIDGE: { registered: unknown[] } })
            .ADE_BRIDGE.registered,
      ),
    )
    .toMatchObject([{ client: "claude_code", path: "/fixture/.claude-moved" }]);
  await expect(client.locator("form")).toHaveCount(0);
});

test(
  "a missing account folder's entry can be removed",
  { tag: "@nightly-webkit" },
  async ({ page }) => {
    const row = await refusedSignIn(page, "home_missing");
    await row.getByRole("button", { name: "Убрать эту запись" }).click();
    await row.getByRole("button", { name: "Да, убрать" }).click();
    await expect
      .poll(() =>
        page.evaluate(
          () =>
            (window as unknown as { ADE_BRIDGE: { removed: unknown[] } })
              .ADE_BRIDGE.removed,
        ),
      )
      .toMatchObject([{ account_id: claudeId }]);
  },
);

test(
  "kept project accounts are read-only until the core has answered",
  { tag: "@nightly-webkit" },
  async ({ page }) => {
    await open(page, 1440, `/?project=${projectId}&tab=settings`);
    const tabs = page.getByRole("tablist", { name: "Разделы проекта" });
    const block = page.getByRole("region", { name: "Аккаунты проекта" });
    // ADE-167: the share is a select; its closed list holds the same text.
    const share = block.getByRole("combobox", { name: "Предел проекта" });
    await expect(share).toHaveText("Без предела");
    await expect(block.getByRole("button", { name: "Изменить" })).toBeEnabled();
    await tabs.getByRole("tab", { name: "Обзор", exact: true }).click();
    // The next reading is held: the kept policy shows, and cannot be edited.
    await page.evaluate(() => {
      (
        window as unknown as { ADE_BRIDGE: { projectGetDelayMs: number } }
      ).ADE_BRIDGE.projectGetDelayMs = 2500;
    });
    await tabs.getByRole("tab", { name: "Настройки", exact: true }).click();
    await expect(share).toHaveText("Без предела", { timeout: 1000 });
    await expect(
      block.getByRole("button", { name: "Изменить" }),
    ).toBeDisabled();
    await expect(share).toBeDisabled();
    await expect(block.getByText(/пока менять их нельзя/)).toBeVisible();
    await expect(block.getByText("Загружаем аккаунты проекта…")).toHaveCount(0);
    await expect(block.getByRole("button", { name: "Изменить" })).toBeEnabled({
      timeout: 5000,
    });
    await expect(share).toBeEnabled();
    await expect(block.getByText(/пока менять их нельзя/)).toHaveCount(0);
  },
);

test(
  "a start line is not kept across an accounts event",
  { tag: "@nightly-webkit" },
  async ({ page }) => {
    await open(page, 1440, `/?project=${projectId}&tab=terminals`);
    const tabs = page.getByRole("tablist", { name: "Разделы проекта" });
    const panel = page.getByRole("tabpanel", { name: "Терминалы" });
    const menu = panel.getByRole("button", { name: "Терминал с агентом" });
    await menu.click();
    const line = panel.locator(".terminal-launch-hint");
    await expect(line.first()).toContainText("Claude рабочий");
    await menu.click();
    await tabs.getByRole("tab", { name: "Обзор", exact: true }).click();
    // The registry changes while the next answer is held.
    await page.evaluate(
      ({ account }) => {
        const bridge = (
          window as unknown as {
            ADE_BRIDGE: {
              resolveDelayMs: number;
              emit(name: string, data: object): void;
            };
          }
        ).ADE_BRIDGE;
        bridge.resolveDelayMs = 2500;
        bridge.emit("account.updated", {
          account: { ...account, label: "Claude переименован" },
        });
      },
      { account: accounts[0] },
    );
    await tabs.getByRole("tab", { name: "Терминалы", exact: true }).click();
    await menu.click();
    // The old name is not shown for an account the registry has changed.
    await expect(line.first()).not.toContainText("Claude рабочий");
    await expect(line.first()).toContainText("Claude переименован", {
      timeout: 5000,
    });
  },
);

for (const [width, height] of [
  [390, 844],
  [800, 600],
] as const) {
  test(
    `@webkit launch options and palette show distinct account hints at ${width}px`,
    {
      annotation: {
        type: "why-widths",
        description:
          "The phone and compact desktop have different space for the open launch menu and its wrapped hints.",
      },
    },
    async ({ browser, baseURL }, info) => {
      const scenarios = [
        {
          name: "no-account-and-not-installed",
          startRefusals: {
            claude_code: "no_account",
            codex: "client_not_installed",
          },
          hints: [
            [
              "Запустить Claude",
              "Аккаунта нет. Программа возьмёт папку из вашего окружения.",
            ],
            ["Запустить Codex", "Программа не установлена."],
          ],
          capture: true,
        },
        {
          name: "skipped-and-selected",
          startRefusals: { claude_code: "signed_out" },
          hints: [
            [
              "Запустить Claude",
              "Вкладка откроется без аккаунта «Claude рабочий». Причина: вход не выполнен. Программа возьмёт папку из вашего окружения.",
            ],
            ["Запустить Codex", "«Codex рабочий», по умолчанию"],
          ],
          capture: true,
        },
        {
          name: "check-failed",
          startRefusals: { claude_code: "unavailable" },
          hints: [["Запустить Claude", "Не удалось узнать аккаунт."]],
          capture: false,
        },
      ] as const;

      for (const scenario of scenarios) {
        await test.step(scenario.name, async () => {
          const page = await browser.newPage({ baseURL, locale: "ru-RU" });
          try {
            await page.addInitScript(() =>
              localStorage.setItem("ade.ui.language.v1", "ru"),
            );
            await open(page, width, `/?project=${projectId}&tab=terminals`, {
              startRefusals: scenario.startRefusals,
            });
            await page.setViewportSize({ width, height });
            const panel = page.getByRole("tabpanel", { name: "Терминалы" });
            const menu = panel.getByRole("button", {
              name: "Терминал с агентом",
            });
            await menu.click();
            for (const [name, hint] of scenario.hints) {
              const button = panel.getByRole("button", { name, exact: true });
              await expect(button.locator(".terminal-launch-hint")).toHaveText(
                hint,
              );
            }
            if (scenario.capture) {
              await shot(page, {
                path: info.outputPath(
                  `start-menu-${scenario.name}-ru-${width}.png`,
                ),
                animations: "disabled",
              });
            }
            await menu.click();
            await page
              .getByRole("button", { name: "Палитра команд", exact: true })
              .click();
            const palette = page.getByRole("dialog", {
              name: "Палитра команд",
            });
            for (const [name, hint] of scenario.hints) {
              await palette.getByRole("combobox").fill(name);
              const option = palette.getByRole("option", { name, exact: true });
              if (hint === "Программа не установлена.") {
                await expect(option.locator(".palette-reason")).toHaveText(
                  hint,
                );
              } else {
                await expect(option.locator(".palette-detail")).toHaveText(
                  `${hint} · на компьютере`,
                );
              }
            }
          } finally {
            await page.close();
          }
        });
      }
    },
  );
}

test(
  "«Агенты» keeps a role's account label when the core is lost",
  { tag: "@nightly-webkit" },
  async ({ page }) => {
    await open(page, 1440, `/?project=${projectId}&tab=agents`);
    const list = page
      .getByRole("tabpanel", { name: "Агенты" })
      .getByRole("list", { name: "Агенты", exact: true });
    const lead = list.getByRole("button", { name: /Лид разработки/ });
    await expect(lead).toContainText("Claude рабочий");
    await page.evaluate(() =>
      (
        window as unknown as { ADE_BRIDGE: { disconnect(): void } }
      ).ADE_BRIDGE.disconnect(),
    );
    await expect(page.getByText("Ядро: работает")).toHaveCount(0);
    await expect(lead).toContainText("Claude рабочий");
    await expect(lead).not.toContainText("нет аккаунта");
  },
);

for (const width of [1024, 1440]) {
  test(`the project's tabs are all reachable at ${width}px`, async ({
    page,
  }, info) => {
    await open(page, width, `/?project=${projectId}&tab=agents`);
    const bar = page.getByRole("tablist", { name: "Разделы проекта" });
    const last = bar.getByRole("tab", { name: "Настройки", exact: true });
    // Measure the row only once its tabs have rendered.
    await expect(last).toBeVisible();
    const fits = () =>
      bar.evaluate((element) => element.scrollWidth <= element.clientWidth);
    if (width === 1440) {
      // The whole row is in view, the last tab whole.
      expect(await fits()).toBe(true);
    } else if (!(await fits())) {
      // A row that scrolls says so with a fade at its end.
      await expect(bar).toHaveAttribute("data-more-end", "");
      expect(
        await bar.evaluate((element) => getComputedStyle(element).maskImage),
      ).toContain("gradient");
    }
    await last.scrollIntoViewIfNeeded();
    const inside = await page.evaluate(() => {
      const row = document.querySelector(
        '[role="tablist"][aria-label="Разделы проекта"]',
      );
      const tab = [...document.querySelectorAll('[role="tab"]')].find(
        (item) => item.textContent?.trim() === "Настройки",
      );
      if (!row || !tab) return false;
      const a = row.getBoundingClientRect();
      const b = tab.getBoundingClientRect();
      return b.left >= a.left - 1 && b.right <= a.right + 1;
    });
    expect(inside).toBe(true);
    await page.evaluate(() => document.fonts.ready);
    await shot(page, {
      path: info.outputPath(`agents-tabs-${width}.png`),
      animations: "disabled",
    });
  });
}

test("the client's mark does not touch its name in the roster", async ({
  page,
}) => {
  await open(page, 1440, `/?project=${projectId}&tab=agents`);
  // The rows render after the page opens: measure only once one is there.
  await expect(
    page.locator(".agent-row-model .client-name").first(),
  ).toBeVisible();
  const gap = await page.evaluate(() => {
    const name = document.querySelector(".agent-row-model .client-name");
    const mark = name?.querySelector(".client-mark");
    const text = [...(name?.childNodes ?? [])].find(
      (node) => node.nodeType === Node.TEXT_NODE,
    );
    if (!mark || !text) return null;
    const range = document.createRange();
    range.selectNodeContents(text);
    return (
      range.getBoundingClientRect().left - mark.getBoundingClientRect().right
    );
  });
  expect(gap).not.toBeNull();
  expect(gap ?? 0).toBeGreaterThanOrEqual(3);
});

for (const [width, height] of [
  [390, 844],
  [800, 600],
] as const) {
  test(`@webkit ADE-889 frame unavailable program in English at ${width}px`, async ({
    page,
  }, info) => {
    await page.addInitScript(() =>
      localStorage.setItem("ade.ui.language.v1", "en"),
    );
    await open(page, width, "/?section=settings&settings=accounts", {
      signInRefusal: "client_not_installed",
    });
    await page.setViewportSize({ width, height });
    const row = page.locator("li.account").first();
    await row.getByRole("button", { name: /^Actions: / }).click();
    await row.getByRole("button", { name: "Sign in", exact: true }).click();
    const error = row.getByRole("alert");
    await expect(error).toContainText(
      "The program for this account is not installed on this computer",
    );
    await error.scrollIntoViewIfNeeded();
    await expect(error).toBeInViewport({ ratio: 0.99 });
    await shot(page, {
      path: info.outputPath(`account-program-unavailable-en-${width}.png`),
    });
  });
}
