// ADE-438: what stays readable in a bar or a row that runs out of room: the
// labels of the project's tabs after the window widens, and the sandbox mark
// beside a long agent name. The core here is a bridge in the page: no real
// core, client or account is involved.
import { writeFile } from "node:fs/promises";
import { expect, test, type Page } from "@playwright/test";
import { addCoreBridge, shot, type FixtureBuild } from "./support/core-build";
import type {
  Common_dialogue_read_result,
  Common_Project,
  Common_Terminal,
} from "../src/ipc/wire.generated";

const projectId = "01a254bc-f780-7001-8001-5eed00000001";
const terminalId = "01a254bc-f780-7002-8002-5eed00000002";
const roleId = "01a254bc-f780-7003-8003-5eed00000003";
const accountId = "01a254bc-f780-7004-8004-5eed00000004";
const epoch = "01a254bc-f780-7000-8000-5eed00000000";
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
    terminals: { running: 0 },
  },
  added_at: at,
};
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
  state: "exited",
  generation: 1,
  process: null,
  exit: {
    reason: "closed",
    status: { kind: "unix_code", code: 0 },
    forced: false,
    at,
  },
  survivors: "possible",
  output_epoch: epoch,
  seq_head: 0,
  attached: 0,
  position: 0,
  created_at: at,
  accounts: [
    { client: "claude_code", account_id: accountId, resolved_by: "role" },
  ],
  agent: {
    role_id: roleId,
    client: "claude_code",
    session_mode: "new",
    model: "opus",
    effort: "high",
    state: "ended",
    state_since: at,
    session: {
      client: "claude_code",
      id: "7d1908e8-0f34-4ec7-9435-f6c3e4ccb37a",
      bound_by: "launch",
      verification: "verified",
      resumable: false,
    },
    last_error: null,
    idle_confirmed_at: null,
    limit: null,
    usage: {
      input_tokens: 11200,
      output_tokens: 1300,
      cache_read_tokens: 0,
      cache_write_tokens: 0,
      reasoning_tokens: null,
    },
    notes: ["lease_held"],
  },
};

/** The core's side of the desktop bridge, in the page before the app loads. */
function coreBridge({
  project,
  terminal,
  epoch,
  at,
  worktreeSandbox,
  build,
  desktop,
}: FixtureBuild & {
  project: Common_Project;
  terminal: Common_Terminal;
  epoch: string;
  at: string;
  worktreeSandbox?: boolean;
}) {
  const core = {
    version: "0.1.0",
    instance_id: epoch,
    boot: "fixture",
    state: "ready",
    started_at: at,
    build,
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
    environment: { source: "inherited", warning: null, read_at: at },
    git: { available: true, version: null },
    projects_root: "/projects",
  };
  const callbacks = new Map<number, (message: unknown) => void>();
  let channel: ((message: unknown) => void) | undefined;
  let index = 0;
  const ev = 1;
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
        switch (command) {
          case "core_open":
            channel = callbacks.get(
              (args as { channel: { id: number } }).channel.id,
            );
            index = 0;
            return { conn: 1 };
          case "desktop_build":
            return desktop;
          case "list_repositories":
            return [];
          case "core_send": {
            const body = args as Uint8Array;
            const frame = JSON.parse(decoder.decode(body.subarray(1))) as {
              t: string;
              id: number;
              op: string;
            };
            if (frame.t === "hello")
              send({
                t: "welcome",
                protocol: 1,
                core,
                features: ["agents", "accounts", "account_model_catalog"],
                limits,
                principal: { kind: "owner", via: "peer" },
                grants: [{ ops: ["*"], scope: { kind: "all" } }],
              });
            if (frame.t !== "req") return null;
            switch (frame.op) {
              case "core.status":
                reply(frame.id, {
                  ...status,
                  limits,
                  ...(worktreeSandbox
                    ? { sandbox: { worktree: { available: true } } }
                    : {}),
                });
                break;
              case "events.subscribe":
                reply(frame.id, {
                  sub: 1,
                  cursor: { epoch, ev },
                  snapshot: {
                    core: status,
                    projects: [project],
                    terminals: [terminal],
                    operations: [],
                    worktrees: [],
                  },
                });
                break;
              case "terminal.list":
                reply(frame.id, { terminals: [terminal] });
                break;
              case "role.list":
                reply(frame.id, { roles: [] });
                break;
              case "control.approval.list":
                reply(frame.id, { approvals: [] });
                break;
              case "control.session.list":
                reply(frame.id, { sessions: [] });
                break;
              case "worktree.list":
                reply(frame.id, { worktrees: [] });
                break;
              case "account.list":
                reply(frame.id, {
                  accounts: [
                    {
                      id: terminal.accounts?.[0]?.account_id,
                      label: "Рабочий аккаунт",
                    },
                  ],
                });
                break;
              case "account.project.get":
                reply(frame.id, {});
                break;
              case "account.model_options":
                reply(frame.id, {
                  default_model: "claude-opus-5-5",
                  models: [
                    {
                      id: "claude-opus-5-5",
                      output_micros_per_mtok: 25_000_000,
                      efforts: null,
                    },
                  ],
                  efforts: ["low", "medium", "high", "xhigh", "max"],
                  catalog: {
                    account_id: terminal.accounts?.[0]?.account_id ?? null,
                    account_kind: "subscription",
                    source: "ade_builtin",
                    fetched_at: null,
                    stale_at: null,
                    published_on: "2026-12-17",
                    refreshable: false,
                    status: "ready",
                    error: null,
                  },
                });
                break;
              case "dialogue.read":
                reply(frame.id, {
                  state: "available",
                  client: "claude_code",
                  session_id: terminal.agent?.session?.id ?? undefined,
                  generation: terminal.generation,
                  items: [],
                  start: 0,
                  end: 0,
                  size: 0,
                  older: false,
                  more: false,
                } satisfies Common_dialogue_read_result);
                break;
              default:
                send({
                  t: "res",
                  id: frame.id,
                  ev,
                  ok: false,
                  error: {
                    code: "unsupported",
                    message: frame.op,
                    retryable: false,
                    admitted: false,
                    details: {},
                  },
                });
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

/** Two frames: what the page does before it paints has then run once. */
function nextFrame(page: Page) {
  return page.evaluate(
    () =>
      new Promise<void>((done) =>
        requestAnimationFrame(() => requestAnimationFrame(() => done())),
      ),
  );
}

/**
 * Records, in the page and from its start, what reaches the project's tab bar:
 * the window's resize, the bar's new size, and how many labels its marks hide.
 * It never asks the page for a layout, which could itself bring the bar up to
 * date.
 */
function recordTabBar() {
  const log: string[] = [];
  Object.assign(window, { ADE_TAB_BAR_LOG: log });
  addEventListener("resize", () => log.push("resize"));
  const search = new MutationObserver(() => {
    const bar = document.querySelector(".project-page > .project-tabs-frame");
    if (!bar) return;
    search.disconnect();
    const marks = () => {
      const hidden = bar.querySelectorAll("[data-clipped]").length;
      const arrow = bar.hasAttribute("data-overflow") ? ", overflow" : "";
      log.push(`${hidden} labels hidden${arrow}`);
    };
    marks();
    new MutationObserver(marks).observe(bar, {
      subtree: true,
      attributeFilter: [
        "data-clipped",
        "data-more-end",
        "data-more-start",
        "data-overflow",
      ],
    });
    new ResizeObserver(([entry]) =>
      log.push(`bar ${Math.round(entry?.contentRect.width ?? 0)}px wide`),
    ).observe(bar);
  });
  search.observe(document, { childList: true, subtree: true });
}

/** The project's tab bar as the page holds it now, without waiting. */
function readTabBar(page: Page) {
  return page.evaluate(() => {
    const bar = document.querySelector(".project-page > .project-tabs-frame")!;
    const row = bar.querySelector('[role="tablist"]')!;
    const tabs = [...row.querySelectorAll<HTMLElement>('[role="tab"]')];
    const outer = bar.getBoundingClientRect();
    const place = (
      left: number,
      top: number,
      right: number,
      bottom: number,
    ) => {
      const x = Math.floor(left);
      const y = Math.floor(top);
      return {
        x,
        y,
        width: Math.ceil(right) - x,
        height: Math.ceil(bottom) - y,
      };
    };
    // The arrow is as large as a tab is high and ends where the bar ends.
    const arrow = tabs[0]!.offsetHeight;
    return {
      log: Reflect.get(window, "ADE_TAB_BAR_LOG") as string[],
      overflow: bar.hasAttribute("data-overflow"),
      moreEnd: row.hasAttribute("data-more-end"),
      arrow: place(
        outer.right - arrow,
        outer.top,
        outer.right,
        outer.top + arrow,
      ),
      labels: tabs.map((tab) => {
        const label = tab.querySelector("span")!;
        const box = label.getBoundingClientRect();
        return {
          name: tab.getAttribute("aria-label") ?? "",
          fits: tab.getBoundingClientRect().right <= outer.right + 1,
          clipped: label.hasAttribute("data-clipped"),
          visibility: getComputedStyle(label).visibility,
          box: place(box.left, box.top, box.right, box.bottom),
        };
      }),
    };
  });
}

type Place = Awaited<ReturnType<typeof readTabBar>>["arrow"];

/** Of these places, the ones where the two pictures differ. */
function drawnPlaces(
  page: Page,
  shown: Buffer,
  bare: Buffer,
  places: { name: string; box: Place }[],
) {
  return page.evaluate(
    async ({ shown, bare, places }) => {
      const pixels = async (png: string) => {
        const bytes = Uint8Array.from(atob(png), (char) => char.charCodeAt(0));
        const image = await createImageBitmap(
          new Blob([bytes], { type: "image/png" }),
        );
        const canvas = document.createElement("canvas");
        canvas.width = image.width;
        canvas.height = image.height;
        const context = canvas.getContext("2d");
        if (!context) throw new Error("no canvas");
        context.drawImage(image, 0, 0);
        return context;
      };
      const [frame, empty] = [await pixels(shown), await pixels(bare)];
      return places
        .filter(({ box: { x, y, width, height } }) => {
          const under = empty.getImageData(x, y, width, height).data;
          return frame
            .getImageData(x, y, width, height)
            .data.some(
              (value, index) => Math.abs(value - (under[index] ?? 0)) > 64,
            );
        })
        .map(({ name }) => name);
    },
    {
      shown: shown.toString("base64"),
      bare: bare.toString("base64"),
      places,
    },
  );
}

/** The tabs of this fixture's project, in order; never read from the bar. */
const tabNames = [
  "Обзор",
  "Задачи",
  "Агенты",
  "Терминалы",
  "Код",
  "Worktree",
  "CI",
  "Настройки",
];

// ADE-438: on a phone the bar hides the labels its edge cuts off and says that
// it goes on. In a window that then grows, every tab fits: every label is drawn
// and the arrow is gone. The bar measures itself in the frame after the change,
// and WebKit's picture does not wait for that frame, so the case does.
for (const way of ["after-a-frame", "pointed-at", "in-steps"]) {
  test(`the project's tabs have their labels after the window widens, ${way}`, async ({
    page,
  }, info) => {
    const widen = (width: number) =>
      page.setViewportSize({ width, height: width === 390 ? 844 : 900 });
    /** On the last tab at 1024px; the case checks that after the picture. */
    const point = { x: 795, y: 151 };
    const active: Common_Terminal = {
      ...terminal,
      state: "running",
      exit: null,
      agent: { ...terminal.agent!, state: "running", sandbox: "worktree" },
    };
    await page.addInitScript(recordTabBar);
    await widen(390);
    await addCoreBridge(page, coreBridge, {
      project: { ...project, agent_mode: "team" },
      terminal: active,
      epoch,
      at,
      worktreeSandbox: true,
    });
    await page.goto(`/?project=${projectId}&tab=agents`);
    await expect(page.locator(".agent-row .worktree-sandbox-mark")).toHaveText(
      "В песочнице",
    );

    if (way === "in-steps")
      for (let width = 430; width < 1024; width += 40) {
        await widen(width);
        await nextFrame(page);
      }
    await widen(1024);
    if (way === "pointed-at") await page.mouse.move(point.x, point.y);
    await nextFrame(page);
    const shown = await shot(page, {
      path: info.outputPath(`ade-438-tabs-1024-${way}.png`),
      animations: "disabled",
    });

    const bar = await readTabBar(page);
    await page.addStyleTag({
      content:
        ".project-tab > span, .project-tabs-scroll { visibility: hidden !important; }",
    });
    const bare = await shot(page, { animations: "disabled" });
    const drawn = await drawnPlaces(page, shown, bare, [
      ...bar.labels,
      { name: "arrow", box: bar.arrow },
    ]);
    await writeFile(
      info.outputPath(`ade-438-tabs-1024-${way}.json`),
      JSON.stringify({ drawn, afterPicture: bar }, null, 2),
    );

    expect(
      bar.log.filter((line) => /^[1-9]\d* labels hidden/.test(line)),
      "the phone's bar cuts off some labels",
    ).not.toEqual([]);
    expect(
      bar.labels.map(({ name }) => name),
      "the bar has every tab of the project",
    ).toEqual(tabNames);
    expect(
      bar.labels.filter(({ fits }) => !fits),
      "every tab fits at 1024px",
    ).toEqual([]);
    if (way === "pointed-at") {
      const { box } = bar.labels.at(-1)!;
      expect(
        point.x > box.x &&
          point.x < box.x + box.width &&
          point.y > box.y &&
          point.y < box.y + box.height,
        "the pointer is on the last tab",
      ).toBe(true);
    }
    expect(
      drawn,
      `drawn in the picture; the bar's record: ${bar.log.join("; ")}`,
    ).toEqual(tabNames);
  });
}

// ADE-438: a long name beside the sandbox mark, in each place that shows both.
for (const place of [
  {
    key: "roster",
    mode: "team" as const,
    tab: "agents",
    box: ".agent-row",
    name: ".agent-row-name",
  },
  {
    key: "header",
    mode: "team" as const,
    tab: "terminals",
    box: ".terminal-head",
    name: ".terminal-tab.is-active .terminal-tab-name",
  },
  {
    key: "single",
    mode: "single" as const,
    tab: "overview",
    box: ".single-agent-card",
    name: ".role-tab-title h5",
  },
]) {
  for (const width of [390, 1024]) {
    for (const language of ["ru", "en"] as const) {
      test(`a long agent name leaves the sandbox mark whole, ${place.key} at ${width}px in ${language}`, async ({
        page,
      }, info) => {
        const ru = language === "ru";
        const title = ru
          ? "Разработчик интерфейса и проверки доступности страниц оплаты для международных клиентов"
          : "Interface and accessibility engineer for the payment pages of international customers";
        const active: Common_Terminal = {
          ...terminal,
          title,
          title_user: title,
          state: "running",
          exit: null,
          agent: { ...terminal.agent!, state: "running", sandbox: "worktree" },
        };
        await page.addInitScript((locale) => {
          localStorage.setItem("ade.ui.language.v1", locale);
        }, language);
        await page.setViewportSize({
          width,
          height: width === 390 ? 844 : 900,
        });

        await addCoreBridge(page, coreBridge, {
          project: { ...project, agent_mode: place.mode },
          terminal: active,
          epoch,
          at,
          worktreeSandbox: true,
        });
        await page.goto(`/?project=${projectId}&tab=${place.tab}`);
        const box = page.locator(place.box);
        const mark = box.locator(".worktree-sandbox-mark");
        await expect(box.locator(place.name)).toContainText(title);
        if (width === 390 && place.key === "header") {
          await expect(mark).toBeHidden();
          const details = box.getByRole("button", {
            name: ru ? "Об агенте, Работает" : "About the agent, Running",
            exact: true,
          });
          await expect(details).toBeVisible();
          await details.click();
          await expect(mark).toBeVisible();
        }
        await expect(mark).toHaveText(ru ? "В песочнице" : "Sandboxed");
        await page.evaluate(() => document.fonts.ready);
        await mark.scrollIntoViewIfNeeded();
        await shot(page, {
          path: info.outputPath(
            `ade-438-long-name-${place.key}-${language}-${width}.png`,
          ),
          animations: "disabled",
        });

        const layout = await box.evaluate((element, nameSelector) => {
          const lines = (node: Node) => {
            const range = document.createRange();
            range.selectNodeContents(node);
            return [...range.getClientRects()];
          };
          const mark = element.querySelector(".worktree-sandbox-mark")!;
          const outer = element.getBoundingClientRect();
          const own = mark.getBoundingClientRect();
          const name = element
            .querySelector(nameSelector)!
            .getBoundingClientRect();
          return {
            markLines: lines(mark).length,
            markCut: mark.scrollWidth > mark.clientWidth + 1,
            markInside:
              own.left >= outer.left - 1 && own.right <= outer.right + 1,
            nameOverMark:
              name.left < own.right - 1 &&
              name.right > own.left + 1 &&
              name.top < own.bottom - 1 &&
              name.bottom > own.top + 1,
          };
        }, place.name);
        expect(layout).toEqual({
          markLines: 1,
          markCut: false,
          markInside: true,
          nameOverMark: false,
        });
        expect(
          await page.evaluate(() => document.documentElement.scrollWidth),
        ).toBeLessThanOrEqual(width);
      });
    }
  }
}
