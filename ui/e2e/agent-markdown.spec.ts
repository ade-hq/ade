// ADE-434: agents' Markdown drawn with the app's own elements, in a reply, a
// review report and a task's description, and the cells an emoji takes in the
// terminal. The core is a bridge in the page that serves one team project with
// a role's tab, its dialogue and two tasks.
//
// The frames go to the test's output folder, one folder for each browser.
import { readFileSync } from "node:fs";
import { expect, test, type Locator, type Page } from "@playwright/test";
import { addCoreBridge, shot, type FixtureBuild } from "./support/core-build";
import {
  epoch,
  roles,
  teamId,
  teamProject,
  terminals,
  workerRole,
  workerTerminal,
} from "./support/control-core";
import type {
  Common_AdapterRole,
  Common_DialogueItem,
  Common_Project,
  Common_TaskDetail,
  Common_Terminal,
} from "../src/ipc/wire.generated";

const at = "2026-12-22T10:00:00.000Z";
const sessionId = "7d1908e8-0f34-4ec7-9435-f6c3e4ccb37a";
const uuid = (n: number) =>
  `01a254bc-f780-7009-8009-${String(n).padStart(12, "0")}`;

/** What a program printed, and the line the core's screen has for it. */
const wideSign = JSON.parse(
  readFileSync(
    new URL(
      "../../crates/ade-core/tests/fixtures/terminal/wide-sign.json",
      import.meta.url,
    ),
    "utf8",
  ),
) as { output: string; line: string };

const makefile = "build:\n\tcargo build \\\n\t\t--release\n\n  # end";
const indent = (text: string, by: string) => text.replace(/^(?=.)/gm, () => by);
const html = "<strong data-fixture-html>HTML</strong>";
const htmlBlock = '<div data-fixture-html>\n<img src="x">\n</div>';
const chart = "https://destination.example/chart.png";
const unsafe = [
  "![four](javascript:alert(3))",
  "[one](javascript:alert(1))",
  "[two](data:text/html,hello)",
  "<javascript:alert(2)>",
  "[three](file:///etc/hosts)",
];

const copy = {
  en: {
    dialogue: "Dialogue",
    copy: "Copy",
    copyPartial: "Copy visible text",
    partial: "Partial block",
    cut: "The text is cut.",
    table: "Table",
    done: "Done",
    open: "Not done",
    image: "Image",
    caption: "Load over a day",
    review: "Review",
    report: "Report: Round 1",
    title: "Result of the check",
    lines: "First line\tafter a tab\nsecond line of the same paragraph",
    prose: (link: string) =>
      `The change is **ready**, *almost* without ~~old~~ code in \`src/app.ts\`. See the [guide](${link}) or ${link}.`,
    bullets: ["Formatting is clean", "Types pass", "Nested point"],
    steps: ["Open the project", "Run the build:", "Send the result"],
    tasks: ["Read the report", "Update the notes"],
    quote: "The setting stays off until the next release.",
    header: ["File", "State", "Lines"],
    state: "checked",
    small: "Details",
    attach: "Attach",
    detach: "Detach",
    wideHeader: ["Module", "What changed", "Path", "Owner", "Status", "Notes"],
    wideCell: "Validation moved to one place",
    wideTitle: "Table and long code",
  },
  ru: {
    dialogue: "Диалог",
    copy: "Копировать",
    copyPartial: "Копировать видимый текст",
    partial: "Неполный блок",
    cut: "Текст обрезан.",
    table: "Таблица",
    done: "Сделано",
    open: "Не сделано",
    image: "Картинка",
    caption: "Нагрузка за сутки",
    review: "Ревью",
    report: "Отчёт: Круг 1",
    title: "Результат проверки",
    lines: "Первая строка\tпосле табуляции\nвторая строка того же абзаца",
    prose: (link: string) =>
      `Правка **готова**, *почти* без ~~старого~~ кода в \`src/app.ts\`. Смотрите [руководство](${link}) или ${link}.`,
    bullets: ["Форматирование чистое", "Типы проходят", "Вложенный пункт"],
    steps: ["Откройте проект", "Запустите сборку:", "Пришлите результат"],
    tasks: ["Прочитать отчёт", "Обновить заметки"],
    quote: "Настройка выключена до следующего выпуска.",
    header: ["Файл", "Состояние", "Строки"],
    state: "проверено",
    small: "Подробности",
    attach: "Подключить",
    detach: "Отключить",
    wideHeader: [
      "Модуль",
      "Что изменилось",
      "Путь",
      "Кто",
      "Статус",
      "Заметки",
    ],
    wideCell: "Проверка собрана в одном месте",
    wideTitle: "Таблица и длинный код",
  },
};
type Locale = keyof typeof copy;

const guide = "https://destination.example/guide";

/** Every element the view draws, and what it must only show as text. */
function everything(locale: Locale): string {
  const text = copy[locale];
  return [
    `# ${text.title}`,
    text.prose(guide),
    text.lines,
    `- ${text.bullets[0]}\n- ${text.bullets[1]}\n  - ${text.bullets[2]}\n\n${indent("```make\n" + makefile + "\n```", "    ")}`,
    `9. ${text.steps[0]}\n10. ${text.steps[1]}\n\n    \`\`\`sh\n    bun run build\n    \`\`\`\n\n11. ${text.steps[2]}`,
    `- [x] ${text.tasks[0]}\n- [ ] ${text.tasks[1]}`,
    `> ${text.quote}`,
    `| ${text.header.join(" | ")} |\n| --- | :-: | --: |\n| \`src/app.ts\` | ${text.state} | 12 |\n| \`src/view.ts\` | ${text.state} | 7 |`,
    "---",
    `### ${text.small}`,
    `${html} ![${text.caption}](${chart}) ![](${chart})`,
    htmlBlock,
    unsafe.join(" "),
  ].join("\n\n");
}

const longWord = "x".repeat(400);
const longLine = `const message = "${"value ".repeat(80)}";`;
const longPath = "crates/core/src/validation/requests/incoming/registry.rs";

/** Things that are wider than any window; the last fence was cut. */
function wide(locale: Locale): string {
  const text = copy[locale];
  // Sixteen more short columns: wider than any of the windows.
  const more = (cell: (n: number) => string) =>
    Array.from({ length: 16 }, (_, n) => ` ${cell(n)} |`).join("");
  const row = `| core | ${text.wideCell} | ${longPath} | core | ${text.state} | ${text.wideCell} |${more((n) => `${40 + n} ms`)}`;
  return [
    `## ${text.wideTitle}`,
    `| ${text.wideHeader.join(" | ")} |${more((n) => `1.${n}`)}\n|${" --- |".repeat(22)}\n${`${row}\n`.repeat(3)}`,
    // One long word beside short columns: all of them stay in view.
    `| ${text.header.join(" | ")} |\n| --- | --- | --- |\n| ${longWord} | ${text.state} | 7 |\n| \`${longPath}\` | ${text.state} | 12 |`,
    longWord,
    `- ${longWord}`,
    `\`${longWord}\``,
    "```ts\n" + longLine + "\n```",
    "```sh\nprintf 'visible",
  ].join("\n\n");
}

function task(
  n: number,
  title: string,
  body: string,
  reviewed: boolean,
): Common_TaskDetail {
  return {
    id: uuid(n),
    project_id: teamId,
    key: `PAY-${n}`,
    title,
    kind: "implementation",
    state: "open",
    step: reviewed ? "worker" : "pm",
    status: reviewed ? "working" : "waiting",
    board: {
      status: "backlog",
      position: n * 1024,
      assignees: [],
      labels: [],
      sprint_id: null,
      archived_at: null,
    },
    comment_count: 0,
    holder: reviewed
      ? {
          holder: { kind: "role", role_id: workerRole },
          purpose: "work",
          assignment_id: uuid(31),
        }
      : null,
    parent_id: null,
    worktree_id: null,
    branch: null,
    head: null,
    report_id: null,
    stacked_on: null,
    review: null,
    ci: "none",
    outcome: null,
    created_at: at,
    updated_at: at,
    body,
    words: [],
    max_review_rounds: 2,
    created_by: { kind: "owner" },
    assignments: [],
    reviews: reviewed
      ? [
          {
            id: uuid(41),
            task_id: uuid(n),
            assignment_id: uuid(31),
            round: 1,
            subject: {
              kind: "commit",
              base: "a".repeat(40),
              head: "b".repeat(40),
            },
            by: { kind: "role", role_id: workerRole },
            vendors: ["anthropic"],
            author_vendors: ["openai"],
            same_maker_id: null,
            verdict: "approve",
            blocking: 0,
            minor: 0,
            finding_ids: [],
            files: null,
            report: {
              report_id: uuid(51),
              bytes: 10,
              sha256: "d".repeat(64),
              kept: true,
            },
            at,
          },
        ]
      : [],
    verifications: [],
    findings: [],
    same_maker: [],
    checks: [],
    merge: null,
    close: null,
    earlier_closes: [],
  };
}

type Setup = FixtureBuild & {
  locale: string;
  epoch: string;
  at: string;
  sessionId: string;
  project: Common_Project;
  roles: Common_AdapterRole[];
  terminal: Common_Terminal;
  tasks: Common_TaskDetail[];
  replies: Common_DialogueItem[];
  report: string;
  /** What the core replays to a view that attaches again. */
  screen: string;
};

type Fixture = {
  ADE_PAINT(text: string): void;
  ADE_COPIES: string[];
  ADE_OPENED: unknown[];
  ADE_REPLY(text: string): void;
};

function bridge(setup: Setup) {
  localStorage.setItem("ade.ui.language.v1", setup.locale);
  const { epoch, at } = setup;
  const core = {
    version: "0.1.0",
    instance_id: epoch,
    boot: "fixture",
    state: "ready",
    started_at: at,
    build: setup.build,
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
    max_sub_pending: 2_000,
    hello_timeout_ms: 5_000,
  };
  const status = {
    core,
    store: {
      state: "ok",
      schema_version: 16,
      path: "/state/ade.sqlite3",
      last_backup: null,
      last_backup_missing: false,
    },
    environment: { source: "inherited", warning: null, read_at: at },
    git: { available: true, version: null },
    projects_root: "/projects",
  };
  const callbacks = new Map<number, (message: unknown) => void>();
  const encoder = new TextEncoder();
  const decoder = new TextDecoder();
  let channel: ((message: unknown) => void) | undefined;
  let index = 0;
  let ev = 1;
  let subscription = 0;
  let terminalEvents = 0;
  let stream = 0;
  let sequence = 0;
  const lineBytes = 400;
  const size = () => setup.replies.length * lineBytes;
  const send = (frame: object) => {
    const payload = encoder.encode(JSON.stringify(frame));
    const message = new Uint8Array(payload.length + 1);
    message.set(payload, 1);
    channel?.({ index: index++, message });
  };

  function terminalFrame(kind: "snapshot" | "output", text: string) {
    const bytes = encoder.encode(text);
    const message = new Uint8Array(1 + 16 + bytes.length);
    message[0] = 1;
    const header = new DataView(message.buffer, 1);
    header.setUint8(0, kind === "snapshot" ? 2 : 1);
    header.setUint8(1, kind === "snapshot" ? 1 : 0);
    header.setUint32(4, stream);
    header.setBigUint64(8, BigInt(sequence));
    message.set(bytes, 17);
    channel?.({ index: index++, message });
    if (kind === "output") sequence += bytes.length;
  }

  function answer(op: string, args: Record<string, unknown>) {
    switch (op) {
      case "core.status":
        return { ...status, limits };
      case "events.subscribe":
        subscription++;
        if ((args.topics as string[] | undefined)?.includes("terminals"))
          terminalEvents ||= subscription;
        return {
          sub: subscription,
          cursor: { epoch, ev },
          snapshot: {
            core: status,
            projects: [setup.project],
            roles: setup.roles,
            terminals: [setup.terminal],
            operations: [],
            worktrees: [],
            accounts: [],
          },
        };
      case "events.unsubscribe":
        return {};
      case "terminal.list":
        return { terminals: [setup.terminal] };
      case "worktree.list":
        return { worktrees: [] };
      case "account.list":
        return { accounts: [] };
      case "role.list":
        return { roles: setup.roles };
      case "mail.list":
        return { messages: [], next: null };
      case "task.list":
        return { tasks: setup.tasks, next: null };
      case "task.get": {
        const { task_id } = args.task as { task_id: string };
        const task = setup.tasks.find((row) => row.id === task_id);
        return task && { task };
      }
      case "task.events":
        return { events: [], next: null };
      case "task.report":
        return {
          report: setup.tasks.flatMap((row) => row.reviews)[0]?.report,
          text: setup.report,
        };
      case "terminal.attach":
        stream++;
        return {
          stream,
          mode: "control",
          mode_used: "snapshot",
          output_epoch: epoch,
          size: { cols: 32, rows: 14 },
          state: setup.terminal.state,
          generation: 1,
          seq_head: sequence,
          size_owner: false,
        };
      case "terminal.detach":
        return { stream };
      case "terminal.resize":
        return { size: { cols: 32, rows: 14 } };
      case "dialogue.read": {
        const after = typeof args.after === "number" ? args.after : 0;
        return {
          state: "available",
          client: "claude_code",
          session_id: setup.sessionId,
          generation: 1,
          items: setup.replies.filter((item) => item.offset >= after),
          start: after,
          end: size(),
          size: size(),
          older: false,
          more: false,
        };
      }
    }
  }

  const copies: string[] = [];
  const opened: unknown[] = [];
  Object.defineProperty(navigator, "clipboard", {
    value: {
      writeText: (value: string) => {
        copies.push(value);
        return Promise.resolve();
      },
    },
  });
  Object.assign(window, {
    isTauri: true,
    ADE_RENDERER: "dom",
    ADE_COPIES: copies,
    ADE_OPENED: opened,
    ADE_PAINT: (text: string) => terminalFrame("output", text),
    ADE_REPLY(text: string) {
      setup.replies.push({
        kind: "message",
        offset: size(),
        n: 0,
        at,
        role: "assistant",
        text,
        truncated: false,
      });
      send({
        t: "evt",
        sub: terminalEvents,
        ev: ++ev,
        name: "terminal.dialogue_updated",
        data: { terminal_id: setup.terminal.id, generation: 1, size: size() },
      });
    },
    __TAURI_INTERNALS__: {
      transformCallback(callback: (message: unknown) => void) {
        const id = callbacks.size + 1;
        callbacks.set(id, callback);
        return id;
      },
      unregisterCallback: (id: number) => callbacks.delete(id),
      async invoke(command: string, args: unknown) {
        switch (command) {
          case "desktop_build":
            return setup.desktop;
          case "list_repositories":
            return [];
          case "open_output_url":
            opened.push(args);
            return null;
          case "core_open":
            channel = callbacks.get(
              (args as { channel: { id: number } }).channel.id,
            );
            index = 0;
            return { conn: 1 };
          case "core_send": {
            const frame = JSON.parse(
              decoder.decode((args as Uint8Array).subarray(1)),
            ) as {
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
                features: ["agents", "accounts", "tasks"],
                limits,
                principal: { kind: "owner", via: "peer" },
                grants: [{ ops: ["*"], scope: { kind: "all" } }],
              });
            if (frame.t !== "req") return null;
            const result = answer(frame.op, frame.args);
            send(
              result
                ? { t: "res", id: frame.id, ev, ok: true, result }
                : {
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
                  },
            );
            if (frame.op === "terminal.attach") {
              const text = stream > 1 ? setup.screen : "";
              send({
                t: "evt",
                stream,
                name: "stream.snapshot",
                data: {
                  snap: 1,
                  seq: sequence,
                  generation: 1,
                  cols: 32,
                  rows: 14,
                  encoding: "vt-replay-1",
                  bytes: encoder.encode(text).length,
                },
              });
              if (text) terminalFrame("snapshot", text);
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
  locale: Locale,
  width: number,
  replies: { text: string; truncated?: boolean }[],
  tab: string,
  running = false,
) {
  await page.setViewportSize({ width, height: width < 700 ? 844 : 1400 });
  const source = terminals.find((row) => row.id === workerTerminal);
  if (!source?.agent) throw new Error("The fixture needs the worker's tab");
  const terminal: Common_Terminal = {
    ...source,
    state: running ? "running" : "exited",
    exit: running
      ? null
      : {
          reason: "closed",
          status: { kind: "unix_code", code: 0 },
          forced: false,
          at,
        },
    agent: {
      ...source.agent,
      state: running ? "running" : "ended",
      session: { ...source.agent.session, verification: "verified" },
    },
  };
  await addCoreBridge<Setup>(page, bridge, {
    locale,
    epoch,
    at,
    sessionId,
    project: teamProject,
    roles: roles
      .filter((role) => role.project_id === teamId)
      .map((role) => ({ ...role, control: undefined })),
    terminal,
    tasks: [
      task(1, copy[locale].title, everything(locale), false),
      task(2, copy[locale].wideTitle, "", true),
    ],
    replies: replies.map(({ text, truncated }, n) => ({
      kind: "message",
      offset: n * 400,
      n: 0,
      at,
      role: "assistant",
      text,
      truncated: truncated ?? false,
    })),
    screen: wideSign.line,
    report: `${everything(locale)}\n\n${wide(locale)}\n\`\`\`\n`,
  });
  await page.goto(`/?project=${teamId}&${tab}`);
  await expect(page.locator("[data-ui-ready]")).toBeVisible();
  // The app keeps the sections beside the content from 1200 px on. Below that
  // they open over it from the menu, and the frames show it that way.
  await expect(page.locator(".sections")).toBeVisible({
    visible: width >= 1200,
  });
}

async function openDialogue(
  page: Page,
  locale: Locale,
  width: number,
  replies: { text: string; truncated?: boolean }[],
) {
  await open(
    page,
    locale,
    width,
    replies,
    `tab=terminals&terminal=${workerTerminal}`,
  );
  if (width < 1120)
    await page
      .locator(".role-views")
      .getByRole("button", { name: copy[locale].dialogue, exact: true })
      .click();
  const dialogue = page.getByRole("region", {
    name: copy[locale].dialogue,
    exact: true,
  });
  await expect(dialogue).toBeVisible();
  return dialogue;
}

async function openTask(page: Page, n: number) {
  await page
    .locator(`[data-board-card="PAY-${n}"]`)
    .getByRole("button", { name: new RegExp(`^PAY-${n} `) })
    .click();
}

/** The text's own box, or one that clips or scrolls it, wider than it shows. */
function widened(view: Locator): Promise<string[]> {
  return view.evaluate((element) => {
    const found: string[] = [];
    for (
      let box: Element | null = element;
      box && box !== document.documentElement;
      box = box.parentElement
    ) {
      if (box !== element && getComputedStyle(box).overflowX === "visible")
        continue;
      if (box.scrollWidth > box.clientWidth + 1)
        found.push(`${box.className} ${box.scrollWidth} > ${box.clientWidth}`);
    }
    if (document.documentElement.scrollWidth > innerWidth)
      found.push("document");
    return found;
  });
}

/**
 * Words of the text, outside code blocks, that break between two letters
 * without need. An address or a path longer than a line must break somewhere,
 * so a word counts only when the unspaced run around it would fit one line of
 * its block. In a table every run of up to 20 characters stays whole.
 */
function brokenWords(view: Locator): Promise<string[]> {
  return view.evaluate((element) => {
    const found: string[] = [];
    const blocks = new Map<Element, Text[]>();
    const walker = document.createTreeWalker(element, NodeFilter.SHOW_TEXT);
    while (walker.nextNode()) {
      const node = walker.currentNode as Text;
      let block = node.parentElement!;
      if (block.closest("pre")) continue;
      while (getComputedStyle(block).display.startsWith("inline"))
        block = block.parentElement!;
      blocks.set(block, [...(blocks.get(block) ?? []), node]);
    }
    for (const [block, nodes] of blocks) {
      const text = nodes.map((node) => node.data).join("");
      const lines = (from: number, to: number) => {
        const rects: DOMRect[] = [];
        let start = 0;
        for (const node of nodes) {
          const end = start + node.length;
          if (from < end && to > start) {
            const range = new Range();
            range.setStart(node, Math.max(from, start) - start);
            range.setEnd(node, Math.min(to, end) - start);
            rects.push(...range.getClientRects());
          }
          start = end;
        }
        return rects;
      };
      const style = getComputedStyle(block);
      const room =
        block.clientWidth -
        parseFloat(style.paddingLeft) -
        parseFloat(style.paddingRight);
      for (const run of text.matchAll(/\S+/g)) {
        const width = lines(run.index, run.index + run[0].length).reduce(
          (sum, rect) => sum + rect.width,
          0,
        );
        const whole = block.closest("td, th")
          ? run[0].length <= 20
          : width <= room;
        if (!whole) continue;
        for (const word of run[0].matchAll(/\p{L}+/gu)) {
          const from = run.index + word.index;
          const tops = lines(from, from + word[0].length).map(({ top }) => top);
          if (tops.length && Math.max(...tops) - Math.min(...tops) > 4)
            found.push(word[0]);
        }
      }
    }
    return found;
  });
}

/** The cell of a 32-column terminal row that a letter is drawn in. */
function cellOf(line: Locator, letter: string): Promise<number | undefined> {
  return line.evaluate((row, letter) => {
    const walker = document.createTreeWalker(row, NodeFilter.SHOW_TEXT);
    while (walker.nextNode()) {
      const node = walker.currentNode;
      const at = (node.textContent ?? "").indexOf(letter);
      if (at < 0) continue;
      const range = new Range();
      range.setStart(node, at);
      range.setEnd(node, at + 1);
      const box = row.getBoundingClientRect();
      const left = range.getBoundingClientRect().left - box.left;
      return Math.round(left / (box.width / 32));
    }
    return undefined;
  }, letter);
}

/** What every place that shows an agent's Markdown must hold to. */
async function expectSafe(view: Locator, heading: 5 | 6, locale: Locale) {
  await expect(view.locator(".markdown-heading").nth(1)).toBeVisible();
  expect(await widened(view)).toEqual([]);
  expect(await brokenWords(view)).toEqual([]);
  // Raw HTML and images are text; the only addresses are HTTP(S).
  await expect(view.locator("[data-fixture-html], img, script")).toHaveCount(0);
  for (const source of [html, htmlBlock, ...unsafe])
    await expect.poll(() => view.textContent()).toContain(source);
  const addresses = await view
    .locator("a")
    .evaluateAll((links) => links.map((link) => link.getAttribute("href")));
  expect(addresses).toEqual([guide, guide, chart, chart]);
  // An image is a link with its caption and host.
  for (const name of [copy[locale].caption, copy[locale].image])
    await expect(
      view
        .locator(".dialogue-link-preview")
        .filter({ has: view.page().getByRole("link", { name, exact: true }) })
        .locator(".dialogue-link-target"),
    ).toHaveText("(destination.example)");
  // One level for all headings, under the page's own.
  const headings = view.locator(":is(h1, h2, h3, h4, h5, h6)");
  const levels = await headings.evaluateAll((elements) =>
    elements.map((element) => element.localName),
  );
  expect(new Set(levels)).toEqual(new Set([`h${heading}`]));
}

for (const locale of ["en", "ru"] as const) {
  const text = copy[locale];
  for (const width of [390, 1024, 1200, 1440]) {
    test.describe(`${locale} at ${width}px`, () => {
      test("a reply shows every Markdown element", async ({ page }, info) => {
        const errors: string[] = [];
        page.on("pageerror", (error) => errors.push(error.message));
        page.on("request", (request) => {
          if (request.url().startsWith("https://destination.example"))
            errors.push(`requested ${request.url()}`);
        });
        const dialogue = await openDialogue(page, locale, width, [
          { text: everything(locale) },
        ]);
        const reply = dialogue.locator(".markdown");
        await expectSafe(reply, 6, locale);

        await expect(
          reply.getByRole("heading", { name: text.title, exact: true }),
        ).toBeVisible();
        await expect(reply.locator("strong").first()).not.toBeEmpty();
        await expect(reply.locator("em")).toHaveCount(1);
        await expect(reply.locator("del")).toHaveCount(1);
        await expect(reply.locator("hr")).toHaveCount(1);
        await expect(reply.locator("blockquote")).toHaveText(text.quote);
        await expect(reply.locator("p code").first()).toHaveText("src/app.ts");
        // Tabs and line breaks stay as they were written.
        const lines = reply
          .locator("p")
          .filter({ hasText: text.lines.split("\t")[0] });
        await expect.poll(() => lines.textContent()).toBe(text.lines);
        await expect(lines).toHaveCSS("white-space", "pre-wrap");
        // Lists: a nested one, a numbered one from nine, and tasks.
        await expect(reply.locator("ul ul > li")).toContainText(
          text.bullets[2]!,
        );
        await expect(reply.locator("ol")).toHaveAttribute("start", "9");
        await expect(reply.locator("ol > li")).toHaveCount(3);
        await expect(
          reply.getByRole("checkbox", { name: text.done, exact: true }),
        ).toBeChecked();
        await expect(
          reply.getByRole("checkbox", { name: text.open, exact: true }),
        ).not.toBeChecked();
        const table = reply.getByRole("region", {
          name: text.table,
          exact: true,
        });
        await expect(table.getByRole("columnheader")).toHaveText(text.header);
        await expect(table.getByRole("row")).toHaveCount(3);
        // Everything fits, so neither side says that there is more.
        await expect(table).not.toHaveAttribute("data-more-start");
        await expect(table).not.toHaveAttribute("data-more-end");
        // The nested block copies the tabs that the list's indent came before.
        const block = reply.locator('.output-row[data-kind="code"]');
        await expect
          .poll(() => block.locator("pre code").textContent())
          .toBe(makefile);
        // The language stands right above the code, whatever the button's size.
        expect(
          await block.evaluate((row) => {
            const box = (part: string) =>
              row.querySelector(part)!.getBoundingClientRect();
            return {
              gap: Math.abs(
                Math.round(
                  box("pre").top -
                    box(".output-code-header .output-label").bottom,
                ),
              ),
              button: box(".output-code-copy").height,
            };
          }),
        ).toEqual({ gap: 0, button: 32 });
        await block
          .getByRole("button", { name: text.copy, exact: true })
          .click();
        expect(
          await page.evaluate(() => (window as unknown as Fixture).ADE_COPIES),
        ).toEqual([makefile]);
        await reply.getByRole("link").first().click();
        expect(
          await page.evaluate(() => (window as unknown as Fixture).ADE_OPENED),
        ).toEqual([{ target: guide }]);

        await page.mouse.move(0, 0);
        await reply.locator("a").first().blur();
        await dialogue.getByRole("log").evaluate((log) => {
          log.scrollTop = 0;
        });
        await shot(page, { path: info.outputPath(name("reply")) });
        await table.scrollIntoViewIfNeeded();
        await shot(page, { path: info.outputPath(name("reply-end")) });
        if (width === 1024) {
          await page.locator(".topbar-menu").click();
          await expect(page.locator("dialog.drawer[open]")).toBeVisible();
          await shot(page, {
            path: info.outputPath(name("reply-sections")),
            animations: "disabled",
          });
        }
        expect(errors).toEqual([]);
      });

      test("a wide table, long code and a cut fence stay inside", async ({
        page,
      }, info) => {
        const dialogue = await openDialogue(page, locale, width, [
          { text: wide(locale), truncated: true },
        ]);
        const reply = dialogue.locator(".markdown");
        // The whole line is there, and its end can be scrolled into view.
        const code = reply.locator('.output-row[data-kind="code"] pre');
        await expect.poll(() => code.textContent()).toBe(longLine);
        expect(
          await code.evaluate((box) => {
            box.scrollTo(box.scrollWidth, box.scrollHeight);
            const text = box.querySelector("code")!.firstChild as Text;
            const range = new Range();
            range.setStart(text, text.length - 1);
            range.setEnd(text, text.length);
            const end = range.getBoundingClientRect();
            const view = box.getBoundingClientRect();
            box.scrollTo(0, 0);
            return (
              end.width > 0 &&
              end.right <= view.right + 1 &&
              end.bottom <= view.bottom + 1
            );
          }),
        ).toBe(true);
        expect(await widened(reply)).toEqual([]);
        expect(await brokenWords(reply)).toEqual([]);
        // Many columns scroll in their own box, and each side that has more
        // says so.
        const tables = reply.getByRole("region", {
          name: text.table,
          exact: true,
        });
        await expect(tables).toHaveCount(2);
        const table = tables.first();
        const scrollTo = (box: Locator, part: number) =>
          box.evaluate((box, part) => {
            box.scrollLeft = (box.scrollWidth - box.clientWidth) * part;
          }, part);
        const expectMore = async (
          box: Locator,
          start: boolean,
          end: boolean,
        ) => {
          for (const [side, more] of [
            ["data-more-start", start],
            ["data-more-end", end],
          ] as const)
            await (more
              ? expect(box).toHaveAttribute(side)
              : expect(box).not.toHaveAttribute(side));
        };
        await expectMore(table, false, true);
        await scrollTo(table, 0.5);
        await expectMore(table, true, true);
        await scrollTo(table, 1);
        await expectMore(table, true, false);
        await scrollTo(table, 0);
        await expectMore(table, false, true);
        // A long word breaks in its cell and leaves the short columns in view.
        const narrow = tables.nth(1);
        await expect(narrow).toContainText(longWord);
        expect(
          await narrow.evaluate((box) => box.scrollWidth - box.clientWidth),
        ).toBeLessThanOrEqual(0);
        await expectMore(narrow, false, false);
        // The same table, made too narrow and wide enough again, twice.
        const resize = (size: string) =>
          narrow.evaluate((box, size) => {
            box.parentElement!.style.maxInlineSize = size;
          }, size);
        for (let round = 0; round < 2; round++) {
          await resize("120px");
          await expectMore(narrow, false, true);
          await scrollTo(narrow, 0.5);
          await expectMore(narrow, true, true);
          await resize("");
          await expectMore(narrow, false, false);
        }
        const partial = reply.locator('.output-row[data-kind="partial"]');
        await expect(partial.locator("pre code")).toHaveText("printf 'visible");
        await expect(
          partial.getByText(text.partial, { exact: true }),
        ).toBeVisible();
        await expect(
          partial.getByRole("button", { name: text.copyPartial, exact: true }),
        ).toBeVisible();
        await expect(
          dialogue.getByText(text.cut, { exact: true }),
        ).toBeVisible();
        await dialogue.getByRole("log").evaluate((log) => {
          log.scrollTop = 0;
        });
        await shot(page, { path: info.outputPath(name("wide")) });
        await narrow.scrollIntoViewIfNeeded();
        await shot(page, { path: info.outputPath(name("wide-word")) });
        await partial.scrollIntoViewIfNeeded();
        await shot(page, { path: info.outputPath(name("wide-end")) });
        // The keyboard scrolls it too. Last, so that nothing follows its motion.
        await table.focus();
        await page.keyboard.press("ArrowRight");
        await expect(table).toHaveAttribute("data-more-start");
      });

      test("a review report shows its Markdown", async ({ page }, info) => {
        await open(page, locale, width, [], "tab=tasks");
        await openTask(page, 2);
        const review = page.getByRole("region", {
          name: text.review,
          exact: true,
        });
        const toggle = review.locator(".task-part-toggle");
        if (
          width < 700 &&
          (await toggle.getAttribute("aria-expanded")) !== "true"
        )
          await toggle.click();
        await review
          .getByRole("button", { name: text.report, exact: true })
          .click();
        const report = review.locator(".review-report-text .markdown");
        await expect(report).toBeVisible();
        await expectSafe(report, 5, locale);
        await expect(report.getByRole("table")).toHaveCount(3);
        await report.evaluate((element) =>
          element.scrollIntoView({ block: "start" }),
        );
        await shot(page, { path: info.outputPath(name("report")) });
      });

      test("a task's description shows its Markdown", async ({
        page,
      }, info) => {
        await open(page, locale, width, [], "tab=tasks");
        await openTask(page, 1);
        const description = page.locator(".board-description .markdown");
        await expect(description).toBeVisible();
        await expectSafe(description, 6, locale);
        await description.evaluate((element) =>
          element.scrollIntoView({ block: "start" }),
        );
        await shot(page, { path: info.outputPath(name("task")) });
      });

      test("an emoji takes two cells, live and after reattaching", async ({
        page,
      }, info) => {
        await open(
          page,
          locale,
          width,
          [],
          `tab=terminals&terminal=${workerTerminal}`,
          true,
        );
        const view = page.locator(".role-view-terminal");
        const screen = view.locator(".terminal-screen");
        await expect(screen).toHaveAttribute("data-attachment", "attached");
        await expect(screen).toHaveAttribute("data-cols", "32");
        const paint = (output: string) =>
          page.evaluate(
            (output) => (window as unknown as Fixture).ADE_PAINT(output),
            output,
          );
        const line = screen.locator(".xterm-rows > div").first();
        await paint(wideSign.output);
        await expect(line).toHaveText(wideSign.line);
        await expect.poll(() => cellOf(line, "X")).toBe(4);

        // Another letter, so that only the core's snapshot brings the X back.
        await paint("\x1b[1;5HY");
        await expect(line).toHaveText(wideSign.line.replace("X", "Y"));
        await view
          .getByRole("button", { name: text.detach, exact: true })
          .click();
        await view
          .getByRole("button", { name: text.attach, exact: true })
          .click();
        await expect(screen).toHaveAttribute("data-attachment", "attached");
        await expect(line).toHaveText(wideSign.line);
        await expect.poll(() => cellOf(line, "X")).toBe(4);
        await shot(page, { path: info.outputPath(name("terminal")) });
      });

      const name = (view: string) => `ade-434-${view}-${locale}-${width}.png`;
    });
  }
}

for (const [width, room] of [
  [1200, "narrow"],
  [1024, "wide"],
] as const)
  test(`three columns of long words need no scrolling in a ${room} dialogue`, async ({
    page,
  }, info) => {
    const words = ["Исполнитель", "Комментарий", "Согласование"];
    const dialogue = await openDialogue(page, "ru", width, [
      {
        text: `| ${words.join(" | ")} |\n| --- | --- | --- |\n| ${words.join(" | ")} |`,
      },
    ]);
    const table = dialogue.getByRole("region", {
      name: copy.ru.table,
      exact: true,
    });
    await expect(table.getByRole("columnheader")).toHaveText(words);
    // Words break only where the whole ones do not fit.
    await expect(table).toHaveAttribute(
      "data-fit",
      room === "narrow" ? "break" : "normal",
    );
    await expect(table).not.toHaveAttribute("data-more-end");
    expect(
      await table.evaluate((box) => box.scrollWidth - box.clientWidth),
    ).toBeLessThanOrEqual(0);
    expect((await brokenWords(table)).length > 0).toBe(room === "narrow");
    await shot(page, {
      path: info.outputPath(`ade-434-long-words-ru-${width}.png`),
    });
  });

test("short links and code stay whole beside a long word in a narrow table", async ({
  page,
}, info) => {
  const target = "https://destination.example/run";
  const dialogue = await openDialogue(page, "ru", 1200, [
    {
      text: `| Путь | CI | PR | Код |\n| --- | --- | --- | --- |\n| ${longPath} | [CI](${target}) | [#12](${target}) | \`bun\` |`,
    },
  ]);
  const table = dialogue.getByRole("region", {
    name: copy.ru.table,
    exact: true,
  });
  await expect(table.getByRole("cell").first()).toHaveText(longPath);
  // The narrowest step, where the marked words may break.
  await expect(table).toHaveAttribute("data-fit", "break");
  await expect(table).not.toHaveAttribute("data-more-end");
  expect(
    await table.evaluate((box) => box.scrollWidth - box.clientWidth),
  ).toBeLessThanOrEqual(0);
  for (const short of [
    table.getByRole("link", { name: "CI", exact: true }),
    table.getByRole("link", { name: "#12", exact: true }),
    table.locator("code"),
  ]) {
    await expect(short.locator(".markdown-word, .markdown-long")).toHaveCount(
      0,
    );
    // An inline element has one box for each of its lines.
    expect(
      await short.evaluate((element) => element.getClientRects().length),
    ).toBe(1);
  }
  expect(await brokenWords(table)).toEqual([]);
  await shot(page, {
    path: info.outputPath("ade-434-short-links-ru-1200.png"),
  });
});

test("the check for broken words finds a short one and spares a long address", async ({
  page,
}) => {
  await page.setContent(`<!doctype html>
    <div id="view" style="inline-size: 12ch; font: 16px monospace">
      <p style="word-break: break-all">one two broken</p>
      <p style="overflow-wrap: break-word">see ${chart}</p>
      <p>plain words that wrap between them</p>
      <table style="table-layout: fixed; inline-size: 12ch; word-break: break-all">
        <tr><td style="inline-size: 3ch">state</td><td>${longPath}</td></tr>
      </table>
    </div>`);
  expect(await brokenWords(page.locator("#view"))).toEqual(["broken", "state"]);
});

test("a new reply does not draw the earlier ones again, however deep it nests", async ({
  page,
}) => {
  const errors: string[] = [];
  page.on("pageerror", (error) => errors.push(error.message));
  const dialogue = await openDialogue(page, "en", 1440, [
    { text: everything("en") },
  ]);
  const first = dialogue.locator(".markdown table");
  await first.evaluate((element) => {
    (element as unknown as { kept: boolean }).kept = true;
  });
  await page.evaluate(() =>
    (window as unknown as Fixture).ADE_REPLY("The *next* reply"),
  );
  await expect(dialogue.locator(".markdown").nth(1)).toHaveText(
    "The next reply",
  );
  await page.evaluate(() => {
    const fixture = window as unknown as Fixture;
    fixture.ADE_REPLY(`${"> ".repeat(3000)}deep quote`);
    fixture.ADE_REPLY(`${"**a ".repeat(900)}${" b**".repeat(900)} deep bold`);
  });
  await expect(dialogue.locator(".markdown").nth(2)).toContainText(
    "deep quote",
  );
  await expect(dialogue.locator(".markdown").nth(3)).toContainText("deep bold");
  expect(
    await first.evaluate(
      (element) => (element as unknown as { kept?: boolean }).kept,
    ),
  ).toBe(true);
  expect(errors).toEqual([]);
});

/** Where the replies and the blocks in them stand. */
const places = (dialogue: Locator) =>
  dialogue.locator(".dialogue-message, .markdown > *").evaluateAll((parts) =>
    parts.map((part) => {
      const { x, y, width, height } = part.getBoundingClientRect();
      return { x, y, width, height };
    }),
  );

/** The open address of a link, as it lies over the page. */
const addressOf = (link: Locator) =>
  link.evaluate((element) => {
    const id = element.getAttribute("aria-describedby")!;
    const address = document.getElementById(id)!;
    const box = address.getBoundingClientRect();
    return {
      text: address.textContent,
      whole:
        address.scrollHeight <= address.clientHeight &&
        box.left >= 0 &&
        box.top >= 0 &&
        box.right <= innerWidth &&
        box.bottom <= innerHeight,
      overLink: Array.from(element.getClientRects()).some(
        (line) =>
          line.left < box.right &&
          line.right > box.left &&
          line.top < box.bottom &&
          line.bottom > box.top,
      ),
      takesPress: address.contains(
        document.elementFromPoint(
          box.left + box.width / 2,
          box.top + box.height / 2,
        ),
      ),
    };
  });

const steps = "https://destination.example/reports/2026/12/steps.html";
const twoLines =
  "Как собрать проект, запустить проверку, прочитать её отчёт, найти в нём место ошибки, отправить исправление на новую проверку и приложить к нему кадры страницы на телефоне и на компьютере";
const nextReply = {
  text: "Следующий ответ стоит под этим.\n\nИ в нём есть ещё один абзац.",
};

// Chromium: the mouse passing over decides, and no width changes that.
test(
  "the address of a link lies over the reply and moves nothing (ADE-726)",
  { tag: "@chromium" },
  async ({ page }, info) => {
    const dialogue = await openDialogue(page, "ru", 1440, [
      {
        text: [
          `Правка готова: [отчёт о проверке](${steps}) лежит рядом с ней.`,
          "Под ссылкой идут строки ответа, которые читают дальше.\nВторая строка того же абзаца.\nТретья строка того же абзаца.",
          `[${twoLines}](${guide}), описано отдельно.`,
          `| Файл | Отчёт |\n| --- | --: |\n| \`src/app.ts\` | [шаги](${steps}) |\n| \`src/view.ts\` | нет |`,
          "Последний абзац этого ответа.",
        ].join("\n\n"),
      },
      nextReply,
    ]);
    for (const [name, target, frame] of [
      ["отчёт о проверке", steps, "text"],
      [twoLines, guide, "two-lines"],
      // In the last column, so at the right edge of the reply as well.
      ["шаги", steps, "table"],
    ] as const) {
      const link = dialogue.getByRole("link", { name, exact: true });
      const address = page.locator(
        `[id="${await link.getAttribute("aria-describedby")}"]`,
      );
      await link.scrollIntoViewIfNeeded();
      const before = await places(dialogue);
      if (frame === "two-lines")
        expect(
          await link.evaluate((element) => element.getClientRects().length),
        ).toBeGreaterThan(1);

      await link.hover();
      await expect(address).toBeVisible();
      expect(await places(dialogue), `${frame}: open`).toEqual(before);
      expect(await addressOf(link), frame).toEqual({
        text: target,
        whole: true,
        overLink: false,
        takesPress: false,
      });
      await shot(page, {
        path: info.outputPath(`ade-726-hover-${frame}-ru-1440.png`),
      });
      await page.mouse.move(0, 0);
      await expect(address).toBeHidden();
      expect(await places(dialogue), `${frame}: closed`).toEqual(before);

      // The press opens the link, and the focus it leaves there holds nothing
      // over the text.
      await link.click();
      await page.mouse.move(0, 0);
      await expect(address).toBeHidden();
    }
    expect(
      await page.evaluate(() => (window as unknown as Fixture).ADE_OPENED),
    ).toEqual([steps, guide, steps].map((target) => ({ target })));
  },
);

// WebKit: the keyboard's focus decides, in the engine of the phone and of the
// window on Linux and Mac. 390, where a long address takes the most lines.
test(
  "the focus of a key shows a long address whole and moves nothing (ADE-726)",
  { tag: "@webkit" },
  async ({ page }, info) => {
    const long = `https://destination.example/reports?steps=${"step-".repeat(80)}end`;
    const dialogue = await openDialogue(page, "ru", 390, [
      {
        text: `Правка готова: [отчёт о проверке](${long}) лежит рядом с ней.\n\nПод ссылкой идут строки ответа, которые читают дальше.\n\nПоследний абзац этого ответа.`,
      },
      nextReply,
    ]);
    const link = dialogue.getByRole("link", {
      name: "отчёт о проверке",
      exact: true,
    });
    const address = page.locator(
      `[id="${await link.getAttribute("aria-describedby")}"]`,
    );
    await expect(address).toBeHidden();
    await expect(link).toHaveAccessibleDescription(long);
    await link.scrollIntoViewIfNeeded();
    await dialogue.getByRole("log").focus();
    const before = await places(dialogue);
    await page.keyboard.press("Tab");
    await expect(link).toBeFocused();
    await expect(address).toBeVisible();
    expect(await places(dialogue)).toEqual(before);
    expect(await addressOf(link)).toEqual({
      text: long,
      whole: true,
      overLink: false,
      takesPress: false,
    });
    await expect(link).toHaveAccessibleDescription(long);
    await shot(page, { path: info.outputPath("ade-726-focus-ru-390.png") });

    await page.keyboard.press("Escape");
    await expect(address).toBeHidden();
    await expect(link).toBeFocused();
    expect(await places(dialogue)).toEqual(before);
  },
);

const shortReply = {
  text: `Правка готова: [отчёт о проверке](${steps}) лежит рядом с ней.\n\nПод ссылкой идут строки ответа, которые читают дальше.\n\nПоследний абзац этого ответа.`,
};

// Chromium: the mouse decides. 1024, the width that has no other frame.
test(
  "Esc closes an address and is taken only from a link with the focus (ADE-726)",
  { tag: "@chromium" },
  async ({ page }, info) => {
    const dialogue = await openDialogue(page, "ru", 1024, [
      shortReply,
      nextReply,
    ]);
    const link = dialogue.getByRole("link", {
      name: "отчёт о проверке",
      exact: true,
    });
    const address = page.locator(
      `[id="${await link.getAttribute("aria-describedby")}"]`,
    );
    await page.evaluate(() => {
      const heard: string[] = [];
      Object.assign(window, { ADE_HEARD: heard });
      window.addEventListener("keydown", (event) => heard.push(event.key));
    });
    const heard = () =>
      page.evaluate(
        () => (window as unknown as { ADE_HEARD: string[] }).ADE_HEARD,
      );
    await link.hover();
    await expect(address).toBeVisible();
    await expect(link).not.toBeFocused();
    await shot(page, { path: info.outputPath("ade-726-hover-ru-1024.png") });

    await page.keyboard.press("Escape");
    await expect(address).toBeHidden();
    // Under the mouse alone the key goes on to whoever has the focus.
    expect(await heard()).toEqual(["Escape"]);
    // It stays closed under the mouse.
    const box = (await link.boundingBox())!;
    await page.mouse.move(box.x + 6, box.y + box.height / 2, { steps: 4 });
    await expect(address).toBeHidden();

    await page.mouse.move(0, 0);
    await link.hover();
    await expect(address).toBeVisible();
    await page.mouse.move(0, 0);
    await expect(address).toBeHidden();

    await link.focus();
    await expect(address).toBeVisible();
    await page.keyboard.press("Escape");
    await expect(address).toBeHidden();
    expect(await heard()).toEqual(["Escape"]);
    // With no address open it is the page's again.
    await page.keyboard.press("Escape");
    expect(await heard()).toEqual(["Escape", "Escape"]);
  },
);

// WebKit: which text a selection gives to be copied is the engine's own work,
// and this is the engine of the window on Linux and Mac.
test(
  "a drag under an open address selects the text there without the address (ADE-726)",
  { tag: "@webkit" },
  async ({ page }) => {
    const dialogue = await openDialogue(page, "ru", 1024, [shortReply]);
    const link = dialogue.getByRole("link", {
      name: "отчёт о проверке",
      exact: true,
    });
    const address = page.locator(
      `[id="${await link.getAttribute("aria-describedby")}"]`,
    );
    const selected = () => page.evaluate(() => String(document.getSelection()));
    const passage = /лежит рядом с ней\.\s+Под ссылкой/;

    // The key's focus opens the address before the mouse is anywhere near.
    await link.focus();
    await expect(address).toBeVisible();
    const over = (await address.boundingBox())!;
    const line = (await dialogue.getByText(/^Под ссылкой/).boundingBox())!;
    const under = { x: over.x + 40, y: line.y + line.height / 2 };
    expect(under.y).toBeGreaterThan(over.y);
    expect(under.y).toBeLessThan(over.y + over.height);
    // The site's name after the link opens the address too, and a press there
    // selects text, where one on the link would drag the link.
    const name = (await dialogue
      .locator(".dialogue-link-target")
      .boundingBox())!;
    const site = { x: name.x + name.width / 2, y: name.y + name.height / 2 };

    await page.mouse.move(under.x, under.y);
    await expect(address).toBeVisible();
    await page.mouse.down();
    await page.mouse.move(site.x, site.y, { steps: 8 });
    await page.mouse.up();
    await expect(address).toBeVisible();
    const up = await selected();
    expect(up).toMatch(passage);
    expect(up).not.toContain("https://");
    await page.mouse.move(0, 0);
    await expect(address).toBeHidden();
    expect(await selected()).toBe(up);

    await page.evaluate(() => document.getSelection()?.removeAllRanges());
    await page.mouse.move(site.x, site.y);
    await expect(address).toBeVisible();
    await page.mouse.down();
    await page.mouse.move(under.x, under.y, { steps: 8 });
    await page.mouse.up();
    const down = await selected();
    expect(down).toMatch(passage);
    expect(down).not.toContain("https://");
  },
);

// Probe, not for merging (ADE-761): when does the page move after the focus, at once or later?
test(
  "probe: the place of the reply at the focus of the log and after it",
  { tag: "@webkit" },
  async ({ page }) => {
    const long = `https://destination.example/reports?steps=${"step-".repeat(80)}end`;
    const dialogue = await openDialogue(page, "ru", 390, [
      {
        text: `Правка готова: [отчёт о проверке](${long}) лежит рядом с ней.\n\nПод ссылкой идут строки ответа, которые читают дальше.\n\nПоследний абзац этого ответа.`,
      },
      nextReply,
    ]);
    const link = dialogue.getByRole("link", {
      name: "отчёт о проверке",
      exact: true,
    });
    const opened = (await places(dialogue))[0]?.y;
    await link.scrollIntoViewIfNeeded();
    const revealed = (await places(dialogue))[0]?.y;
    const seen = await dialogue
      .getByRole("log")
      .evaluate(async (log: HTMLElement) => {
        const y = () =>
          log.querySelector(".dialogue-message")!.getBoundingClientRect().y;
        const before = y();
        log.focus();
        const atOnce = y();
        await new Promise((done) => setTimeout(done, 0));
        const nextTask = y();
        await new Promise((done) => setTimeout(done, 500));
        return { before, atOnce, nextTask, settled: y() };
      });
    await page.keyboard.press("Tab");
    await expect(link).toBeFocused();
    const tabbed = (await places(dialogue))[0]?.y;
    const all = { opened, revealed, ...seen, tabbed };
    console.log(`ADE-761 probe ${JSON.stringify(all)}`);
    expect(all, "the values are the result").toEqual({});
  },
);
