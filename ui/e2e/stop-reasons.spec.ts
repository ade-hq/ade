// ADE-522: why the holder of a task stopped, in the words of
// docs/contracts/tasks.md 9.2: «Агенты», the role's tab, the board, the task
// and its journal. The core is the bridge of `control-core.ts`: no real core,
// client or account. crates/ade-core proves that a core writes these records.
import {
  expect,
  test,
  type Locator,
  type Page,
  type TestInfo,
} from "@playwright/test";
import type {
  Common_AdapterRole,
  Common_TaskDetail,
  Common_TaskEvent,
  Common_TaskWorkerEnded,
  Common_TaskWorkerWarning,
  Common_Terminal,
} from "../src/ipc/wire.generated";
import { expectColumns } from "./support/columns";
import { shot } from "./support/core-build";
import {
  accounts,
  addControlCore,
  ago,
  ahead,
  leadRole,
  roles,
  teamId,
  terminals,
} from "./support/control-core";
import { nothingWaits } from "./support/waiting-core";

type Language = "ru" | "en";
type Text = Record<Language, string>;
type AgentState = NonNullable<Common_Terminal["agent"]>["state"];

interface Stop {
  /** The record as the core writes it, without its time. */
  record: Partial<Common_TaskWorkerEnded> & { evidence: string };
  reason: string;
  words: Text;
  /** On the task of a review the words speak of the review. */
  review?: Text;
  /** Instead of a stop: what looks wrong about an agent that runs. */
  warning?: Common_TaskWorkerWarning;
  state?: AgentState;
  /** What the tab itself waits with. */
  waits?: Common_Terminal["waits"];
  role?: Text;
  title?: Text;
}

const stops: Stop[] = [
  {
    reason: "turn_ended",
    record: { evidence: "turn_report" },
    words: {
      ru: "ход закончен, задача не сдана",
      en: "turn ended, the task is not handed in",
    },
  },
  {
    reason: "turn_ended",
    record: { evidence: "quiet" },
    state: "running",
    words: {
      ru: "не подаёт признаков работы уже {n} мин",
      en: "no sign of work for {n} min",
    },
  },
  {
    reason: "exited",
    record: { evidence: "process_exit" },
    state: "ended",
    words: {
      ru: "агент завершился, задача не сдана",
      en: "the agent has exited, the task is not handed in",
    },
  },
  {
    reason: "exited",
    record: { evidence: "process_exit", goes_on: true },
    state: "ended",
    words: {
      ru: "агент завершился, adehq запустит его снова",
      en: "the agent has exited, adehq will start it again",
    },
  },
  {
    reason: "needs_answer",
    record: { evidence: "adapter_state" },
    state: "waiting_approval",
    words: { ru: "ждёт вашего ответа", en: "waits for your answer" },
  },
  {
    reason: "needs_approval",
    record: { evidence: "adapter_state" },
    state: "waiting_approval",
    words: { ru: "ждёт вашего разрешения", en: "waits for your permission" },
  },
  {
    reason: "at_limit",
    record: { evidence: "adapter_state", until: ahead(150) },
    state: "at_limit",
    words: {
      ru: "лимит исчерпан до {time}",
      en: "limit used up until {time}",
    },
  },
  {
    reason: "at_limit",
    record: { evidence: "adapter_state", until: ahead(150), goes_on: true },
    state: "at_limit",
    words: {
      ru: "лимит исчерпан до {time}",
      en: "limit used up until {time}",
    },
  },
  {
    reason: "at_limit",
    record: { evidence: "adapter_state" },
    state: "at_limit",
    words: { ru: "лимит исчерпан", en: "limit used up" },
  },
  {
    reason: "limit_reset",
    record: { evidence: "adapter_state" },
    words: {
      ru: "лимит сброшен, но агент не продолжил",
      en: "the limit has reset, but the agent did not go on",
    },
  },
  {
    reason: "no_account",
    record: { evidence: "adapter_state" },
    state: "at_limit",
    words: {
      ru: "лимит исчерпан, другого аккаунта нет",
      en: "limit used up, no other account",
    },
  },
  {
    reason: "no_account",
    record: { evidence: "adapter_state", until: ahead(90) },
    state: "at_limit",
    words: {
      ru: "нет свободного аккаунта до {time}",
      en: "no free account until {time}",
    },
  },
  {
    reason: "resumed_idle",
    record: { evidence: "adapter_state" },
    words: {
      ru: "сессия возобновлена, но агент не продолжил",
      en: "session resumed, but the agent did not go on",
    },
  },
  {
    reason: "start_unconfirmed",
    record: { evidence: "adapter_state" },
    state: "starting",
    words: { ru: "запуск не подтверждён", en: "start not confirmed" },
  },
  {
    reason: "signed_out",
    record: { evidence: "turn_error" },
    words: {
      ru: "нужно снова войти в аккаунт",
      en: "the account needs a new sign-in",
    },
  },
  {
    reason: "turn_failed",
    record: { evidence: "turn_error" },
    words: {
      ru: "ответ прервался из-за ошибки",
      en: "the answer broke off with an error",
    },
  },
  {
    reason: "refused",
    record: { evidence: "turn_error" },
    words: {
      ru: "модель отказалась отвечать из-за содержания запроса",
      en: "the model refused to answer because of the request's content",
    },
    role: {
      ru: "Разработчик платёжного шлюза, сверки возвратов и отчётности для бухгалтерии",
      en: "Developer of the payment gateway, refund reconciliation and accounting reports",
    },
    title: {
      ru: "Перенести расчёт комиссии платёжного шлюза в отдельную службу и согласовать порядок отключения прежнего расчёта для всех магазинов",
      en: "Move the payment gateway’s fee calculation into its own service and agree how the old calculation is switched off for every shop",
    },
  },
  {
    reason: "refused",
    record: { evidence: "turn_error" },
    words: {
      ru: "модель отказалась отвечать из-за содержания запроса",
      en: "the model refused to answer because of the request's content",
    },
    review: {
      ru: "ревью не закончено: модель отказалась отвечать из-за содержания",
      en: "review not finished: the model refused to answer because of the content",
    },
    role: { ru: "Ревьюер", en: "Reviewer" },
  },
  {
    // A core that is newer than this window.
    reason: "from_a_newer_core",
    record: { evidence: "adapter_state" },
    words: { ru: "агент остановился", en: "agent stopped working" },
  },
];
const index = (reason: string, review = false) =>
  stops.findIndex(
    (stop) => stop.reason === reason && Boolean(stop.review) === review,
  );
const silent = stops.findIndex((stop) => stop.record.evidence === "quiet");
const refused = index("refused");
const refusedReview = index("refused", true);
const unknown = index("from_a_newer_core");

const labels = {
  ru: {
    lead: "Лид",
    role: (n: number) => `Разработчик ${String(n)}`,
    title: (n: number) => `Возврат частями, этап ${String(n)}`,
    path: "Путь задачи",
    decides: "adehq не повторяет такой запрос. Что делать дальше, решает Лид.",
    journal: ["Не подаёт признаков работы уже 5 мин", "Агент остановился"],
  },
  en: {
    lead: "Lead",
    role: (n: number) => `Developer ${String(n)}`,
    title: (n: number) => `Refund in parts, step ${String(n)}`,
    path: "Task path",
    decides:
      "adehq does not repeat such a request. Lead decides what to do next.",
    journal: ["No sign of work for 5 min", "Agent stopped working"],
  },
} as const;

const id = (kind: number, n: number) =>
  `01a254bc-f780-70${String(kind)}-80${String(kind)}-5eed0522${String(n).padStart(4, "0")}`;
const tabId = (n: number) => id(12, n);
const roleId = (n: number) => id(13, n);
const key = (n: number) => `PAY-${String(n + 1)}`;
/** One moment for the whole file: the minutes between them stay the same. */
const stoppedAt = ago(7.5);
const silentSince = ago(12.6);

/**
 * The words as a pattern: the times depend on when the case runs, and what
 * stands around them is in the language of the words.
 */
function pattern(words: string, time = false): RegExp {
  const russian = /[а-я]/.test(words);
  const moment = "(?:[^·:]{1,12}, )?\\d{2}:\\d{2}";
  // «в» and "at" stand before a bare time, never before a date (ADE-549).
  const clock = "\\d{2}:\\d{2}";
  const day = russian ? "\\d{1,2}\\s[а-я]+\\.?" : "[A-Z][a-z]+\\s\\d{1,2}";
  const text = words
    .replace(/[.*+?^$()|[\]\\]/g, "\\$&")
    .replace(/(?<=\s)(в|at) \{time\}/, `(?:$1 ${clock}|${day}, ${clock})`)
    .replace("{time}", moment)
    .replace("{n}", "[1-9]\\d");
  const since = words.includes("{time}")
    ? `, ${russian ? "стоит с" : "stopped since"} `
    : " · ";
  const ends = time && !words.includes("{n}") ? `${since}${moment}` : "";
  return new RegExp(`^${text}${ends}$`);
}

function world(language: Language, list: readonly Stop[] = stops) {
  const text = labels[language];
  const setup = nothingWaits();
  const lead = roles.find((role) => role.id === leadRole)!;
  const worker = roles.find((role) => role.control?.set === "worker")!;
  const tab = terminals[0]!;
  const titleOf = (stop: Stop, n: number) =>
    stop.role?.[language] ?? text.role(n + 1);

  setup.waiting.terminals = list.map((stop, n): Common_Terminal => {
    const state = stop.state ?? "waiting_input";
    return {
      ...tab,
      id: tabId(n),
      title: titleOf(stop, n),
      title_user: titleOf(stop, n),
      position: n,
      ...(state === "ended"
        ? {
            state: "exited",
            exit: {
              status: { kind: "unix_code", code: 1 },
              reason: "exited",
              forced: false,
              at: stoppedAt,
            },
          }
        : {}),
      ...(stop.waits ? { waits: stop.waits } : {}),
      agent: {
        ...tab.agent!,
        role_id: roleId(n),
        state,
        state_since: stoppedAt,
        session: {
          ...tab.agent!.session,
          verification: "verified",
          resumable: true,
        },
      },
    };
  });

  const event = (
    task: Common_TaskDetail,
    n: number,
    kind: Common_TaskEvent["kind"],
    data: Common_TaskEvent["data"],
    at: string,
  ): Common_TaskEvent => ({
    n,
    task_id: task.id,
    project_id: teamId,
    kind,
    by: { kind: "core" },
    at,
    data,
  });
  setup.waiting.events = {};
  setup.waiting.tasks = list.map((stop, n): Common_TaskDetail => {
    const holder = { kind: "role", role_id: roleId(n) } as const;
    const purpose = stop.review ? "review" : "work";
    const assignmentId = id(15, n);
    const ended = {
      ...stop.record,
      reason: stop.reason,
      at: stoppedAt,
      ...(stop.record.evidence === "quiet" ? { since: silentSince } : {}),
    } as Common_TaskWorkerEnded;
    const { warning } = stop;
    const task: Common_TaskDetail = {
      id: id(14, n),
      project_id: teamId,
      key: key(n),
      title: stop.title?.[language] ?? text.title(n + 1),
      kind: "implementation",
      state: "open",
      step: stop.review ? "review" : "worker",
      status: warning ? "working" : "waiting",
      board: {
        status: "in_progress",
        position: 1024 * (n + 1),
        assignees: [],
        labels: [],
        sprint_id: null,
        archived_at: null,
      },
      holder: { holder, purpose, assignment_id: assignmentId },
      parent_id: null,
      worktree_id: null,
      branch: null,
      head: null,
      report_id: null,
      stacked_on: null,
      review: null,
      ci: "none",
      outcome: null,
      created_at: ago(120),
      updated_at: stoppedAt,
      body: "",
      words: [],
      max_review_rounds: 2,
      created_by: { kind: "owner" },
      assignments: [
        {
          id: assignmentId,
          task_id: id(14, n),
          parent_id: null,
          holder,
          purpose,
          attempt: 1,
          by: { kind: "role", role_id: leadRole },
          note: null,
          subject: null,
          continues: null,
          same_maker_id: null,
          state: "open",
          end: null,
          worker_ended: warning ? null : ended,
          ...(warning ? { worker_warning: warning } : {}),
          generations: [],
          started_at: ago(60),
        },
      ],
      reviews: [],
      verifications: [],
      findings: [],
      same_maker: [],
      checks: [],
      merge: null,
      close: null,
      earlier_closes: [],
    };
    const data = { assignment_id: assignmentId };
    setup.waiting.events![task.id] = [
      event(task, 1, "dispatched", data, ago(60)),
      warning
        ? event(
            task,
            2,
            "worker_warned",
            { ...data, worker_warning: warning },
            warning.at,
          )
        : event(
            task,
            2,
            "worker_ended",
            { ...data, worker_ended: ended },
            stoppedAt,
          ),
    ];
    return task;
  });

  const listed: Common_AdapterRole[] = [
    { ...lead, title: text.lead },
    ...list.map((stop, n) => ({
      ...worker,
      id: roleId(n),
      key: `dev-${String(n + 1)}`,
      title: titleOf(stop, n),
      terminal_id: tabId(n),
      state: stop.state ?? "waiting_input",
      control: { ...worker.control!, launch: null },
    })),
  ];
  return { setup, listed };
}

async function open(
  page: Page,
  language: Language,
  width: number,
  height: number,
  tab: string,
  list: readonly Stop[] = stops,
) {
  await page.setViewportSize({ width, height });
  await page.addInitScript(
    (value) => localStorage.setItem("ade.ui.language.v1", value),
    language,
  );
  const { setup, listed } = world(language, list);
  await addControlCore(page, {
    available: true,
    sessions: [],
    consents: [],
    roles: listed,
    ...setup,
  });
  await page.goto(`/?project=${teamId}&tab=${tab}`);
  await expect(page.locator("[data-ui-ready]")).toBeVisible();
}

/** No letters of a word go to the next line, and nothing is cut off. */
async function expectWholeWords(words: Locator) {
  const problems = await words.evaluateAll((elements) => {
    const found: string[] = [];
    for (const element of elements) {
      if (!element.getClientRects().length) continue;
      if (element.scrollWidth > element.clientWidth + 1 && element.clientWidth)
        found.push(`cut off: ${element.textContent ?? ""}`);
      const walker = document.createTreeWalker(element, NodeFilter.SHOW_TEXT);
      while (walker.nextNode()) {
        const node = walker.currentNode;
        for (const word of (node.textContent ?? "").matchAll(/\p{L}+/gu)) {
          const range = new Range();
          range.setStart(node, word.index);
          range.setEnd(node, word.index + word[0].length);
          if (range.getClientRects().length > 1) found.push(word[0]);
        }
      }
    }
    return found;
  });
  expect(problems).toEqual([]);
}

/** Badges and names do not stick out of the card they stand on. */
async function expectInsideCard(parts: Locator) {
  const { seen, outside } = await parts.evaluateAll((elements) => {
    const shown = elements.filter((element) => element.getClientRects().length);
    return {
      seen: shown.length,
      outside: shown
        .filter((element) => {
          const card = element.closest(".board-card, .team-card");
          if (!card) return true;
          const around = card.getBoundingClientRect();
          const own = element.getBoundingClientRect();
          return own.left < around.left - 1 || own.right > around.right + 1;
        })
        .map((element) => element.textContent ?? ""),
    };
  });
  expect(seen).toBeGreaterThan(0);
  expect(outside, "these stick out of their card").toEqual([]);
}

async function frame(page: Page, info: TestInfo, name: string) {
  expect(
    await page.evaluate(() => document.documentElement.scrollWidth),
  ).toBeLessThanOrEqual(page.viewportSize()!.width);
  await page.evaluate(() => document.fonts.ready.then(() => undefined));
  await expectColumns(page);
  await shot(page, {
    path: info.outputPath(`ade-522-${name}.png`),
    animations: "disabled",
  });
}

for (const language of ["ru", "en"] as const)
  for (const width of [390, 1024, 1440]) {
    const text = labels[language];
    const at = `${language}-${String(width)}`;
    const height = width === 390 ? 844 : 900;

    test(`«Агенты» and the board say why each agent stopped, ${at}`, async ({
      page,
    }, info) => {
      // Tall enough for every row of the table above in one frame.
      await open(page, language, width, width === 390 ? 6800 : 4200, "agents");
      for (const [n, stop] of stops.entries()) {
        const ended = page
          .locator(".roster-item", {
            has: page.locator(`[data-opener="roster:${tabId(n)}"]`),
          })
          .locator(".roster-task-ended");
        await expect(ended).toHaveText(pattern(stop.words[language], true));
        await expect(ended).toBeInViewport({ ratio: 0.9 });
      }
      await expectWholeWords(page.locator(".roster-task-ended"));
      await frame(page, info, `roster-${at}`);

      await page.goto(`/?project=${teamId}&tab=tasks`);
      for (const [n, stop] of stops.entries())
        await expect(
          page.locator(`[data-board-card="${key(n)}"] .board-chips`),
        ).toHaveText(pattern((stop.review ?? stop.words)[language]));
      await expectWholeWords(page.locator(".board-chips .team-badge"));
      await expectInsideCard(page.locator(".board-card .team-badge"));
      await frame(page, info, `board-${at}`);
    });

    test(`the task and its journal say it too, ${at}`, async ({
      page,
    }, info) => {
      await open(page, language, width, height, "tasks");
      const show = async (n: number) => {
        await page.goto(`/?project=${teamId}&tab=tasks`);
        await page
          .locator(`[data-board-card="${key(n)}"] .board-card-title`)
          .click();
        const path = page.getByRole("region", {
          name: text.path,
          exact: true,
        });
        await expect(path).toBeVisible();
        return path;
      };

      for (const n of [refusedReview, refused, silent, unknown]) {
        const stop = stops[n]!;
        const path = await show(n);
        const words = pattern((stop.review ?? stop.words)[language]);
        const line = path.locator(".task-ended");
        await expect(line.locator(".team-badge")).toHaveText(words);
        await expect(
          page
            .locator(".team-view-head .team-badge")
            .filter({ hasText: words }),
        ).toBeVisible();
        // Its minutes are the time of a silent agent.
        await expect(line.locator(".muted")).toHaveCount(n === silent ? 0 : 1);
        await expect(path.getByText(text.decides, { exact: true })).toHaveCount(
          stop.reason === "refused" ? 1 : 0,
        );
        await expectWholeWords(page.locator(".team-badge[data-wraps]"));
        await expectInsideCard(path.locator(".team-badge"));
        await expectInsideCard(
          path.locator(".stepper-label, .stepper-holder, .stepper-holder > *"),
        );
        if (n !== unknown) {
          await line.scrollIntoViewIfNeeded();
          const name =
            n === silent ? "silent" : n === refused ? "refused" : "review";
          await frame(page, info, `task-${name}-${at}`);
        }
      }

      for (const [place, n] of [silent, unknown].entries()) {
        await show(n);
        const row = page
          .locator(".board-events li")
          .filter({ hasText: text.journal[place]! });
        await expect(row).toHaveCount(1);
        await row.scrollIntoViewIfNeeded();
        await frame(
          page,
          info,
          `journal-${n === silent ? "silent" : "unknown"}-${at}`,
        );
      }
    });

    test(`the role's own tab says it under its name, ${at}`, async ({
      page,
    }, info) => {
      await open(page, language, width, height, "agents");
      for (const n of [refused, unknown]) {
        await page.goto(
          `/?project=${teamId}&tab=terminals&terminal=${tabId(n)}`,
        );
        const note = page
          .locator(".project-terminals .role-tab-header .role-tab-notice")
          .filter({ hasText: key(n) });
        await expect(note).toBeVisible();
        await expect(note).toHaveText(
          new RegExp(
            `^${key(n)} ${pattern(stops[n]!.words[language], true).source.slice(1)}`,
          ),
        );
        await expectWholeWords(note);
        // On a phone it stands below the list of the tabs.
        await note.scrollIntoViewIfNeeded();
        await expect(note).toBeInViewport({ ratio: 0.9 });
        await frame(
          page,
          info,
          `tab-${n === refused ? "refused" : "unknown"}-${at}`,
        );
      }
    });
  }

// ADE-615: red only where somebody must act, and one colour for one stop in
// every place that says it.
type Theme = "dark" | "light";
type Tone = "warn" | "danger";

/** The stops after which nobody has to do anything yet, by their words. */
const nobodyActs = [
  "не подаёт признаков работы уже {n} мин",
  "агент завершился, adehq запустит его снова",
  // Twice: with goes_on and without it.
  "лимит исчерпан до {time}",
  "лимит исчерпан до {time}",
];
const toneOf = (n: number): Tone =>
  nobodyActs.includes(stops[n]!.words.ru) ? "warn" : "danger";
const goesOn = stops.findIndex(
  (stop) => stop.reason === "exited" && stop.record.goes_on,
);
const exited = index("exited");
/** When the holder stopped before, and went on. */
const earlier = ago(40);

/** The project of `world`, with only the stops at `picks`, in `theme`. */
async function openTones(
  page: Page,
  theme: Theme,
  { width, height, tab }: { width: number; height: number; tab: string },
  picks: readonly number[] = stops.map((_, n) => n),
) {
  await page.setViewportSize({ width, height });
  await page.addInitScript((value) => {
    localStorage.setItem("ade.ui.language.v1", "ru");
    localStorage.setItem("ade.ui.theme.v1", value);
  }, theme);
  const { setup, listed } = world("ru");
  const kept = <T>(_: T, n: number) => picks.includes(n);
  setup.waiting.terminals = setup.waiting.terminals.filter(kept);
  setup.waiting.tasks = setup.waiting.tasks.filter(kept);
  for (const [task, events] of Object.entries(setup.waiting.events ?? {})) {
    const [dispatched, last] = events as [Common_TaskEvent, Common_TaskEvent];
    setup.waiting.events![task] = [
      dispatched,
      {
        ...last,
        at: earlier,
        data: {
          ...last.data,
          worker_ended: {
            reason: "signed_out",
            evidence: "turn_error",
            at: earlier,
          },
        },
      },
      { ...last, n: 3 },
    ];
  }
  await addControlCore(page, {
    available: true,
    sessions: [],
    consents: [],
    roles: listed.filter((role, n) => n === 0 || kept(role, n - 1)),
    ...setup,
  });
  await page.goto(`/?project=${teamId}&tab=${tab}`);
  await expect(page.locator("[data-ui-ready]")).toBeVisible();
  await expect(page.locator("html")).toHaveAttribute("data-theme", theme);
}

/** The tone each element's words are drawn in, or their colour without one. */
function tonesSeen(words: Locator) {
  return words.evaluateAll((elements) => {
    const probe = document.body.appendChild(document.createElement("i"));
    const drawn = (value: string) => {
      probe.style.color = value;
      return getComputedStyle(probe).color;
    };
    const tones = new Map([
      [drawn("var(--warn)"), "warn"],
      [drawn("var(--danger)"), "danger"],
    ]);
    probe.remove();
    return elements.map((element) => {
      const { color } = getComputedStyle(element);
      return tones.get(color) ?? color;
    });
  });
}

const rosterLine = (page: Page, n: number) =>
  page
    .locator(".roster-item", {
      has: page.locator(`[data-opener="roster:${tabId(n)}"]`),
    })
    .locator(".roster-task-ended");
const boardBadge = (page: Page, n: number) =>
  page.locator(`[data-board-card="${key(n)}"] .board-chips .team-badge`);

for (const theme of ["dark", "light"] as const) {
  test(`only a stop that needs somebody is red in «Агенты» and on the board, ${theme}`, async ({
    page,
  }) => {
    expect(stops.filter((_, n) => toneOf(n) === "warn")).toHaveLength(
      nobodyActs.length,
    );
    const size = { width: 1440, height: 4200 };
    await openTones(page, theme, { ...size, tab: "agents" });
    for (const n of stops.keys())
      await expect
        .poll(() => tonesSeen(rosterLine(page, n)), stops[n]!.words.ru)
        .toEqual([toneOf(n)]);
    await page.goto(`/?project=${teamId}&tab=tasks`);
    for (const n of stops.keys())
      await expect
        .poll(() => tonesSeen(boardBadge(page, n)), stops[n]!.words.ru)
        .toEqual([toneOf(n)]);
  });

  for (const width of [390, 1440]) {
    const at = `${theme}-ru-${String(width)}`;
    const height = width === 390 ? 844 : 900;

    test(`one stop has one colour in every place, ${at}`, async ({
      page,
    }, info) => {
      const picks = [goesOn, exited, index("needs_approval")];
      const capture = (name: string) => frame(page, info, `615-${name}-${at}`);
      await openTones(page, theme, { width, height, tab: "agents" }, picks);
      for (const n of picks)
        await expect
          .poll(() => tonesSeen(rosterLine(page, n)))
          .toEqual([toneOf(n)]);
      await rosterLine(page, goesOn).scrollIntoViewIfNeeded();
      await capture("roster");

      await page.goto(`/?project=${teamId}&tab=tasks`);
      for (const n of picks)
        await expect
          .poll(() => tonesSeen(boardBadge(page, n)))
          .toEqual([toneOf(n)]);
      await boardBadge(page, exited).scrollIntoViewIfNeeded();
      await capture("board");

      for (const n of [goesOn, exited]) {
        const name = n === goesOn ? "goes-on" : "needs-somebody";
        const words = pattern(stops[n]!.words.ru);
        await page.goto(`/?project=${teamId}&tab=tasks`);
        await page
          .locator(`[data-board-card="${key(n)}"] .board-card-title`)
          .click();
        const said = page
          .locator(".team-view-head .team-badge, .task-ended .team-badge")
          .filter({ hasText: words });
        await expect(said).toHaveCount(2);
        expect(await tonesSeen(said)).toEqual([toneOf(n), toneOf(n)]);
        await page.locator(".team-view-head").scrollIntoViewIfNeeded();
        await capture(`task-${name}`);

        const rows = page.locator(".board-events li p");
        const last = rows.filter({
          hasText: new RegExp(`^${stops[n]!.words.ru}$`, "i"),
        });
        await expect(last).toHaveCount(1);
        expect(await tonesSeen(last)).toEqual([toneOf(n)]);
        // Nobody has to act on the stop that is over.
        const over = rows.filter({ hasText: "Нужно снова войти в аккаунт" });
        await expect(over).toHaveCount(1);
        expect((await tonesSeen(over))[0]).toMatch(/^rgb/);
        await last.scrollIntoViewIfNeeded();
        await capture(`journal-${name}`);

        await page.goto(
          `/?project=${teamId}&tab=terminals&terminal=${tabId(n)}`,
        );
        const note = page
          .locator(".project-terminals .role-tab-header .role-tab-notice")
          .filter({ hasText: key(n) })
          .locator(".stop-words");
        await expect(note).toBeVisible();
        expect(await tonesSeen(note)).toEqual([toneOf(n)]);
      }
    });
  }
}

// ADE-603, ADE-617: the stops that adehq makes itself, and what follows a stop
// without a free account.
const ownStops: Stop[] = [
  {
    reason: "gate_stop",
    record: { evidence: "adapter_state", gate: "ceiling" },
    state: "ended",
    words: {
      ru: "достигнут потолок подписки",
      en: "subscription ceiling reached",
    },
  },
  {
    reason: "gate_stop",
    record: {
      evidence: "adapter_state",
      gate: "overflow_maximum",
      until: ahead(150),
    },
    state: "ended",
    words: {
      ru: "превышен порог резервного аккаунта, сброс в {time}",
      en: "overflow account over its maximum, resets at {time}",
    },
  },
  {
    reason: "gate_stop",
    record: {
      evidence: "adapter_state",
      gate: "project_share",
      until: ahead(5 * 24 * 60),
      goes_on: true,
    },
    state: "ended",
    words: {
      ru: "проект исчерпал свой предел на аккаунте, продолжит сам после {time}",
      en: "the project used up its limit on the account, goes on by itself after {time}",
    },
  },
  {
    reason: "account_removed",
    record: { evidence: "adapter_state" },
    state: "ended",
    words: {
      ru: "аккаунт убран из плана проекта",
      en: "its account was taken out of the project's plan",
    },
  },
  {
    reason: "no_account",
    record: { evidence: "adapter_state", until: ahead(90), goes_on: true },
    state: "ended",
    words: {
      ru: "нет свободного аккаунта, adehq попробует снова после {time}",
      en: "no free account, adehq will try again after {time}",
    },
  },
  {
    reason: "no_account",
    record: { evidence: "adapter_state", wait_over: true },
    state: "ended",
    words: {
      ru: "пауза закончилась, запустите агента снова",
      en: "the wait is over, start the agent again",
    },
  },
];

for (const [language, width] of [
  ["ru", 390],
  ["ru", 1024],
  ["ru", 1200],
  ["ru", 1440],
  ["en", 390],
] as const) {
  const at = `${language}-${String(width)}`;

  test(`a stop that adehq made says why and what follows, ${at}`, async ({
    page,
  }, info) => {
    const height = width === 390 ? 2600 : 1500;
    await open(page, language, width, height, "agents", ownStops);
    for (const [n, stop] of ownStops.entries()) {
      const line = rosterLine(page, n);
      await expect(line).toHaveText(pattern(stop.words[language], true));
      await expect(line).toBeInViewport({ ratio: 0.9 });
      await expect
        .poll(() => tonesSeen(line), stop.words.ru)
        .toEqual([stop.record.goes_on ? "warn" : "danger"]);
    }
    await expectWholeWords(page.locator(".roster-task-ended"));
    await frame(page, info, `603-roster-${at}`);

    await page.goto(`/?project=${teamId}&tab=tasks`);
    for (const [n, stop] of ownStops.entries())
      await expect(
        page.locator(`[data-board-card="${key(n)}"] .board-chips`),
      ).toHaveText(pattern(stop.words[language]));
    await expectWholeWords(page.locator(".board-chips .team-badge"));
    await expectInsideCard(page.locator(".board-card .team-badge"));
    await frame(page, info, `603-board-${at}`);
  });
}

// ADE-524: an agent that runs but looks wrong. Nothing was stopped, so nobody
// has to act yet and every one of them is amber.
const warningOf = (
  warning: Omit<Common_TaskWorkerWarning, "at">,
  words: Text,
): Stop => ({
  reason: warning.kind,
  record: { evidence: "adapter_state" },
  state: "running",
  warning: { ...warning, at: ago(4.5) },
  words,
});
const warnings: Stop[] = [
  warningOf(
    { kind: "silent", since: ago(34.6) },
    {
      ru: "не подаёт признаков работы уже {n} мин",
      en: "no sign of work for {n} min",
    },
  ),
  warningOf(
    { kind: "silent", since: ago(34.6), command_since: ago(52.6) },
    {
      ru: "одна команда идёт уже {n} мин",
      en: "one command has been running for {n} min",
    },
  ),
  warningOf(
    { kind: "repeating", since: ago(9), count: 20 },
    {
      ru: "повторяет одно и то же действие",
      en: "keeps repeating the same action",
    },
  ),
  warningOf(
    { kind: "refusals", since: ago(6), count: 3 },
    {
      ru: "снова просит то, что ему не разрешено",
      en: "keeps asking for what it is not allowed to do",
    },
  ),
];
const longCommand = 1;
const journalOfCommand = {
  ru: "Одна команда идёт уже 48 мин",
  en: "One command has been running for 48 min",
};

for (const [language, width] of [
  ["ru", 390],
  ["ru", 1024],
  ["ru", 1200],
  ["ru", 1440],
  ["en", 390],
] as const) {
  const at = `${language}-${String(width)}`;

  test(`an agent that runs but looks wrong is named in amber, ${at}`, async ({
    page,
  }, info) => {
    // Tall enough for the four lines in one frame.
    await open(page, language, width, 1500, "agents", warnings);
    for (const [n, stop] of warnings.entries()) {
      const line = rosterLine(page, n);
      await expect(line).toHaveText(pattern(stop.words[language]));
      await expect(line).toBeInViewport({ ratio: 0.9 });
      await expect.poll(() => tonesSeen(line), stop.words.ru).toEqual(["warn"]);
    }
    await expectWholeWords(page.locator(".roster-task-ended"));
    await frame(page, info, `524-roster-${at}`);

    await page.goto(`/?project=${teamId}&tab=tasks`);
    for (const [n, stop] of warnings.entries()) {
      const badge = boardBadge(page, n);
      await expect(badge).toHaveText(pattern(stop.words[language]));
      await expect
        .poll(() => tonesSeen(badge), stop.words.ru)
        .toEqual(["warn"]);
    }
    await expectWholeWords(page.locator(".board-chips .team-badge"));
    await expectInsideCard(page.locator(".board-card .team-badge"));
    await frame(page, info, `524-board-${at}`);

    await page
      .locator(`[data-board-card="${key(longCommand)}"] .board-card-title`)
      .click();
    const row = page
      .locator(".board-events li p")
      .filter({ hasText: journalOfCommand[language] });
    await expect(row).toHaveCount(1);
    expect(await tonesSeen(row)).toEqual(["warn"]);
    await row.scrollIntoViewIfNeeded();
    await frame(page, info, `524-journal-${at}`);

    await page.goto(
      `/?project=${teamId}&tab=terminals&terminal=${tabId(longCommand)}`,
    );
    const note = page
      .locator(".project-terminals .role-tab-header .role-tab-notice")
      .filter({ hasText: key(longCommand) });
    const said = pattern(warnings[longCommand]!.words[language]);
    await expect(note.locator(".stop-words")).toHaveText(said);
    await expectWholeWords(note);
    await note.scrollIntoViewIfNeeded();
    await expect(note).toBeInViewport({ ratio: 0.9 });
    await frame(page, info, `524-tab-${at}`);
  });
}

test("a reset has «в» before a time and none before a date", () => {
  for (const [words, right, wrong] of [
    [
      "порог превышен, сброс в {time}",
      ["сброс в 08:40", "сброс 24 дек., 08:40", "сброс 9\u00a0мая, 08:40"],
      ["сброс в 24 дек., 08:40", "сброс 08:40"],
    ],
    [
      "over its maximum, resets at {time}",
      ["resets at 08:40", "resets Dec 24, 08:40", "resets May\u00a09, 08:40"],
      ["resets at Dec 24, 08:40", "resets 08:40"],
    ],
  ] as const) {
    const said = (reset: string) =>
      pattern(words).test(words.replace(/(сброс|resets) .*$/, reset));
    expect(right.map(said)).toEqual([true, true, true]);
    expect(wrong.map(said)).toEqual([false, false]);
  }
});

/** Days whose number and month stand on two lines. */
const brokenDays = (line: Locator) =>
  line.evaluate((element) => {
    const broken: string[] = [];
    let days = 0;
    const walker = document.createTreeWalker(element, NodeFilter.SHOW_TEXT);
    while (walker.nextNode()) {
      const node = walker.currentNode;
      const text = node.textContent ?? "";
      for (const day of text.matchAll(
        /\d{1,2}\s\p{L}+|\p{L}+\s\d{1,2}(?=,)/gu,
      )) {
        days += 1;
        const range = document.createRange();
        range.setStart(node, day.index);
        range.setEnd(node, day.index + day[0].length);
        const tops = [...range.getClientRects()].map(({ top }) =>
          Math.round(top),
        );
        if (new Set(tops).size > 1) broken.push(day[0]);
      }
    }
    return { days, broken };
  });

for (const [language, width] of [
  ["ru", 390],
  ["ru", 1440],
  ["en", 390],
] as const)
  test(`a stop behind a reset says since when it stands, ${language}-${String(width)}`, async ({
    page,
  }, info) => {
    // Read three days later, so that both times have their day.
    await page.clock.setFixedTime(new Date(Date.now() + 3 * 24 * 60 * 60_000));
    const height = width === 390 ? 2600 : 1500;
    await open(page, language, width, height, "agents", ownStops);
    const since = language === "ru" ? ", стоит с " : ", stopped since ";
    for (const [n, stop] of ownStops.entries()) {
      const line = rosterLine(page, n);
      await expect(line).toHaveText(pattern(stop.words[language], true));
      const twoTimes = stop.words[language].includes("{time}");
      expect((await line.innerText()).includes(since)).toBe(twoTimes);
      expect(await brokenDays(line)).toEqual({
        days: twoTimes ? 2 : 1,
        broken: [],
      });
    }
    await expectWholeWords(page.locator(".roster-task-ended"));
    await frame(page, info, `549-roster-${language}-${String(width)}`);

    // The tab of a stop with two times has the same line.
    await page.goto(`/?project=${teamId}&tab=terminals&terminal=${tabId(1)}`);
    const note = page
      .locator(".project-terminals .role-tab-header .role-tab-notice")
      .filter({ hasText: key(1) })
      .locator(".stop-words");
    await expect(note).toHaveText(pattern(ownStops[1]!.words[language], true));
    expect(await brokenDays(note)).toEqual({ days: 2, broken: [] });
    await frame(page, info, `549-tab-${language}-${String(width)}`);
  });

// ADE-742: a usage limit before its reset and after it. Nothing promises that
// the agent goes on, and after the reset the line is red.
const atLimits: Stop[] = [
  {
    reason: "at_limit",
    record: { evidence: "adapter_state", until: ahead(150), goes_on: true },
    state: "at_limit",
    words: {
      ru: "лимит исчерпан до {time}",
      en: "limit used up until {time}",
    },
  },
  {
    reason: "at_limit",
    record: { evidence: "adapter_state", until: ago(200), wait_over: true },
    state: "at_limit",
    words: {
      ru: "ожидался сброс лимита ({time}), агент не продолжил",
      en: "the limit was due to reset ({time}), the agent did not go on",
    },
  },
  {
    // Four days ago, so its time has a date and a comma. The agent is down.
    reason: "at_limit",
    record: {
      evidence: "process_exit",
      until: ago(4 * 24 * 60),
      goes_on: true,
      wait_over: true,
    },
    state: "ended",
    words: {
      ru: "ожидался сброс лимита ({time}), агент не продолжил",
      en: "the limit was due to reset ({time}), the agent did not go on",
    },
  },
  {
    reason: "limit_reset",
    record: { evidence: "process_exit" },
    state: "ended",
    words: {
      ru: "лимит сброшен, но агент не продолжил",
      en: "the limit has reset, but the agent did not go on",
    },
  },
  {
    // adehq started it again after the limit, and it stands.
    reason: "resumed_idle",
    record: { evidence: "adapter_state", wait: "resumed_idle:2" },
    waits: { id: "resumed_idle:2", reason: "resumed_idle", since: stoppedAt },
    words: {
      ru: "сессия возобновлена, но агент не продолжил",
      en: "session resumed, but the agent did not go on",
    },
  },
];

for (const language of ["ru", "en"] as const)
  for (const width of [390, 1440]) {
    const at = `${language}-${String(width)}`;

    test(
      `a limit is amber until its reset and red after it, ${at}`,
      {
        tag: "@webkit",
        annotation: [
          {
            type: "why-widths",
            description: "the longest of these words, whole on a phone; frames",
          },
          {
            type: "why-languages",
            description:
              "each has its own words with a date in brackets; frames",
          },
        ],
      },
      async ({ page }, info) => {
        const height = width === 390 ? 2400 : 1500;
        await open(page, language, width, height, "agents", atLimits);
        for (const [n, stop] of atLimits.entries()) {
          const line = rosterLine(page, n);
          await expect(line).toHaveText(pattern(stop.words[language], true));
          await expect(line).toBeInViewport({ ratio: 0.9 });
          await expect
            .poll(() => tonesSeen(line), stop.words.ru)
            .toEqual([n === 0 ? "warn" : "danger"]);
        }
        const agents = page.locator(".roster-item");
        await expect(
          agents.filter({ hasText: /продолжит сам|goes on by itself/ }),
        ).toHaveCount(0);
        // Not one of them is free, and only a proof says that a limit has reset.
        const agent = (n: number) =>
          agents.filter({
            has: page.locator(`[data-opener="roster:${tabId(n)}"]`),
          });
        for (const n of atLimits.keys())
          await expect(agent(n)).not.toContainText(/Свободен|\bIdle\b/);
        await expect(agent(1)).not.toContainText(/Лимит сброшен|Limit reset/);
        const resumed =
          language === "ru"
            ? "Сессия возобновлена, напишите агенту"
            : "Session resumed, write to the agent";
        await expect(agent(4)).toContainText(resumed);
        await expectWholeWords(page.locator(".roster-task-ended"));
        await frame(page, info, `742-roster-${at}`);

        await page.goto(`/?project=${teamId}&tab=tasks`);
        for (const [n, stop] of atLimits.entries()) {
          const badge = boardBadge(page, n);
          await expect(badge).toHaveText(pattern(stop.words[language]));
          await expect
            .poll(() => tonesSeen(badge), stop.words.ru)
            .toEqual([n === 0 ? "warn" : "danger"]);
        }
        await expectWholeWords(page.locator(".board-chips .team-badge"));
        await expectInsideCard(page.locator(".board-card .team-badge"));
        await frame(page, info, `742-board-${at}`);

        for (const [n, name] of [
          [1, "runs"],
          [2, "down"],
          [4, "resumed"],
        ] as const) {
          await page.goto(
            `/?project=${teamId}&tab=terminals&terminal=${tabId(n)}`,
          );
          const header = page.locator(".project-terminals .role-tab-header");
          const note = header
            .locator(".role-tab-notice")
            .filter({ hasText: key(n) });
          if (atLimits[n]!.waits) {
            // The tab's own wait says it, so the line of the task is not there.
            const state = header.locator(".role-tab-state");
            await expect(state).toHaveText(resumed);
            await expect.poll(() => tonesSeen(state)).toEqual(["warn"]);
            await expect(header.locator(".stop-words")).toHaveCount(0);
          } else {
            await expect(note.locator(".stop-words")).toHaveText(
              pattern(atLimits[n]!.words[language], true),
            );
            expect(await tonesSeen(note.locator(".stop-words"))).toEqual([
              "danger",
            ]);
            await expectWholeWords(note);
            await note.scrollIntoViewIfNeeded();
          }
          // The tab of an agent that is down offers its start; a running one's does not.
          await expect(
            page.locator(".project-terminals").getByRole("button", {
              name: language === "ru" ? "Запустить" : "Start",
              exact: true,
            }),
          ).toHaveCount(n === 2 ? 1 : 0);
          await frame(page, info, `742-tab-${name}-${at}`);
        }
      },
    );
  }

// ADE-754: the person stopped the agent themselves, so nothing asks them to act.
const byPerson: Stop[] = [
  {
    reason: "stopped_by_person",
    record: { evidence: "process_exit" },
    state: "ended",
    words: { ru: "остановлен вами", en: "stopped by you" },
  },
  {
    reason: "stopped_by_person",
    record: { evidence: "process_exit", at_limit: true },
    state: "ended",
    words: {
      ru: "остановлен вами, лимит был исчерпан",
      en: "stopped by you, the limit was used up",
    },
  },
];

test(
  "an agent that the person stopped says so in every place",
  { tag: "@chromium" },
  async ({ page }, info) => {
    await open(page, "ru", 390, 844, "agents", byPerson);
    for (const [n, stop] of byPerson.entries())
      await expect(rosterLine(page, n)).toHaveText(
        pattern(stop.words.ru, true),
      );
    await expectWholeWords(page.locator(".roster-task-ended"));
    await frame(page, info, "754-roster");

    await page.goto(`/?project=${teamId}&tab=tasks`);
    for (const [n, stop] of byPerson.entries())
      await expect(boardBadge(page, n)).toHaveText(pattern(stop.words.ru));
    await expectWholeWords(page.locator(".board-chips .team-badge"));
    await expectInsideCard(page.locator(".board-card .team-badge"));
    await frame(page, info, "754-board");

    await page.goto(`/?project=${teamId}&tab=terminals&terminal=${tabId(1)}`);
    const note = page
      .locator(".project-terminals .role-tab-header .role-tab-notice")
      .filter({ hasText: key(1) });
    await expect(note.locator(".stop-words")).toHaveText(
      pattern(byPerson[1]!.words.ru, true),
    );
    await expectWholeWords(note);
    await note.scrollIntoViewIfNeeded();
    await frame(page, info, "754-tab");
  },
);

test(
  "the person's own stop is amber in every place",
  { tag: "@webkit" },
  async ({ page }) => {
    await open(page, "en", 1440, 900, "agents", byPerson);
    for (const n of byPerson.keys())
      await expect.poll(() => tonesSeen(rosterLine(page, n))).toEqual(["warn"]);
    await page.goto(`/?project=${teamId}&tab=tasks`);
    for (const n of byPerson.keys())
      await expect.poll(() => tonesSeen(boardBadge(page, n))).toEqual(["warn"]);
    await page.goto(`/?project=${teamId}&tab=terminals&terminal=${tabId(0)}`);
    const words = page.locator(
      ".project-terminals .role-tab-header .role-tab-notice .stop-words",
    );
    await expect.poll(() => tonesSeen(words)).toEqual(["warn"]);
  },
);

// ADE-742: an agent without a task, as a person's own one. It stopped at its
// limit and was brought up again after the reset, so only its state can say that
// it stands. The client has reported that nobody types there, which is what makes
// an agent free. resumed.rs in ade-core proves that the core keeps such an agent
// at its limit; the third one is an agent that adehq itself brought up.
const withoutTask: {
  name: string;
  state: AgentState;
  reason: NonNullable<Common_Terminal["waits"]>["reason"];
  /** In the agents list and on the tab. */
  label: Text;
  card: Text;
}[] = [
  {
    name: "limit",
    state: "at_limit",
    reason: "limit",
    label: { ru: "Лимит исчерпан", en: "Limit reached" },
    card: { ru: "лимит исчерпан", en: "limit reached" },
  },
  {
    name: "reset",
    state: "at_limit",
    reason: "limit_reset",
    label: { ru: "Лимит сброшен", en: "Limit reset" },
    card: {
      ru: "лимит сброшен, нужно сообщение",
      en: "limit reset, needs a message",
    },
  },
  {
    name: "resumed",
    state: "waiting_input",
    reason: "resumed_idle",
    label: {
      ru: "Сессия возобновлена, напишите агенту",
      en: "Session resumed, write to the agent",
    },
    card: {
      ru: "сессия возобновлена, нужно сообщение",
      en: "session resumed, needs a message",
    },
  },
];

for (const language of ["ru", "en"] as const)
  for (const width of [390, 1440]) {
    const at = `${language}-${String(width)}`;

    test(
      `an agent without a task that stands after its limit is free nowhere, ${at}`,
      {
        tag: "@chromium",
        annotation: [
          {
            type: "why-widths",
            description: "a phone shows the project's card alone; frames",
          },
          {
            type: "why-languages",
            description: "each has its own words for a free agent; frames",
          },
        ],
      },
      async ({ page }, info) => {
        const free = /свобод|\bidle\b|\bfree\b/i;
        await page.setViewportSize({ width, height: 1000 });
        await page.addInitScript(
          (value) => localStorage.setItem("ade.ui.language.v1", value),
          language,
        );
        for (const { name, state, reason, label, card } of withoutTask) {
          const { setup, listed } = world(language, [
            {
              reason: "at_limit",
              record: { evidence: "adapter_state" },
              words: label,
              state,
              waits: { id: `${reason}:1`, reason, since: stoppedAt },
            },
          ]);
          setup.waiting.terminals = setup.waiting.terminals.map((tab) => ({
            ...tab,
            agent: { ...tab.agent!, idle_confirmed_at: stoppedAt },
          }));
          setup.waiting.tasks = [];
          setup.waiting.events = {};
          await addControlCore(page, {
            available: true,
            sessions: [],
            consents: [],
            roles: listed,
            ...setup,
          });

          await page.goto(`/?project=${teamId}&tab=agents`);
          const agent = page.locator(".roster-item", {
            has: page.locator(`[data-opener="roster:${tabId(0)}"]`),
          });
          const inList = agent.locator(".agent-state");
          await expect(inList).toHaveText(label[language]);
          await expect.poll(() => tonesSeen(inList)).toEqual(["warn"]);
          await expect(agent.locator(".roster-task-ended")).toHaveCount(0);
          expect(await agent.innerText()).not.toMatch(free);
          await frame(page, info, `742-alone-${name}-roster-${at}`);

          await page.goto(
            `/?project=${teamId}&tab=terminals&terminal=${tabId(0)}`,
          );
          const header = page.locator(".project-terminals .role-tab-header");
          const onTab = header.locator(".role-tab-state");
          await expect(onTab).toHaveText(label[language]);
          await expect.poll(() => tonesSeen(onTab)).toEqual(["warn"]);
          expect(await header.innerText()).not.toMatch(free);
          await frame(page, info, `742-alone-${name}-tab-${at}`);

          await page.goto("/");
          const item = page.locator(
            `#projects .project-item[data-project-id="${teamId}"]`,
          );
          await expect(item.locator(".project-item-state")).toContainText(
            card[language],
          );
          expect(await item.innerText()).not.toMatch(free);
          await frame(page, info, `742-alone-${name}-card-${at}`);
        }
      },
    );
  }

// ADE-835 where it meets ADE-851: the longest words a project's card says.
for (const [width, height] of [
  [390, 844],
  [1440, 900],
] as const)
  test(
    `the card keeps the branch above the words of a failed try, ${String(width)}`,
    {
      annotation: [
        {
          type: "why-widths",
          description: "a phone shows the list alone, a desktop a narrow rail",
        },
        {
          type: "why-engines",
          description:
            "each engine wraps the card's lines itself, WebKit is the window's",
        },
      ],
    },
    async ({ page }, info) => {
      const branch = "payments/f-412-card-form";
      const words = "попытка после сброса лимита не удалась, запустите агента";
      await page.setViewportSize({ width, height });
      await page.addInitScript(() =>
        localStorage.setItem("ade.ui.language.v1", "ru"),
      );
      const { setup, listed } = world("ru", [
        {
          reason: "gate_stop",
          record: {
            evidence: "adapter_state",
            gate: "five_hour_share",
            try_failed: true,
          },
          state: "ended",
          waits: {
            id: "try_failed:1",
            reason: "try_failed",
            since: stoppedAt,
          },
          words: { ru: words, en: words },
        },
      ]);
      // The fake core's main folder is on the project's default branch.
      setup.waiting.projects = setup.waiting.projects!.map((project) =>
        project.id === teamId
          ? { ...project, default_branch: branch }
          : project,
      );
      await addControlCore(page, {
        available: true,
        sessions: [],
        consents: [],
        roles: listed,
        ...setup,
      });
      await page.goto("/");
      const card = page.locator(
        `#projects .project-item[data-project-id="${teamId}"]`,
      );
      await expect(card.locator(".project-item-state")).toContainText(
        "попытка не удалась, запустите агента",
      );
      await expect(card.locator(".project-item-branch")).toHaveText(branch);
      // Both rows are on screen, and neither is cut or breaks a word.
      await expect(card.locator(".project-item-branch")).toBeVisible();
      await expect(card.locator(".project-item-state")).toBeVisible();
      await expectWholeWords(
        card.locator(".project-item-branch, .project-item-state"),
      );
      // `toHaveText` also reads words that the card does not draw.
      await expect
        .poll(() =>
          card.evaluate((item) => {
            const name = item.querySelector(".project-item-branch")!;
            const said = item.querySelector(".project-item-state")!;
            const line = name.closest(".project-item-line")!;
            const end = line.getBoundingClientRect().bottom + 0.5;
            return {
              whole: name.scrollWidth <= name.clientWidth,
              drawn:
                name.getClientRects().length > 0 &&
                name.getBoundingClientRect().bottom <= end,
              above:
                name.getBoundingClientRect().bottom <=
                said.getBoundingClientRect().top + 1,
              said: said.getBoundingClientRect().bottom <= end,
            };
          }),
        )
        .toEqual({ whole: true, drawn: true, above: true, said: true });
      await frame(page, info, `835-card-${String(width)}`);
    },
  );

// ADE-871: where another account of the plan takes the agent first, the task says so in the words
// of its row, with what the second time is, and where the row names no time, that adehq starts the
// agent again as long as the row says so.
const spare = {
  ...accounts[accounts.length - 1]!,
  label: "Claude, резервный для ночных смен и выходных дней",
};
/** The reset's day and time, then the account, then when the agent stopped. */
const another = (language: Language, reset: string, stopped: string) =>
  ({
    ru: `adehq запустит агента снова ${reset} на аккаунте «${spare.label}», стоит с ${stopped}`,
    en: `adehq will start the agent again on ${reset} on the account “${spare.label}”, stopped since ${stopped}`,
  })[language];
const startsAgain: Text = {
  ru: "лимит исчерпан, adehq запустит агента снова",
  en: "limit used up, adehq will start the agent again",
};

for (const size of [
  { width: 390, height: 844 },
  { width: 800, height: 600 },
])
  for (const language of ["ru", "en"] as const)
    test(
      `the task names the other account that takes the agent, ${language}-${String(size.width)}`,
      {
        annotation: [
          {
            type: "why-widths",
            description: "a phone, and the smallest window of the desktop app",
          },
          {
            type: "why-languages",
            description: "the lines differ in length",
          },
          {
            type: "why-engines",
            description: "each engine wraps the badge itself",
          },
        ],
      },
      async ({ context }, info) => {
        for (const dated of [true, false]) {
          // A page of its own: what stands in for the core is set once on a page.
          const page = await context.newPage();
          await page.setViewportSize(size);
          await page.addInitScript(
            (value) => localStorage.setItem("ade.ui.language.v1", value),
            language,
          );
          // Read at the moment of the stop, so its time is today's; the reset is two days on.
          const read = new Date(stoppedAt);
          await page.clock.setFixedTime(read);
          const at = new Date(read);
          at.setDate(at.getDate() + 2);
          at.setHours(14, 35, 0, 0);
          const reset = dated
            ? { until: at.toISOString(), until_account_id: spare.id }
            : { starts_again: true };
          const { setup, listed } = world(language, [
            {
              reason: "at_limit",
              record: {
                evidence: "process_exit",
                goes_on: true,
                ...reset,
              },
              state: "ended",
              words: startsAgain,
            },
          ]);
          await addControlCore(page, {
            available: true,
            sessions: [],
            consents: [],
            roles: listed,
            ...setup,
            accounts: [...accounts.slice(0, -1), spare],
          });
          await page.goto(`/?project=${teamId}&tab=tasks`);
          await expect(page.locator("[data-ui-ready]")).toBeVisible();
          await page
            .locator(`[data-board-card="${key(0)}"] .board-card-title`)
            .click();
          const path = page.getByRole("region", {
            name: labels[language].path,
            exact: true,
          });
          const line = path.locator(".task-ended .team-badge");
          const [resetSaid, stoppedSaid] = await page.evaluate(
            ([first, second, locale]) => {
              const time = {
                hour: "2-digit",
                minute: "2-digit",
                hourCycle: "h23",
              } as const;
              const day = { day: "numeric", month: "short", ...time } as const;
              return [
                new Intl.DateTimeFormat(locale, day).format(new Date(first!)),
                new Intl.DateTimeFormat(locale, time).format(new Date(second!)),
              ];
            },
            [
              at.toISOString(),
              read.toISOString(),
              language === "ru" ? "ru-RU" : "en-US",
            ],
          );
          if (dated)
            await expect(line).toHaveText(
              another(language, resetSaid!, stoppedSaid!),
            );
          else {
            await expect(line).toHaveText(startsAgain[language]);
            await expect(path.locator(".task-ended .muted")).toHaveText(
              stoppedSaid!,
            );
          }
          // The sentence with a time holds the time of the stop too, and says which it is.
          await expect(path.locator(".task-ended .muted")).toHaveCount(
            dated ? 0 : 1,
          );
          // The product's name stays small where a line of the history begins with it.
          if (dated)
            await expect(
              page
                .locator(".board-events .stop-words")
                .filter({ hasText: spare.label }),
            ).toHaveText(/^adehq /);
          await line.scrollIntoViewIfNeeded();
          await frame(
            page,
            info,
            `871-task-${dated ? "another" : "no-date"}-${language}-${String(size.width)}`,
          );
          await expectWholeWords(line);
          await expectInsideCard(path.locator(".team-badge"));
          await page.close();
        }
      },
    );
