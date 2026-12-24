// ADE-663, a trial: the same checks with a page of their own for each width,
// and with one page that is resized.
import { expect, test, type Page, type TestInfo } from "@playwright/test";
import type {
  Common_Project,
  Common_TaskDetail,
  Common_Terminal,
  Common_usage_limits_result,
} from "../src/ipc/wire.generated";
import { shot } from "./support/core-build";
import {
  addControlCore,
  ago,
  ahead,
  project,
  terminals as sharedTerminals,
  type ControlSetup,
} from "./support/control-core";
import { atEachWidth } from "./support/widths";

const widths = [390, 1024, 1200, 1440] as const;

const languages = ["ru", "en"] as const;

type Language = (typeof languages)[number];

const uuid = (kind: number, n: number) =>
  `01a254bc-f780-7${String(kind).padStart(3, "0")}-8053-${String(n).padStart(12, "0")}`;

const longName = "internal-analytics-dashboard-for-the-partner-network";

const longRole = "Reviewer of the payment provider integration and refunds";

const names = {
  payments: "payments-app",
  landing: "landing",
  analytics: longName,
  bot: "bot",
  docs: "docs",
  shop: "shop",
  archive: "archive",
  notes: "notes",
  sandbox: "sandbox",
} as const;

type Name = keyof typeof names;

const keys = Object.keys(names) as Name[];

const idOf = (name: Name) => uuid(1, keys.indexOf(name) + 1);

const single: Name[] = ["landing", "bot"];

const projectOf = (name: Name): Common_Project =>
  project(
    idOf(name),
    name,
    names[name],
    single.includes(name) ? "single" : "team",
  );

type Agent = NonNullable<Common_Terminal["agent"]>;

/** A role's tab, with ids of its own by the order of making. */
function tab(
  name: Name,
  n: number,
  title: string,
  state: Agent["state"],
  fields: Partial<Common_Terminal> = {},
  client: Agent["client"] = "claude_code",
): Common_Terminal {
  const source = structuredClone(sharedTerminals[0]!);
  const at = keys.indexOf(name) * 10 + n;
  return {
    ...source,
    id: uuid(2, at),
    project_id: idOf(name),
    title,
    position: n,
    agent: {
      ...source.agent!,
      role_id: uuid(3, at),
      client,
      state,
      state_since: ago(40),
      notes: [],
      session: { ...source.agent!.session, verification: "verified" },
    },
    ...fields,
  };
}

const waits = (
  reason: NonNullable<Common_Terminal["waits"]>["reason"],
  minutes: number,
): Pick<Common_Terminal, "waits"> => ({
  waits: { id: `${reason}:1:${String(minutes)}`, reason, since: ago(minutes) },
});

function task(
  name: Name,
  holder: number,
  key: string,
  title: string,
): Common_TaskDetail {
  const at = keys.indexOf(name) * 10 + holder;
  return {
    id: uuid(4, at),
    project_id: idOf(name),
    key,
    title,
    kind: "implementation",
    state: "open",
    step: "worker",
    status: "working",
    board: {
      status: "in_progress",
      position: 1024,
      assignees: [],
      labels: [],
      sprint_id: null,
      archived_at: null,
    },
    holder: {
      holder: { kind: "role", role_id: uuid(3, at) },
      purpose: "work",
      assignment_id: uuid(5, at),
    },
    parent_id: null,
    worktree_id: null,
    branch: `task-${key.toLowerCase()}`,
    head: null,
    report_id: null,
    stacked_on: null,
    review: null,
    ci: "none",
    outcome: null,
    created_at: ago(300),
    updated_at: ago(35),
    body: title,
    words: [],
    max_review_rounds: 2,
    created_by: { kind: "owner" },
    assignments: [],
    reviews: [],
    verifications: [],
    findings: [],
    same_maker: [],
    checks: [],
    merge: null,
    close: null,
    earlier_closes: [],
  };
}

type Limits = Common_usage_limits_result;

type LimitsAccount = Limits["accounts"][number];

type Window = Extract<
  LimitsAccount["reading"],
  { windows: unknown }
>["windows"][number];

const limitWindow = (
  kind: "five_hour" | "week",
  used: number | null,
  fields: Partial<Window> = {},
): Window => ({
  name: kind,
  class: kind,
  used_percent: used,
  reached: false,
  resets_at: ahead(90),
  window_minutes: kind === "week" ? 10_080 : 300,
  ends_at: ahead(90),
  ends_by: "reset",
  state: "current",
  ...fields,
});

/** An account and the projects it serves; without windows nothing was read. */
function account(
  n: number,
  label: string,
  client: LimitsAccount["client"],
  projects: Name[],
  windows: Window[] | null,
  state: "fresh" | "stale" = "fresh",
): LimitsAccount {
  return {
    account_id: uuid(6, n),
    client,
    label,
    kind: "subscription",
    is_default: false,
    sign_in: "signed_in",
    reading: windows
      ? {
          state,
          source: client === "codex" ? "codex_app_server" : "claude_statusline",
          read_at: ago(state === "stale" ? 600 : 2),
          completeness: "complete",
          headline: null,
          windows,
        }
      : { state: "none", why: "no_reading" },
    projects: projects.map((name) => ({
      project_id: idOf(name),
      name: names[name],
      relations: ["bound"],
    })),
  };
}

const limitsOf = (accounts: LimitsAccount[]): Limits => ({
  as_of: ago(0),
  fresh_ms: 600_000,
  next_change_at: null,
  accounts,
});

const mainAccount = account(
  1,
  "Claude main",
  "claude_code",
  ["payments"],
  [limitWindow("five_hour", 72), limitWindow("week", 41)],
);

const spareAccounts = [
  account(
    2,
    "Claude night",
    "claude_code",
    ["payments", "docs"],
    [limitWindow("five_hour", 10)],
  ),
  account(
    3,
    "Codex work",
    "codex",
    ["payments", "bot"],
    [limitWindow("week", 19)],
  ),
];

const tabs = {
  payments: [
    tab("payments", 1, "lead", "running"),
    tab("payments", 2, "dev-1", "running"),
    tab("payments", 3, "dev-2", "running", waits("permission", 12)),
    tab("payments", 4, "pm", "starting"),
  ],
  landing: [tab("landing", 1, "Агент", "running", waits("question", 30))],
  analytics: [
    tab("analytics", 1, longRole, "at_limit"),
    tab("analytics", 2, "dev-1", "running"),
    tab("analytics", 3, "dev-2", "running"),
  ],
  bot: [tab("bot", 1, "Агент", "running", {}, "codex")],
  docs: [1, 2, 3].map((n) =>
    tab("docs", n, `dev-${String(n)}`, "waiting_input"),
  ),
  shop: [
    tab("shop", 1, "dev-1", "running"),
    tab("shop", 2, "dev-2", "running"),
  ],
};

type Setup = Pick<ControlSetup, "waiting" | "approvals" | "usageLimits">;

const setupOf = (
  projects: Name[],
  terminals: Common_Terminal[],
  tasks: Common_TaskDetail[] = [],
  accounts: LimitsAccount[] = [],
): Setup => ({
  approvals: [],
  waiting: {
    projects: projects.map(projectOf),
    terminals,
    proposals: [],
    questions: [],
    tasks,
    checks: {},
    permissions: {},
    failing: [],
  },
  // Copies: a case that changes its accounts leaves those of the others alone.
  usageLimits: limitsOf(structuredClone(accounts)),
});

const paymentsTask = task(
  "payments",
  1,
  "PAY-12",
  "Проверка срока карты перед списанием оплаты",
);

const nine = (): Setup =>
  setupOf(
    keys,
    structuredClone(Object.values(tabs).flat()),
    [
      paymentsTask,
      task(
        "analytics",
        2,
        "REP-31",
        "Выгрузка отчётов партнёрам по расписанию с проверкой валюты каждого магазина",
      ),
      task("shop", 1, "SHOP-7", "Корзина на телефоне"),
    ],
    [
      mainAccount,
      ...spareAccounts,
      account(4, "Claude personal", "claude_code", ["landing"], null),
      account(
        5,
        "Claude of the analytics team",
        "claude_code",
        ["analytics"],
        [
          limitWindow("five_hour", 100, { reached: true }),
          limitWindow("week", 60),
        ],
      ),
      account(
        6,
        "Claude shop",
        "claude_code",
        ["shop"],
        [limitWindow("five_hour", 36)],
      ),
      // Of a project without agents, and of none: their limits are not read.
      account(7, "Codex archive", "codex", ["archive"], null),
      account(8, "Codex spare", "codex", [], null),
    ],
  );

/** The nine projects when no agent needs the owner or stands. */
function calm(): Setup {
  const setup = nine();
  for (const terminal of setup.waiting!.terminals) {
    delete terminal.waits;
    if (terminal.agent?.state === "at_limit") terminal.agent.state = "running";
  }
  // Nor is any account at its limit.
  for (const { reading } of (setup.usageLimits as Limits).accounts)
    if ("windows" in reading)
      for (const each of reading.windows)
        if (each.reached)
          Object.assign(each, { reached: false, used_percent: 55 });
  return setup;
}

const one = (): Setup =>
  setupOf(
    ["payments"],
    structuredClone(tabs.payments),
    [paymentsTask],
    [mainAccount, ...spareAccounts],
  );

const labels = {
  ru: {
    title: "Сейчас в проектах",
    nothing: "Ничего не ждёт",
    stuck: "1 встал",
    counts: "1 встал · 3 работают",
    payments: {
      stands: "dev-2: ждёт подтверждения",
      works: "lead: PAY-12 Проверка срока карты перед списанием оплаты",
      left: /^осталось 28\s%$/,
      limit: /^payments-app: осталось 28\s%/,
      basis: ["5 ч · Claude main · ещё 2"],
    },
    landing: "Claude Code: ждёт ответа",
    analytics: `${longRole}: лимит исчерпан`,
    reached: "лимит исчерпан",
    resets: /^5 ч, сброс /,
    bot: "Codex: работает",
    idle: "3 свободны",
    docsLeft: /^осталось 90\s%$/,
    unknown: "лимит неизвестен",
    noAccounts: "нет аккаунтов",
    without: "Без агентов: 3 проекта",
    away: "Нет связи с ядром adehq. Кто чем занят, сейчас неизвестно.",
    none: "Проектов пока нет. Новый проект создаётся в разделе «Проекты».",
    projects: "Проекты",
    failed: "Не удалось получить лимиты от ядра adehq.",
    outdated: /^осталось 36\s% · устарело$/,
    outdatedReached: "лимит исчерпан · устарело",
    outdatedBasis: "5 ч · Claude of the whole shop team",
    mixed: "ещё 2, 1 неизвестен",
    noTask: "dev-1: нет задачи",
    stopped: "dev-1: остановлен",
    lost: "Codex: прерван",
  },
  en: {
    title: "Projects right now",
    nothing: "Nothing waiting",
    stuck: "1 stuck",
    counts: "1 stuck · 3 working",
    payments: {
      stands: "dev-2: waiting for approval",
      works: "lead: PAY-12 Проверка срока карты перед списанием оплаты",
      left: /^28% left$/,
      limit: /^payments-app: 28% left/,
      basis: ["5h · Claude main · 2 more"],
    },
    landing: "Claude Code: waiting for an answer",
    analytics: `${longRole}: limit reached`,
    reached: "limit reached",
    resets: /^5h, resets /,
    bot: "Codex: working",
    idle: "3 idle",
    docsLeft: /^90% left$/,
    unknown: "limit unknown",
    noAccounts: "no accounts",
    without: "No agents: 3 projects",
    away: "No connection to the adehq core. Who is doing what is unknown for now.",
    none: "No projects yet. Create one in Projects.",
    projects: "Projects",
    failed: "Could not get the limits from the adehq core.",
    outdated: /^36% left · outdated$/,
    outdatedReached: "limit reached · outdated",
    outdatedBasis: "5h · Claude of the whole shop team",
    mixed: "2 more, 1 unknown",
    noTask: "dev-1: no task",
    stopped: "dev-1: stopped",
    lost: "Codex: interrupted",
  },
};

/**
 * Around the fake core's bridge: which accounts' limits the page asked to
 * read, and an end of the connection after which the core stays away.
 */
function watchBridge() {
  type Message = { index: number; message: unknown };
  const bridge = (
    window as unknown as {
      __TAURI_INTERNALS__: {
        transformCallback(callback: (message: unknown) => void): number;
        invoke(command: string, args: unknown): Promise<unknown>;
      };
    }
  ).__TAURI_INTERNALS__;
  const { invoke, transformCallback } = bridge;
  const read: string[] = [];
  const ends = new Map<number, () => void>();
  let away = false;
  let end: (() => void) | undefined;
  bridge.transformCallback = (callback) => {
    let next = 0;
    const id = transformCallback((message) => {
      next = (message as Message).index + 1;
      callback(message);
    });
    ends.set(id, () => {
      const said = new TextEncoder().encode(
        JSON.stringify({ reason: "io", detail: "dropped by the test" }),
      );
      callback({ index: next, message: new Uint8Array([0xff, ...said]) });
    });
    return id;
  };
  bridge.invoke = async (command, args) => {
    if (command === "core_open") {
      if (away) throw new Error("the core is not reachable");
      end = ends.get((args as { channel: { id: number } }).channel.id);
    }
    if (command === "core_send") {
      const frame = JSON.parse(
        new TextDecoder().decode((args as Uint8Array).subarray(1)),
      ) as { op?: string; args?: { account_id?: string } };
      if (frame.op === "account.read_limits")
        read.push(String(frame.args?.account_id));
    }
    return invoke(command, args);
  };
  Object.assign(window, {
    ADE_SUMMARY_READ: read,
    ADE_SUMMARY_LEAVE: () => {
      away = true;
      end?.();
    },
  });
}

const leave = (page: Page) =>
  page.evaluate(() =>
    (
      window as unknown as { ADE_SUMMARY_LEAVE: () => void }
    ).ADE_SUMMARY_LEAVE(),
  );

async function open(
  page: Page,
  setup: Setup,
  width: number,
  language: Language,
) {
  await page.setViewportSize({ width, height: width === 390 ? 844 : 900 });
  await addControlCore(page, {
    available: true,
    sessions: [],
    consents: [],
    ...setup,
  });
  await page.addInitScript(watchBridge);
  await page.addInitScript(
    (value) => localStorage.setItem("ade.ui.language.v1", value),
    language,
  );
  await page.goto("/?section=overview");
  await expect(page.locator("[data-ui-ready]")).toBeVisible();
  await expect(page.locator('.waiting-page[aria-busy="true"]')).toHaveCount(0);
}

const summary = (page: Page) => page.locator(".project-summary");

const row = (page: Page, name: Name) =>
  summary(page).locator(`.project-now[data-project="${name}"]`);

const line = (page: Page, name: Name, id: string) =>
  row(page, name).locator(`[data-line="${id}"]`);

const left = (page: Page, name: Name) =>
  row(page, name).locator(".project-now-left");

const basis = (page: Page, name: Name) =>
  row(page, name).locator(".project-now-basis");

const order = (page: Page) =>
  summary(page)
    .locator(".project-now")
    .evaluateAll((rows) => rows.map((item) => item.dataset.project));

/** What is damaged in the card: a word split in two lines, or text cut off. */
const damaged = (page: Page) =>
  summary(page).evaluate((root) => {
    const found: string[] = [];
    // The names and the task's title are the only parts that may be cut.
    const mayCut =
      ".project-now-project, .project-now-agent, .project-now-title, .project-now-account";
    const box = root.getBoundingClientRect();
    const walker = document.createTreeWalker(root, NodeFilter.SHOW_TEXT);
    while (walker.nextNode()) {
      const node = walker.currentNode;
      const owner = node.parentElement!;
      if (owner.closest(`${mayCut}, .visually-hidden`)) continue;
      for (const match of (node.textContent ?? "").matchAll(/[^\s-]+/g)) {
        const range = document.createRange();
        range.setStart(node, match.index);
        range.setEnd(node, match.index + match[0].length);
        const rects = [...range.getClientRects()].filter(
          (rect) => rect.width > 0,
        );
        if (new Set(rects.map((rect) => Math.round(rect.top))).size > 1)
          found.push(`split: ${match[0]}`);
        if (rects.some((rect) => rect.right > box.right + 1))
          found.push(`outside: ${match[0]}`);
      }
    }
    for (const cell of root.querySelectorAll<HTMLElement>(
      ".project-now-line, .project-now-name, .project-now-limit",
    ))
      if (cell.scrollWidth > cell.clientWidth + 1)
        found.push(`cut: ${cell.textContent ?? ""}`);
    // A name cut to nothing but its ellipsis says nothing.
    for (const named of root.querySelectorAll<HTMLElement>(mayCut))
      if (named.clientWidth > 0 && named.clientWidth < 24)
        if (named.scrollWidth > named.clientWidth + 1)
          found.push(`no room: ${named.textContent ?? ""}`);
    return found;
  });

/** The page as the PM reads it, after the checks every state shares. */
async function frame(page: Page, info: TestInfo, name: string, width: number) {
  await page.evaluate(() => {
    // A press may have scrolled the page, and its bar would cross the frame.
    window.scrollTo(0, 0);
    return document.fonts.ready.then(() => undefined);
  });
  expect(
    await page.evaluate(() => document.documentElement.scrollWidth),
  ).toBeLessThanOrEqual(width);
  expect(await damaged(page)).toEqual([]);
  // «Ждёт вас», or the line that nothing does, stands over the projects.
  expect(
    await page.evaluate(() => {
      const top = (selector: string) =>
        document.querySelector(selector)!.getBoundingClientRect().top;
      return top(".waiting-page") < top(".project-summary");
    }),
  ).toBe(true);
  await shot(page, {
    path: info.outputPath(`ade-535-${name}.png`),
    animations: "disabled",
    fullPage: true,
  });
}

test.describe("apart", () => {
  for (const width of widths)
    for (const language of languages) {
      const text = labels[language];
      const at = `${language}-${String(width)}`;

      test(`nine projects say who stands, who works and what is left, ${at}`, async ({
        page,
      }, info) => {
        await open(page, nine(), width, language);
        await expect(summary(page).getByRole("heading")).toHaveText(text.title);
        await expect(left(page, "payments")).toHaveText(text.payments.left);
        // Who needs the owner by age, who stands, and the others by name.
        expect(await order(page)).toEqual([
          "landing",
          "payments",
          "analytics",
          "bot",
          "docs",
          "shop",
        ]);
        const stands = line(page, "payments", "stands");
        await expect(stands).toContainText(text.payments.stands);
        await expect(line(page, "payments", "works")).toContainText(
          text.payments.works,
        );
        await expect(line(page, "landing", "stands")).toHaveText(text.landing);
        await expect(line(page, "analytics", "stands")).toContainText(
          text.analytics,
        );
        await expect(line(page, "bot", "works")).toHaveText(text.bot);
        await expect(line(page, "docs", "rests")).toHaveText(text.idle);
        await expect(left(page, "landing")).toHaveText(text.unknown);
        await expect(left(page, "analytics")).toHaveText(text.reached);
        await expect(left(page, "docs")).toHaveText(text.docsLeft);
        // Two rows may say the same of their limits; the link names its project.
        await expect(line(page, "payments", "limit")).toHaveAccessibleName(
          text.payments.limit,
        );

        const wide = width !== 390;
        const counts = row(page, "payments").locator(".project-now-counts");
        const inLine = stands.locator(".project-now-count");
        if (wide) {
          await expect(counts).toHaveText(text.counts);
          await expect(inLine).toBeHidden();
          await expect(basis(page, "payments")).toHaveText(text.payments.basis);
          await expect(basis(page, "landing")).toHaveText(["Claude personal"]);
          await expect(basis(page, "analytics")).toHaveText([
            text.resets,
            "Claude of the analytics team",
          ]);
        } else {
          await expect(counts).toBeHidden();
          await expect(inLine).toContainText(text.stuck);
          await expect(basis(page, "payments").first()).toBeHidden();
        }
        const least = await summary(page)
          .locator("a:visible, button:visible")
          .evaluateAll((all) =>
            Math.min(...all.map((one) => one.getBoundingClientRect().height)),
          );
        expect(least).toBeGreaterThanOrEqual(wide ? 24 : 44);

        const fold = summary(page).getByRole("button", { name: text.without });
        await expect(fold).toHaveAttribute("aria-expanded", "false");
        const folded = (["archive", "notes", "sandbox"] as const).map((name) =>
          summary(page).locator(`[data-project="${name}"]`),
        );
        for (const project of folded) await expect(project).toBeHidden();
        await frame(page, info, `nine-${at}`, width);
        await fold.click();
        for (const project of folded) await expect(project).toBeVisible();
        await expect(summary(page).locator(".project-now-names a")).toHaveText([
          "archive",
          "notes",
          "sandbox",
        ]);
        await frame(page, info, `nine-open-${at}`, width);
      });

      test(`one project, ${at}`, async ({ page }, info) => {
        await open(page, one(), width, language);
        await expect(left(page, "payments")).toHaveText(text.payments.left);
        expect(await order(page)).toEqual(["payments"]);
        await expect(summary(page).locator(".project-now-fold")).toHaveCount(0);
        await frame(page, info, `one-${at}`, width);
      });

      test(`one line stands where nothing waits, ${at}`, async ({
        page,
      }, info) => {
        await open(page, calm(), width, language);
        const nothing = page.locator(".section-empty");
        await expect(nothing).toHaveText(text.nothing);
        await expect(left(page, "payments")).toHaveText(text.payments.left);
        expect((await nothing.boundingBox())!.height).toBeLessThan(32);
        await expect(summary(page).locator('[data-line="stands"]')).toHaveCount(
          0,
        );
        expect(await order(page)).toEqual([
          "bot",
          "docs",
          "analytics",
          "landing",
          "payments",
          "shop",
        ]);
        await frame(page, info, `nothing-waits-${at}`, width);
      });

      test(`without a connection no agent is spoken of, ${at}`, async ({
        page,
      }, info) => {
        await open(page, nine(), width, language);
        await expect(row(page, "payments")).toBeVisible();
        await leave(page);
        await expect(summary(page).locator("p")).toHaveText(text.away);
        await expect(summary(page).locator(".project-now")).toHaveCount(0);
        // Nobody can know that nothing waits.
        await expect(page.locator(".section-empty")).toHaveCount(0);
        await frame(page, info, `no-connection-${at}`, width);
      });

      test(`without projects the card leads to «Проекты», ${at}`, async ({
        page,
      }, info) => {
        await open(page, setupOf([], []), width, language);
        await expect(summary(page).locator("p")).toHaveText(text.none);
        await frame(page, info, `none-${at}`, width);
        await summary(page).getByRole("link", { name: text.projects }).click();
        // The list of projects itself, empty here; it is the address without a
        // section.
        await expect(page.locator("#projects .empty-list")).toBeVisible();
        await expect(summary(page)).toHaveCount(0);
        expect(new URL(page.url()).searchParams.get("section")).toBeNull();
      });

      test(`what is not known of the limits is said, ${at}`, async ({
        page,
      }, info) => {
        const setup = setupOf(
          ["payments", "bot", "shop", "docs", "analytics"],
          [
            tab("payments", 1, "dev-1", "running"),
            tab("payments", 2, "dev-2", "running"),
            // Its process ended with the task still in its hands.
            tab("shop", 1, "dev-1", "ended", { state: "exited" }),
            tab("shop", 2, "dev-2", "waiting_input"),
            tab("bot", 1, "Агент", "running", { state: "lost" }, "codex"),
            tab("docs", 1, "dev-1", "running"),
            tab("analytics", 1, "dev-1", "running"),
          ],
          [task("shop", 1, "SHOP-7", "Корзина на телефоне")],
          [
            mainAccount,
            ...spareAccounts.slice(0, 1),
            account(4, "Codex personal", "codex", ["payments", "bot"], null),
            account(
              5,
              "Claude of the whole shop team",
              "claude_code",
              ["shop"],
              [limitWindow("five_hour", 64)],
              "stale",
            ),
            account(
              6,
              "Claude of the analytics team",
              "claude_code",
              ["analytics"],
              [limitWindow("five_hour", 100, { reached: true })],
              "stale",
            ),
          ],
        );
        // «docs» has no account of its own here.
        const limits = setup.usageLimits as Limits;
        for (const item of limits.accounts)
          item.projects = item.projects.filter(
            (each) => each.project_id !== idOf("docs"),
          );
        await open(page, setup, width, language);
        await expect(left(page, "payments")).toHaveText(text.payments.left);
        await expect(left(page, "bot")).toHaveText(text.unknown);
        await expect(left(page, "docs")).toHaveText(text.noAccounts);
        await expect(line(page, "payments", "works")).toContainText(
          text.noTask,
        );
        await expect(line(page, "shop", "stands")).toContainText(text.stopped);
        await expect(line(page, "bot", "stands")).toHaveText(text.lost);
        // An old value never passes for the current one, on a phone either.
        await expect(left(page, "shop")).toHaveText(text.outdated);
        await expect(left(page, "analytics")).toHaveText(text.outdatedReached);
        for (const name of ["shop", "analytics"] as const)
          await expect(
            left(page, name).locator(".project-now-stale"),
          ).toBeVisible();
        if (width === 390) {
          await expect(basis(page, "shop")).toBeHidden();
        } else {
          await expect(basis(page, "payments").last()).toHaveText(text.mixed);
          await expect(basis(page, "shop")).toHaveText([text.outdatedBasis]);
        }
        await frame(page, info, `limits-${at}`, width);
      });

      test(`refused limits are unknown, and the card says why, ${at}`, async ({
        page,
      }, info) => {
        await open(page, { ...one(), usageLimits: "refused" }, width, language);
        await expect(summary(page).getByRole("status")).toHaveText(text.failed);
        await expect(left(page, "payments")).toHaveText(text.unknown);
        await expect(basis(page, "payments")).toHaveCount(0);
        await frame(page, info, `limits-refused-${at}`, width);
      });
    }
});

/** The widths of one page, in the order in which it takes them. */
const orders = {
  "one page": [[390, 1024, 1200, 1440]],
  "two pages": [[390], [1440, 1200, 1024]],
} as const;

for (const [form, pages] of Object.entries(orders))
  for (const each of pages)
    test.describe(`${form}, from ${String(each[0])}`, () => {
      for (const language of languages) {
        const text = labels[language];
        const first = each[0];
        const framed = (page: Page, info: TestInfo, name: string) =>
          atEachWidth(page, each, (width) =>
            frame(page, info, `${name}-${language}-${String(width)}`, width),
          );

        test(`nine projects say who stands, who works and what is left, ${language}`, async ({
          page,
        }, info) => {
          await open(page, nine(), first, language);
          await expect(summary(page).getByRole("heading")).toHaveText(
            text.title,
          );
          await expect(left(page, "payments")).toHaveText(text.payments.left);
          // Who needs the owner by age, who stands, and the others by name.
          expect(await order(page)).toEqual([
            "landing",
            "payments",
            "analytics",
            "bot",
            "docs",
            "shop",
          ]);
          const stands = line(page, "payments", "stands");
          await expect(stands).toContainText(text.payments.stands);
          await expect(line(page, "payments", "works")).toContainText(
            text.payments.works,
          );
          await expect(line(page, "landing", "stands")).toHaveText(
            text.landing,
          );
          await expect(line(page, "analytics", "stands")).toContainText(
            text.analytics,
          );
          await expect(line(page, "bot", "works")).toHaveText(text.bot);
          await expect(line(page, "docs", "rests")).toHaveText(text.idle);
          await expect(left(page, "landing")).toHaveText(text.unknown);
          await expect(left(page, "analytics")).toHaveText(text.reached);
          await expect(left(page, "docs")).toHaveText(text.docsLeft);
          // Two rows may say the same of their limits; the link names its project.
          await expect(line(page, "payments", "limit")).toHaveAccessibleName(
            text.payments.limit,
          );
          const counts = row(page, "payments").locator(".project-now-counts");
          const inLine = stands.locator(".project-now-count");
          const fold = summary(page).getByRole("button", {
            name: text.without,
          });
          const folded = (["archive", "notes", "sandbox"] as const).map(
            (name) => summary(page).locator(`[data-project="${name}"]`),
          );
          await atEachWidth(page, each, async (width) => {
            const at = `${language}-${String(width)}`;
            const wide = width !== 390;
            if (wide) {
              await expect(counts).toHaveText(text.counts);
              await expect(inLine).toBeHidden();
              await expect(basis(page, "payments")).toHaveText(
                text.payments.basis,
              );
              await expect(basis(page, "landing")).toHaveText([
                "Claude personal",
              ]);
              await expect(basis(page, "analytics")).toHaveText([
                text.resets,
                "Claude of the analytics team",
              ]);
            } else {
              await expect(counts).toBeHidden();
              await expect(inLine).toContainText(text.stuck);
              await expect(basis(page, "payments").first()).toBeHidden();
            }
            const least = await summary(page)
              .locator("a:visible, button:visible")
              .evaluateAll((all) =>
                Math.min(
                  ...all.map((one) => one.getBoundingClientRect().height),
                ),
              );
            expect(least).toBeGreaterThanOrEqual(wide ? 24 : 44);
            await expect(fold).toHaveAttribute("aria-expanded", "false");
            for (const project of folded) await expect(project).toBeHidden();
            await frame(page, info, `nine-${at}`, width);
          });
          await fold.click();
          await expect(
            summary(page).locator(".project-now-names a"),
          ).toHaveText(["archive", "notes", "sandbox"]);
          await atEachWidth(page, each, async (width) => {
            for (const project of folded) await expect(project).toBeVisible();
            await frame(
              page,
              info,
              `nine-open-${language}-${String(width)}`,
              width,
            );
          });
        });

        test(`one project, ${language}`, async ({ page }, info) => {
          await open(page, one(), first, language);
          await expect(left(page, "payments")).toHaveText(text.payments.left);
          expect(await order(page)).toEqual(["payments"]);
          await expect(summary(page).locator(".project-now-fold")).toHaveCount(
            0,
          );
          await framed(page, info, "one");
        });

        test(`one line stands where nothing waits, ${language}`, async ({
          page,
        }, info) => {
          await open(page, calm(), first, language);
          const nothing = page.locator(".section-empty");
          await expect(nothing).toHaveText(text.nothing);
          await expect(left(page, "payments")).toHaveText(text.payments.left);
          await expect(
            summary(page).locator('[data-line="stands"]'),
          ).toHaveCount(0);
          expect(await order(page)).toEqual([
            "bot",
            "docs",
            "analytics",
            "landing",
            "payments",
            "shop",
          ]);
          await atEachWidth(page, each, async (width) => {
            expect((await nothing.boundingBox())!.height).toBeLessThan(32);
            await frame(
              page,
              info,
              `nothing-waits-${language}-${String(width)}`,
              width,
            );
          });
        });

        test(`without a connection no agent is spoken of, ${language}`, async ({
          page,
        }, info) => {
          await open(page, nine(), first, language);
          await expect(row(page, "payments")).toBeVisible();
          await leave(page);
          await expect(summary(page).locator("p")).toHaveText(text.away);
          await expect(summary(page).locator(".project-now")).toHaveCount(0);
          await expect(page.locator(".section-empty")).toHaveCount(0);
          await framed(page, info, "no-connection");
        });

        test(`without projects the card leads to «Проекты», ${language}`, async ({
          page,
        }, info) => {
          await open(page, setupOf([], []), first, language);
          await expect(summary(page).locator("p")).toHaveText(text.none);
          await framed(page, info, "none");
          await summary(page)
            .getByRole("link", { name: text.projects })
            .click();
          await expect(page.locator("#projects .empty-list")).toBeVisible();
          await expect(summary(page)).toHaveCount(0);
          expect(new URL(page.url()).searchParams.get("section")).toBeNull();
        });

        test(`what is not known of the limits is said, ${language}`, async ({
          page,
        }, info) => {
          const setup = setupOf(
            ["payments", "bot", "shop", "docs", "analytics"],
            [
              tab("payments", 1, "dev-1", "running"),
              tab("payments", 2, "dev-2", "running"),
              // Its process ended with the task still in its hands.
              tab("shop", 1, "dev-1", "ended", { state: "exited" }),
              tab("shop", 2, "dev-2", "waiting_input"),
              tab("bot", 1, "Агент", "running", { state: "lost" }, "codex"),
              tab("docs", 1, "dev-1", "running"),
              tab("analytics", 1, "dev-1", "running"),
            ],
            [task("shop", 1, "SHOP-7", "Корзина на телефоне")],
            [
              mainAccount,
              ...spareAccounts.slice(0, 1),
              account(4, "Codex personal", "codex", ["payments", "bot"], null),
              account(
                5,
                "Claude of the whole shop team",
                "claude_code",
                ["shop"],
                [limitWindow("five_hour", 64)],
                "stale",
              ),
              account(
                6,
                "Claude of the analytics team",
                "claude_code",
                ["analytics"],
                [limitWindow("five_hour", 100, { reached: true })],
                "stale",
              ),
            ],
          );
          // «docs» has no account of its own here.
          const limits = setup.usageLimits as Limits;
          for (const item of limits.accounts)
            item.projects = item.projects.filter(
              (each) => each.project_id !== idOf("docs"),
            );
          await open(page, setup, first, language);
          await expect(left(page, "payments")).toHaveText(text.payments.left);
          await expect(left(page, "bot")).toHaveText(text.unknown);
          await expect(left(page, "docs")).toHaveText(text.noAccounts);
          await expect(line(page, "payments", "works")).toContainText(
            text.noTask,
          );
          await expect(line(page, "shop", "stands")).toContainText(
            text.stopped,
          );
          await expect(line(page, "bot", "stands")).toHaveText(text.lost);
          // An old value never passes for the current one, on a phone either.
          await expect(left(page, "shop")).toHaveText(text.outdated);
          await expect(left(page, "analytics")).toHaveText(
            text.outdatedReached,
          );
          for (const name of ["shop", "analytics"] as const)
            await expect(
              left(page, name).locator(".project-now-stale"),
            ).toBeVisible();
          await atEachWidth(page, each, async (width) => {
            if (width === 390) {
              await expect(basis(page, "shop")).toBeHidden();
            } else {
              await expect(basis(page, "payments").last()).toHaveText(
                text.mixed,
              );
              await expect(basis(page, "shop")).toHaveText([
                text.outdatedBasis,
              ]);
            }
            await frame(
              page,
              info,
              `limits-${language}-${String(width)}`,
              width,
            );
          });
        });

        test(`refused limits are unknown, and the card says why, ${language}`, async ({
          page,
        }, info) => {
          await open(
            page,
            { ...one(), usageLimits: "refused" },
            first,
            language,
          );
          await expect(summary(page).getByRole("status")).toHaveText(
            text.failed,
          );
          await expect(left(page, "payments")).toHaveText(text.unknown);
          await expect(basis(page, "payments")).toHaveCount(0);
          await framed(page, info, "limits-refused");
        });
      }
    });

const wrongAt1024 =
  "@media (width: 1024px) { .project-now-line { inline-size: 3rem !important; overflow: hidden; white-space: nowrap; } }";

test.describe("a fault at 1024 px only", () => {
  const spoil = (page: Page) => page.addStyleTag({ content: wrongAt1024 });
  for (const width of widths)
    test(`apart, ${String(width)}`, async ({ page }, info) => {
      await open(page, one(), width, "ru");
      await spoil(page);
      await frame(page, info, `fault-${String(width)}`, width);
    });
  for (const [form, pages] of Object.entries(orders))
    for (const each of pages)
      test(`${form}, from ${String(each[0])}`, async ({ page }, info) => {
        await open(page, one(), each[0], "ru");
        await spoil(page);
        await atEachWidth(page, each, (width) =>
          frame(page, info, `fault-${String(width)}`, width),
        );
      });
});
