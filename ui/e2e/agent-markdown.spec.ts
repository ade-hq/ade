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
const image = "![chart](https://destination.example/chart.png)";
const unsafe = [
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
    `${html} ${image}`,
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
  const row = `| core | ${text.wideCell} | ${longPath} | core | ${text.state} | ${text.wideCell} |`;
  return [
    `## ${text.wideTitle}`,
    `| ${text.wideHeader.join(" | ")} |\n|${" --- |".repeat(6)}\n${`${row}\n`.repeat(3)}| ${longWord} | 1 | 2 | 3 | 4 | 5 |`,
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
  if (width === 1024)
    // Show the desktop rail beside the content, as in the other captures.
    await page.addStyleTag({
      content: `
        .workspace { grid-template-columns: var(--sections-width) minmax(0, 1fr); }
        .sections { grid-row: 2; grid-column: 1; display: flex; }
        .shell { grid-row: 2; grid-column: 2; }
        .topbar-menu { display: none; }
      `,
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

/** Words of the text, outside code blocks, that break between two letters. */
function brokenWords(view: Locator): Promise<string[]> {
  return view.evaluate((element) => {
    const found: string[] = [];
    const walker = document.createTreeWalker(element, NodeFilter.SHOW_TEXT);
    while (walker.nextNode()) {
      const node = walker.currentNode;
      if (node.parentElement?.closest("pre")) continue;
      for (const word of (node.textContent ?? "").matchAll(/\p{L}+/gu)) {
        if (word[0].length > 60) continue;
        const range = new Range();
        range.setStart(node, word.index);
        range.setEnd(node, word.index + word[0].length);
        const tops = [...range.getClientRects()].map((rect) => rect.top);
        if (tops.length && Math.max(...tops) - Math.min(...tops) > 4)
          found.push(word[0]);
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
async function expectSafe(view: Locator, heading: 5 | 6) {
  expect(await widened(view)).toEqual([]);
  expect(await brokenWords(view)).toEqual([]);
  // Raw HTML and images are text; the only addresses are HTTP(S).
  await expect(view.locator("[data-fixture-html], img, script")).toHaveCount(0);
  for (const source of [html, image, htmlBlock, ...unsafe])
    await expect.poll(() => view.textContent()).toContain(source);
  const addresses = await view
    .locator("a")
    .evaluateAll((links) => links.map((link) => link.getAttribute("href")));
  expect(addresses).toEqual([guide, guide]);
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
        const dialogue = await openDialogue(page, locale, width, [
          { text: everything(locale) },
        ]);
        const reply = dialogue.locator(".markdown");
        await expectSafe(reply, 6);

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
        // The nested block copies the tabs that the list's indent came before.
        const block = reply.locator('.output-row[data-kind="code"]');
        await expect
          .poll(() => block.locator("pre code").textContent())
          .toBe(makefile);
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
        expect(errors).toEqual([]);
      });

      test("a wide table, long code and a cut fence stay inside", async ({
        page,
      }, info) => {
        const dialogue = await openDialogue(page, locale, width, [
          { text: wide(locale), truncated: true },
        ]);
        const reply = dialogue.locator(".markdown");
        expect(await widened(reply)).toEqual([]);
        expect(await brokenWords(reply)).toEqual([]);
        // The table scrolls in its own box, by keyboard too.
        const table = reply.getByRole("region", {
          name: text.table,
          exact: true,
        });
        expect(
          await table.evaluate((box) => box.scrollWidth > box.clientWidth),
        ).toBe(true);
        await table.focus();
        await page.keyboard.press("ArrowRight");
        await expect
          .poll(() => table.evaluate((box) => box.scrollLeft))
          .toBeGreaterThan(0);
        await table.evaluate((box) => {
          box.scrollLeft = 0;
          box.blur();
        });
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
        await partial.scrollIntoViewIfNeeded();
        await shot(page, { path: info.outputPath(name("wide-end")) });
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
        await expectSafe(report, 5);
        await expect(report.getByRole("table")).toHaveCount(2);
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
        await expectSafe(description, 6);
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
        await paint("\x1b[1;5HY");
        await expect(line).toHaveText(wideSign.line.replace("X", "Y"));
      });

      const name = (view: string) => `ade-434-${view}-${locale}-${width}.png`;
    });
  }
}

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
