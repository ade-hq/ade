// Probe only: the frames of ADE-935. Not for main.
import { expect, test, type Page, type TestInfo } from "@playwright/test";
import { fixtureWelcome } from "../src/ipc/fake/core";
import type { ClientFrame } from "../src/ipc/wire";
import type { Common_Terminal } from "../src/ipc/wire.generated";
import { addCoreBridge, shot, type FixtureBuild } from "./support/core-build";
import {
  ago,
  epoch,
  roles as sharedRoles,
  teamId,
  teamProject,
  terminals as sharedTerminals,
} from "./support/control-core";

test.describe.configure({ mode: "parallel" });

type Language = "ru" | "en";
const id = (group: number, n: number) =>
  `01a254bc-f780-70${String(group).padStart(2, "0")}-8035-${String(n).padStart(12, "0")}`;
const folderId = (n: number) => id(40, n);
const taskId = (n: number) => id(41, n);

const words = {
  ru: {
    tasks: [
      "Форма оплаты картой",
      "Повторное списание по карте, когда банк ответил позже, чем закрылось окно оплаты, и чек уже ушёл покупателю",
      "Чеки в письмах",
      "Поля адреса",
      "Возврат на другую карту",
      "Проверка срока карты",
    ],
    long: "Исполнитель переноса расчёта комиссии платёжного шлюза в отдельную службу",
  },
  en: {
    tasks: [
      "Card payment form",
      "A repeated card charge when the bank answered after the payment window had closed and the receipt was already sent",
      "Receipts in letters",
      "Address fields",
      "Refund to another card",
      "Card expiry check",
    ],
    long: "Worker moving the payment gateway's commission calculation into a separate service",
  },
} as const;

type Kind =
  | "main"
  | "work"
  | "long"
  | "no-task"
  | "removed"
  | "ready"
  | "review"
  | "dirty"
  | "ignored"
  | "outside"
  | "failed"
  | "program"
  | "changed"
  | "pinned"
  | "two"
  | "unknown";
const first: Kind[] = ["main", "work", "long", "no-task", "removed"];
const more: Kind[] = [
  "ready",
  "review",
  "dirty",
  "unknown",
  "two",
  "outside",
  "ignored",
  "pinned",
  "failed",
  "ready",
  "work",
];
const kinds = (count: number): Kind[] =>
  Array.from({ length: count }, (_, n) =>
    n < first.length ? first[n]! : more[(n - first.length) % more.length]!,
  );

function fixture(language: Language, count: number, all: Kind[] = kinds(count)) {
  const say = words[language];
  const uuid = (n: number) => `0c1d2e3f-4a5b-4c6d-8e7f-${String(n).padStart(12, "0")}`;
  const slug = (kind: Kind, n: number) =>
    kind === "long"
      ? "feature/pay-8-repeat-charge-after-the-bank-answered-late-and-receipt-sent-with-the-second-attempt"
      : kind === "no-task"
        ? "try-sandbox"
        : `pay-${String(6 + n)}-${["card-form", "receipts", "address", "refund"][n % 4]!}`;
  const worktrees = all.map((kind, n) => {
    const main = kind === "main";
    const path = main
      ? teamProject.path
      : `/projects/.worktrees/${teamProject.key}/${n % 2 ? uuid(n) : slug(kind, n).replace("feature/", "")}`;
    return {
      id: folderId(n),
      project_id: teamId,
      path,
      canonical_path: path,
      location: main ? "main" : kind === "outside" ? "external" : "sibling",
      origin: main || kind === "outside" ? "discovered" : "ade",
      task: main ? null : kind === "no-task" ? uuid(n) : slug(kind, n),
      branch: main ? "main" : slug(kind, n),
      head: "a".repeat(40),
      base_commit: main ? null : "a".repeat(40),
      state: kind === "failed" ? "failed" : "ready",
      locked: null,
      prunable: null,
      path_issue: null,
      holders: [],
      pinned_at: kind === "pinned" ? ago(100) : null,
      created_at: ago(5000 - n * 60),
      updated_at: ago(600),
    };
  });
  const base = sharedTerminals[0]!;
  const agent = (n: number, title: string, folder: number, state: string): Common_Terminal =>
    ({
      ...base,
      id: id(42, n),
      worktree_id: folderId(folder),
      title,
      title_user: title,
      position: n,
      agent: { ...base.agent!, role_id: id(43, n), state, state_since: ago(state === "ended" ? 90 : 5), idle_confirmed_at: state === "waiting_input" ? ago(4) : null },
    }) as Common_Terminal;
  const terminals: Common_Terminal[] = [agent(1, "PM", 0, "waiting_input"), agent(2, "Lead", 0, "running")];
  const closed: Common_Terminal[] = [];
  const tasks: object[] = [];
  const task = (n: number, folder: number, isClosed: boolean) =>
    tasks.push({
      id: taskId(n), project_id: teamId, key: `PAY-${String(6 + n)}`, title: say.tasks[(n - 1) % say.tasks.length],
      state: isClosed ? "closed" : "open", status: isClosed ? "closed" : "working", step: isClosed ? "merge" : "worker",
      kind: "implementation", branch: null, head: null, holder: null, assignments: [], parent_id: null, stacked_on: null, report_id: null,
      worktree_id: folderId(folder), review: null, outcome: isClosed ? "merged" : null, ci: "none", created_at: ago(300), updated_at: ago(100 + n),
    });
  const judged = (n: number, reason: string | null, holds: "all" | "automatic" | null, details: object = {}, partly = false) => ({
    worktree_id: folderId(n), branch: worktrees[n]!.branch, head: "a".repeat(40), task_ids: tasks.length ? [taskId(n)] : [], reason, holds, details, partly_removed: partly,
  });
  const plan: object[] = [];
  const unsaved: Record<string, number | null> = {};
  for (const [n, kind] of all.entries()) {
    unsaved[folderId(n)] = { main: 2, work: 3, long: 12, dirty: 7, review: 0, unknown: null, failed: null }[kind as "main"] ?? (kind === "unknown" || kind === "failed" ? null : 0);
    if (kind !== "main" && kind !== "no-task" && kind !== "outside") task(n, n, ["removed", "ready", "ignored", "failed", "pinned", "dirty", "program", "changed"].includes(kind));
    if (kind === "two") tasks.push({ ...(tasks.at(-1) as object), id: taskId(500 + n), key: `PAY-${String(500 + n)}`, title: say.tasks[3], updated_at: ago(900) });
    if (kind === "work" || kind === "review" || kind === "long" || kind === "two") {
      const title = kind === "long" ? say.long : kind === "review" ? `Reviewer ${String(n)}` : `Worker ${String(n)}`;
      const seat = agent(10 + n, title, n, kind === "long" ? "waiting_approval" : kind === "two" ? "waiting_input" : "running");
      terminals.push(seat);
      if (kind === "review") terminals.push(agent(100 + n, `Worker ${String(n)}`, n, "waiting_input"));
      plan.push(judged(n, "in_use", "all", { terminal_ids: [seat.id] }));
    } else if (kind === "main") plan.push(judged(n, "main_folder", "all"));
    else if (kind === "no-task") plan.push(judged(n, "no_closed_task", "automatic"));
    else if (kind === "outside") plan.push(judged(n, "external", "all"));
    else if (kind === "dirty") plan.push(judged(n, "uncommitted", "all", { modified: 5, untracked: 2 }));
    else if (kind === "ignored") plan.push(judged(n, "ignored_files", "all", { groups: [".env", "certs", "logs"].map((path) => ({ path, files: 1 })), count: 3 }));
    else if (kind === "pinned") plan.push(judged(n, "pinned", "all"));
    else if (kind === "unknown") plan.push(judged(n, "task_open", "all", { task_ids: [taskId(n)] }));
    else if (kind === "program") plan.push(judged(n, "outside_program", "all", { programs: ["code"] }));
    else if (kind === "changed") plan.push(judged(n, "changed_since_close", "all"));
    else if (kind === "failed") plan.push(judged(n, null, null, {}, true));
    else plan.push(judged(n, null, null));
    if (["removed", "ready", "dirty", "ignored", "pinned"].includes(kind))
      closed.push({ ...agent(200 + n, `Worker ${String(n)}`, n, "ended"), state: "closed", exit: { status: { kind: "code", code: 0 }, reason: "closed", forced: false, at: ago(90 + n * 40) } } as unknown as Common_Terminal);
  }
  const role = (item: Common_Terminal, gone: boolean) => ({
    ...sharedRoles.find((each) => each.key === "dev-2")!, id: item.agent!.role_id, key: item.id.slice(-6), title: item.title, terminal_id: gone ? null : item.id, state: gone ? "ended" : item.agent!.state, removed_at: gone ? ago(80) : null,
  });
  return {
    language,
    welcome: fixtureWelcome,
    project: { ...teamProject, summary: { ...teamProject.summary, worktrees: { ...teamProject.summary.worktrees, total: count, sibling: count - 1 } } },
    roles: [...terminals.map((item) => role(item, false)), ...closed.map((item) => role(item, true))],
    terminals,
    closed,
    worktrees,
    tasks,
    plan,
    unsaved,
    /** Milliseconds of every folder's own answer; one folder may never answer. */
    answers: 5,
    silent: null as string | null,
    log: [
      { op_id: id(44, 1), at: ago(600), path: `/projects/.worktrees/${teamProject.key}/old-form`, branch: "feature/old-form", task_ids: [], by: { kind: "owner" }, outcome: "removed", freed_bytes: 1_400_000_000 },
      { op_id: id(44, 2), at: ago(1600), path: `/projects/.worktrees/${teamProject.key}/pay-2-bank`, branch: "pay-2-bank", task_ids: [], by: { kind: "automatic" }, outcome: "removed", freed_bytes: 100_000_000 },
    ],
    lastPass: { at: ago(400), mode: "suggest", removed: 0, freed_bytes: 0, removable: 2, kept: {} },
    epoch,
  };
}
type Setup = FixtureBuild & ReturnType<typeof fixture>;

function bridge(setup: Setup) {
  localStorage.setItem("ade.ui.language.v1", setup.language);
  const callbacks = new Map<number, (message: unknown) => void>();
  let channel: ((message: unknown) => void) | undefined;
  let index = 0;
  let sub = 0;
  let now = 0;
  let most = 0;
  const { limits } = setup.welcome;
  const core = { ...setup.welcome.core, boot: "fixture", build: setup.build };
  const status = {
    core,
    store: { state: "ok", schema_version: 17, path: "/state/test.db", last_backup: null, last_backup_missing: false },
    environment: { source: "inherited", warning: null, read_at: core.started_at },
    git: { available: true, version: null },
    projects_root: "/projects",
  };
  const send = (body: object) => {
    const payload = new TextEncoder().encode(JSON.stringify(body));
    const message = new Uint8Array(payload.length + 1);
    message.set(payload, 1);
    channel?.({ index: index++, message });
  };
  const live = setup.roles.filter((item) => item.removed_at === null);
  function answer(request: Extract<ClientFrame, { t: "req" }>) {
    const { id } = request;
    const op: string = request.op;
    const args = (request.args ?? {}) as { include_closed?: boolean; include_removed?: boolean; worktree_id?: string; worktree_ids?: string[] };
    const reply = (result: object) => send({ t: "res", id, ev: 1, ok: true, result });
    const refuse = (code: string) => send({ t: "res", id, ev: 1, ok: false, error: { code, message: "Fixture refusal", retryable: false, admitted: false, details: {} } });
    switch (op) {
      case "core.status": return reply({ ...status, limits });
      case "events.subscribe":
        return reply({ sub: ++sub, cursor: { epoch: setup.epoch, ev: 1 }, snapshot: { core: status, projects: [setup.project], roles: live, terminals: setup.terminals, operations: [], worktrees: setup.worktrees, accounts: [] } });
      case "events.unsubscribe": return reply({});
      case "terminal.list": return reply({ terminals: args.include_closed ? [...setup.terminals, ...setup.closed] : setup.terminals });
      case "worktree.list": return reply({ worktrees: setup.worktrees });
      case "worktree.changes": {
        const folder = args.worktree_id!;
        most = Math.max(most, ++now);
        if (folder === setup.silent) return;
        setTimeout(() => {
          now--;
          const total = setup.unsaved[folder];
          if (total === null || total === undefined) return refuse("git_failed");
          const found = setup.worktrees.find((item) => item.id === folder)!;
          reply({ worktree_id: folder, project_id: found.project_id, branch: found.branch, head: found.head, merging: false, read_at: new Date().toISOString(), files: [], total, truncated: total > 0 });
        }, setup.answers);
        return;
      }
      case "worktree.cleanup.plan":
        return reply({ mode: "suggest", project_mode: "inherit", days: 3, automatic_available: true, default_branch: "main", folders: setup.plan.filter((item) => !args.worktree_ids || args.worktree_ids.includes((item as { worktree_id: string }).worktree_id)), next: null, last_pass: setup.lastPass });
      case "worktree.cleanup.log": return reply({ entries: setup.log, next: null });
      case "account.list": return reply({ accounts: [] });
      case "role.list": return reply({ roles: args.include_removed ? setup.roles : live });
      case "task.list": return reply({ tasks: setup.tasks, next: null });
      case "mail.list": return reply({ messages: [], next: null });
      case "worktree.remove": {
        const details = { modified: 0, untracked: 1 };
        const kept = setup.plan.find((item) => (item as { worktree_id: string }).worktree_id === args.worktree_id)!;
        Object.assign(kept, { reason: "uncommitted", holds: "all", details });
        return send({ t: "res", id: request.id, ev: 1, ok: false, error: { code: "worktree_kept", message: "kept", retryable: false, admitted: false, details: { ...details, reason: "uncommitted" } } });
      }
      default: return refuse("unsupported");
    }
  }
  Object.assign(window, {
    isTauri: true,
    ADE_MOST: () => most,
    __TAURI_INTERNALS__: {
      transformCallback(callback: (message: unknown) => void) {
        const next = callbacks.size + 1;
        callbacks.set(next, callback);
        return next;
      },
      unregisterCallback(gone: number) { callbacks.delete(gone); },
      async invoke(command: string, args: Uint8Array | { channel: { id: number } }) {
        if (command === "desktop_build") return setup.desktop;
        if (command === "list_repositories") return [];
        if (command === "core_open" && "channel" in args) {
          channel = callbacks.get(args.channel.id);
          index = 0;
          sub = 0;
          return { conn: 1 };
        }
        if (command === "core_send" && args instanceof Uint8Array) {
          const frame: ClientFrame = JSON.parse(new TextDecoder().decode(args.subarray(1)));
          if (frame.t === "hello") {
            const known = ["agents", "accounts", "tasks", "worktree_cleanup", "worktree_changes"];
            send({ ...setup.welcome, core, features: frame.features.filter((name) => known.includes(name)) });
          }
          if (frame.t === "req") answer(frame);
        }
        return null;
      },
    },
  });
}

async function open(page: Page, setup: ReturnType<typeof fixture>, width: number, height: number) {
  await page.setViewportSize({ width, height });
  await addCoreBridge<Setup>(page, bridge, setup);
  await page.goto(`/?project=${teamId}&tab=worktree`);
  await expect(page.locator(".wt-item")).toHaveCount(setup.worktrees.length);
  await page.evaluate(() => document.fonts.ready.then(() => undefined));
}

async function frame(page: Page, info: TestInfo, name: string) {
  // Off the row that was pressed, and past its press animation.
  await page.mouse.move(1, 1);
  await page.waitForTimeout(500);
  const seen = await page.evaluate(() => {
    const round = (all: Iterable<Element>) => [...new Set([...all].map((each) => each.getBoundingClientRect().height.toFixed(1)))].join(" ");
    const cut = [...document.querySelectorAll<HTMLElement>(".wt-table *, .wt-cleanup *")].filter((each) => {
      const style = getComputedStyle(each);
      return !each.closest("[hidden], .visually-hidden") && style.display !== "inline" && each.scrollWidth > each.clientWidth + 1 && style.textOverflow !== "ellipsis";
    }).map((each) => `${each.className}:${(each.textContent ?? "").trim().slice(0, 40)}:${String(each.scrollWidth)}>${String(each.clientWidth)}`);
    return {
      sideways: document.documentElement.scrollWidth - document.documentElement.clientWidth,
      rows: round(document.querySelectorAll(".wt-row")),
      cut: [...new Set(cut)].slice(0, 8).join(" | "),
      ids: (document.querySelector(".wt-table") as HTMLElement).innerText.match(/[0-9a-f]{8}-[0-9a-f]{4}-/gi)?.length ?? 0,
      table: document.querySelector(".wt-table")!.getBoundingClientRect().width,
    };
  });
  console.log(`SEEN ${name} ${JSON.stringify(seen)}`);
  const width = page.viewportSize()!.width;
  const shape = await page.evaluate(() => {
    const left = (each: Element | null | undefined) => Math.round(each?.getBoundingClientRect().left ?? -1);
    const heads = [...document.querySelectorAll(".wt-columns > span")].map(left).slice(1);
    const rows = [...document.querySelectorAll(".wt-row")];
    return {
      off: rows.filter((row) => [".wt-row-branch", ".wt-row-who", ".wt-row-unsaved"].some((each, n) => Math.abs(left(row.querySelector(each)) - heads[n]!) > 1)).length,
      chevrons: rows.filter((row) => left(row.querySelector(".chevron")) >= left(row.querySelector(".wt-row-title"))).length,
      dots: [...document.querySelectorAll(".wt-row .state-dot")].filter((dot) => getComputedStyle(dot).backgroundColor === "rgba(0, 0, 0, 0)").length,
      names: [...document.querySelectorAll<HTMLElement>(".wt-row-name")].filter((each) => each.clientWidth < 40 && each.scrollWidth > each.clientWidth + 1).length,
      broken: rows.map((row) => row.getBoundingClientRect().height).filter((each) => Math.abs(each - Math.round(each)) > 0.05).length,
      arrows: rows.filter((row) => {
        const middle = (each: Element) => { const box = each.getBoundingClientRect(); return box.top + box.height / 2; };
        const line = row.querySelector(".wt-row-words")!.getClientRects()[0]!;
        return Math.abs(middle(row.querySelector(".chevron")!) - (line.top + line.height / 2)) > 2;
      }).length,
      touching: rows.filter((row) => {
        const state = row.querySelector(".agent-state")?.getBoundingClientRect();
        const changes = row.querySelector(".wt-row-unsaved")!.getBoundingClientRect();
        return state && state.bottom > changes.top + 1 && state.top < changes.bottom - 1 && changes.left - state.right < 8;
      }).length,
      crossed: [...document.querySelectorAll(".wt-item, .wt-cleanup")].flatMap((item) => {
        const texts: { words: string; boxes: { left: number; right: number; top: number; bottom: number }[] }[] = [];
        const walker = document.createTreeWalker(item, NodeFilter.SHOW_TEXT);
        while (walker.nextNode()) {
          const range = document.createRange();
          range.selectNodeContents(walker.currentNode);
          let boxes = [...range.getClientRects()].map(({ left, right, top, bottom }) => ({ left, right, top, bottom }));
          for (let up = walker.currentNode.parentElement; up && up !== item; up = up.parentElement) {
            if (getComputedStyle(up).overflow === "visible") continue;
            const clip = up.getBoundingClientRect();
            boxes = boxes.map((box) => ({ left: Math.max(box.left, clip.left), right: Math.min(box.right, clip.right), top: Math.max(box.top, clip.top), bottom: Math.min(box.bottom, clip.bottom) }));
          }
          boxes = boxes.filter((box) => box.right - box.left > 1 && box.bottom - box.top > 1);
          const words = walker.currentNode.textContent?.trim();
          if (words && boxes.length > 0) texts.push({ words, boxes });
        }
        return texts.flatMap((one, n) => texts.slice(n + 1).filter((other) => one.boxes.some((a) => other.boxes.some((b) => Math.min(a.right, b.right) - Math.max(a.left, b.left) > 2 && Math.min(a.bottom, b.bottom) - Math.max(a.top, b.top) > 2))).map((other) => `${one.words} / ${other.words}`));
      }),
      tallest: Math.max(...rows.filter((row) => row.getAttribute("aria-expanded") === "false").map((row) => row.getBoundingClientRect().height)),
    };
  });
  expect.soft(shape.chevrons, name).toBe(0);
  expect.soft(shape.dots, name).toBe(0);
  expect.soft(shape.names, name).toBe(0);
  expect.soft(shape.broken, `${name} half pixels`).toBe(0);
  expect.soft(shape.arrows, `${name} arrows`).toBe(0);
  expect.soft(shape.touching, `${name} touching`).toBe(0);
  expect.soft(shape.tallest, name).toBeLessThanOrEqual(width === 390 ? 128 : 78);
  expect.soft(shape.crossed, `${name} crossed`).toEqual([]);
  if (width === 2560) expect.soft(shape.off, name).toBe(0);
  await shot(page, { path: info.outputPath(`${name}.png`), animations: "disabled" });
}

const sizes = [[390, 844], [800, 600], [1200, 900], [2560, 1440]] as const;
for (const language of ["ru", "en"] as const)
  for (const [width, height] of sizes)
    for (const count of [1, 5, 30])
      test(`frame ${language} ${String(width)} ${String(count)}`, async ({ page }, info) => {
        const setup = fixture(language, count);
        await open(page, setup, width, height);
        const name = `${language}-${String(width)}-n${String(count).padStart(2, "0")}`;
        await frame(page, info, name);
        if (count === 5 || (count === 30 && language === "ru")) {
          await page.setViewportSize({ width, height: count === 5 ? 1300 : width < 1000 ? 3900 : 2300 });
          await frame(page, info, `${name}-tall`);
        }
      });

for (const language of ["ru", "en"] as const)
  for (const [width] of sizes)
    test(`unfolded ${language} ${String(width)}`, async ({ page }, info) => {
      await open(page, fixture(language, 5), width, 1500);
      const at = `${language}-${String(width)}`;
      await page.locator(".wt-row").nth(4).click();
      await frame(page, info, `${at}-row-open`);
      await page.locator(".wt-row").nth(4).click();
      await page.locator(".wt-cleanup-line button").click();
      await frame(page, info, `${at}-choose`);
      await page.locator(".wt-cleanup .core-confirm > button").last().click();
      await page.locator(".wt-cleanup-history > summary").click();
      await expect(page.locator(".wt-cleanup-history li")).toHaveCount(2);
      await frame(page, info, `${at}-history`);
    });

for (const [width] of sizes)
  test(`asked ru ${String(width)}`, async ({ page }, info) => {
    await open(page, fixture("ru", 30), width, 900);
    const row = page.locator(".wt-item").nth(2);
    await row.locator(".wt-row").click();
    await row.getByRole("button", { name: /^Удалить/ }).click();
    await expect(row.locator(".wt-panel")).toContainText("Сначала завершите работу в терминале «");
    await expect(row.locator(".core-confirm")).toHaveCount(0);
    await frame(page, info, `ru-${String(width)}-delete-while-open`);
    await page.locator(".wt-cleanup-unfinished .team-link").first().click();
    const cut = page.locator(".wt-item").nth(13);
    await expect(cut.locator(".wt-row")).toHaveAttribute("aria-expanded", "true");
    await expect(cut.locator(".wt-row")).toBeInViewport({ ratio: 1 });
    await expect(cut.locator(".wt-path")).toBeInViewport({ ratio: 1 });
    await frame(page, info, `ru-${String(width)}-link-to-cut-off`);
  });

for (const width of [390, 1200]) {
  test(`pm ${String(width)}`, async ({ page }, info) => {
    const at = `ru-${String(width)}`;
    await open(page, fixture("ru", 5), width, width === 390 ? 1200 : 900);
    await frame(page, info, `${at}-five`);
    await page.setViewportSize({ width, height: width === 390 ? 1700 : 1100 });
    await page.locator(".wt-row").nth(2).click();
    await page.locator(".wt-item").nth(2).getByRole("button", { name: /^Удалить/ }).click();
    await expect(page.locator(".wt-item").nth(2)).toContainText("Сначала завершите работу в терминале «");
    await frame(page, info, `${at}-long-open`);
  });
  test(`pm top ${String(width)}`, async ({ page }, info) => {
    const at = `ru-${String(width)}`;
    const all: Kind[] = ["main", "work", "ready", "program", "dirty", "changed", "failed"];
    await open(page, fixture("ru", all.length, all), width, width === 390 ? 1400 : 1000);
    await page.locator(".wt-cleanup-line button").click();
    await page.locator(".wt-cleanup-asked li").filter({ hasText: "прервалось" }).locator("input").uncheck();
    await page.locator(".wt-cleanup .core-confirm > button").first().click();
    await expect(page.locator(".wt-cleanup")).toContainText("Не убрано: 1. Причина указана в её строке.");
    await expect(page.locator(".wt-cleanup")).toContainText("Удаление прервалось на середине:");
    await expect(page.locator(".wt-cleanup-links button")).toHaveCount(2);
    await frame(page, info, `${at}-top`);
    await page.locator(".wt-row").nth(6).click();
    await page.setViewportSize({ width, height: width === 390 ? 1700 : 1200 });
    await frame(page, info, `${at}-cut-off-open`);
    await page.locator(".wt-row").nth(6).click();
    await page.locator(".wt-row").nth(3).click();
    await page.locator(".wt-item").nth(3).getByRole("button", { name: /^Удалить/ }).click();
    await expect(page.locator(".wt-item").nth(3).locator(".core-confirm")).toContainText("В папке работает программа «code», её несохранённая работа может пропасть. Всё равно удалить?");
    await frame(page, info, `${at}-program-asked`);
  });
}

test("slow one folder never answers and the others do", async ({ page }, info) => {
  const setup = fixture("ru", 30);
  await open(page, { ...setup, answers: 40, silent: folderId(3) }, 1200, 2300);
  const said = () => page.locator(".wt-row-unsaved").evaluateAll((all) => all.filter((each) => (each.textContent ?? "").trim() !== "").length);
  const boxes = () => page.locator(".wt-row").evaluateAll((all) => all.map((each) => each.getBoundingClientRect().top));
  const before = await boxes();
  await frame(page, info, "ru-1200-slow-early");
  await expect.poll(said).toBe(29);
  expect(await boxes()).toEqual(before);
  expect(await page.evaluate(() => (window as unknown as { ADE_MOST(): number }).ADE_MOST())).toBeLessThanOrEqual(2);
  await frame(page, info, "ru-1200-slow-late");
});
