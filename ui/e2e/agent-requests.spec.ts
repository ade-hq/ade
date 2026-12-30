// ADE-467: a request over the size its status carries is allowed once the
// person has all of it, and the agent's question is answered with its choices
// or in the person's own words.
import { expect, test, type Locator, type Page } from "@playwright/test";
import {
  addControlCore,
  agentTerminal,
  controlRequests,
  waitingCore,
  type WholeInput,
} from "./support/control-core";
import { shot } from "./support/core-build";
import { everythingWaits } from "./support/waiting-core";

const languages = ["ru", "en"] as const;
type Language = (typeof languages)[number];

const labels = {
  ru: {
    showWhole: "Показать целиком",
    requestWhole: "Показать запрос целиком",
    less: "Свернуть запрос",
    allow: "Разрешить один раз",
    deny: "Отклонить",
    answer: "Ответить",
    own: "Свой ответ",
    ownTo: (question: string) => `Свой ответ на вопрос «${question}»`,
    size: (size: string) => `Размер запроса: ${size}`,
    start: (size: string) => `Показано только начало, всего ${size}`,
    kilobytes: "КБ",
    openFirst: "Чтобы разрешить запрос, сначала откройте его целиком.",
    failed:
      "Не удалось загрузить запрос целиком. Нажмите «Показать целиком», чтобы продолжить.",
    limit:
      "Запрос больше 1 МБ, поэтому разрешить его здесь нельзя. Отклоните его и попросите агента сделать это по частям.",
    outside: "Команда выполнится вне песочницы Claude Code.",
    changed: "Состояние изменилось. Проверьте текущий запрос.",
    several: "Можно выбрать несколько вариантов.",
    answerAll:
      "Ответьте на каждый вопрос: выберите вариант или напишите свой ответ.",
    openDialogue: "Открыть диалог",
    overLimit: "1,1 МБ",
    asksPermission: "Агент: нужно ваше разрешение",
    asksAnswer: "Агент ждёт вашего ответа",
    counts: [
      "· пробелов: 1, ↵ переносов строки: 2",
      "→ табуляций: 1, ↵ переносов строки: 2",
    ],
  },
  en: {
    showWhole: "Show in full",
    requestWhole: "Show the whole request",
    less: "Hide the whole request",
    allow: "Allow once",
    deny: "Deny",
    answer: "Answer",
    own: "Your own answer",
    ownTo: (question: string) => `Your own answer to “${question}”`,
    size: (size: string) => `Request size: ${size}`,
    start: (size: string) => `Only the start is shown, ${size} in all`,
    kilobytes: "KB",
    openFirst: "To allow the request, open it in full first.",
    failed:
      "The whole request could not be loaded. Press “Show in full” to continue.",
    limit:
      "The request is over 1 MB, so it cannot be allowed here. Deny it and ask the agent to do this in parts.",
    outside: "The command will run outside Claude Code’s sandbox.",
    changed: "The session changed. Check the current request.",
    several: "You can choose more than one.",
    answerAll:
      "Answer every question: choose an option or write your own answer.",
    openDialogue: "Open dialogue",
    overLimit: "1.1 MB",
    counts: ["· spaces: 1, ↵ line breaks: 2", "→ tabs: 1, ↵ line breaks: 2"],
  },
};

const bytesOf = (text: string) => new TextEncoder().encode(text).length;

/** The start of a text within `limit` bytes, as the core cuts it. */
function start(text: string, limit: number) {
  const bytes = new TextEncoder().encode(text);
  let end = Math.min(limit, bytes.length);
  while (((bytes[end] ?? 0) & 0xc0) === 0x80) end--;
  return new TextDecoder().decode(bytes.subarray(0, end));
}

type Input = Record<string, string | boolean | object>;

/** The page with one request, as the core describes it (adapters.md 13.6). */
function asks(tool: string, input: Input, whole: Partial<WholeInput> = {}) {
  const setup = everythingWaits();
  const text = JSON.stringify(input);
  const bytes = bytesOf(text);
  const cut = bytes > 16_384;
  const question = tool === "AskUserQuestion";
  Object.assign(setup.waiting, { proposals: [], questions: [], tasks: [] });
  setup.approvals = [];
  setup.waiting.permissions[agentTerminal] = {
    request_id: "request-1",
    tool,
    input: start(text, 16_384),
    can_allow: !cut && !question,
    input_bytes: bytes,
    ...(question
      ? { allow_after: "answers" as const }
      : cut && bytes <= 1_048_576
        ? { allow_after: "whole" as const }
        : {}),
    ...(cut && {
      fields: Object.entries(input).map(([name, value]) => {
        const field = typeof value === "string" ? value : JSON.stringify(value);
        return { name, text: start(field, 1024), bytes: bytesOf(field) };
      }),
    }),
  };
  if (cut)
    setup.waiting.wholeInputs = {
      [agentTerminal]: { text, partBytes: 10_001, ...whole },
    };
  return { setup, bytes };
}

async function visit(
  page: Page,
  setup: ReturnType<typeof everythingWaits>,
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
  await page.addInitScript(
    (value) => localStorage.setItem("ade.ui.language.v1", value),
    language,
  );
  await page.goto("/?section=overview");
  await expect(page.locator("[data-ui-ready]")).toBeVisible();
}

/** The page with the request's row opened. */
async function open(...visited: Parameters<typeof visit>) {
  await visit(...visited);
  const asked = row(visited[0]);
  await asked.getByRole("button").first().click();
  const request = asked.locator(".managed-approval");
  await expect(request).toBeVisible();
  return request;
}

const row = (page: Page) => page.locator(`[data-waiting="${agentTerminal}"]`);
const press = (request: Locator, name: string) =>
  request.getByRole("button", { name, exact: true });

/** What the page sent as the person's decision. */
const sent = async (page: Page) =>
  (await controlRequests(page))
    .filter(({ op }) => op === "dialogue.turn")
    .map(({ args }) => args.action);

const line = {
  ru: "Заметка о сверке платежей за прошлую неделю.",
  en: "A note about the payments checked last week.",
};
const longNote = (language: Language) =>
  Array.from(
    { length: 420 },
    (_, index) => `${String(index + 1)}. ${line[language]}`,
  ).join("\n");
const longCommand = Array.from(
  { length: 260 },
  (_, index) =>
    `npm run build -- --filter "packages/part-${String(index + 1)}" --mode production`,
).join(" && \\\n");

const single = {
  ru: {
    question: "Какой платёжный сервис подключить к форме?",
    header: "Сервис",
    multiSelect: false,
    options: [
      { label: "Northbank", description: "Только карты" },
      { label: "Paylane", description: "Карты и переводы" },
    ],
  },
  en: {
    question: "Which payment provider should the form use?",
    header: "Provider",
    multiSelect: false,
    options: [
      { label: "Northbank", description: "Cards only" },
      { label: "Paylane", description: "Cards and transfers" },
    ],
  },
};
const several = {
  ru: {
    question: "Какие поля нужны в форме?",
    header: "Поля",
    multiSelect: true,
    options: [
      { label: "Имя на карте", description: "Как на самой карте" },
      { label: "Почта", description: "Для чека" },
      { label: "Телефон", description: "Для подтверждения" },
    ],
  },
  en: {
    question: "Which fields does the form need?",
    header: "Fields",
    multiSelect: true,
    options: [
      { label: "Name on card", description: "As on the card itself" },
      { label: "Email", description: "For the receipt" },
      { label: "Phone", description: "For the confirmation" },
    ],
  },
};

for (const width of [390, 1440]) {
  for (const language of languages) {
    const text = labels[language];
    const at = `${language}-${String(width)}`;
    const frame = async (
      page: Page,
      info: { outputPath(name: string): string },
      kind: string,
    ) => {
      await expect(
        page.locator('.section-count[data-state="loading"]'),
      ).toHaveCount(0);
      await page.evaluate(() => document.fonts.ready);
      expect(
        await page.evaluate(() => document.documentElement.scrollWidth),
      ).toBeLessThanOrEqual(width);
      await shot(page, {
        path: info.outputPath(`ade-467-${kind}-${at}.png`),
        animations: "disabled",
        fullPage: true,
      });
    };

    test(`a large request is allowed after it was shown whole, ${at}`, async ({
      page,
    }, info) => {
      const content = longNote(language);
      const { setup, bytes } = asks("Write", {
        content,
        file_path: "notes/payments.md",
      });
      const request = await open(page, setup, width, language);
      await expect(request.locator("pre")).toHaveText(["notes/payments.md"]);
      await expect(request).toContainText(
        new RegExp(text.size(`[\\d.,]+ ${text.kilobytes}`)),
      );
      await expect(request).toContainText(text.openFirst);
      await expect(press(request, text.allow)).toHaveCount(0);
      await expect(press(request, text.deny)).toBeEnabled();
      await frame(page, info, "large");

      await press(request, text.showWhole).click();
      await expect(request.locator("pre")).toHaveCount(2);
      expect(await request.locator("pre").last().textContent()).toBe(content);
      await expect(request).not.toContainText(text.openFirst);
      await frame(page, info, "large-whole");

      // Folded again, it stays a request the person has seen.
      await press(request, text.less).click();
      await expect(request.locator("pre")).toHaveCount(1);
      await press(request, text.allow).click();
      await expect(row(page)).toHaveCount(0);
      expect(await sent(page)).toEqual([
        { kind: "allow", request_id: "request-1", input_bytes: bytes },
      ]);
    });

    test(`a large command says that it is cut and leaves the sandbox, ${at}`, async ({
      page,
    }, info) => {
      const { setup } = asks("Bash", {
        command: longCommand,
        dangerouslyDisableSandbox: true,
      });
      const request = await open(page, setup, width, language);
      await expect(request.locator(".managed-approval-outside")).toHaveText(
        text.outside,
      );
      await expect(request.locator(".managed-approval-start")).toHaveText(
        new RegExp(`^${text.start(`[\\d.,]+ ${text.kilobytes}`)}$`),
      );
      await frame(page, info, "large-command");
      await press(request, text.showWhole).click();
      await expect(press(request, text.allow)).toBeVisible();
      expect(await request.locator("pre").first().textContent()).toBe(
        longCommand,
      );
      await expect(request.locator(".managed-approval-start")).toHaveCount(0);
      await expect(request.locator(".managed-approval-outside")).toHaveCount(1);
    });

    test(`a request over the upper limit can only be denied, ${at}`, async ({
      page,
    }, info) => {
      const { setup } = asks("Write", {
        content: "a".repeat(1_048_576),
        file_path: "export.csv",
      });
      const request = await open(page, setup, width, language);
      await expect(request.locator(".managed-approval-refusal")).toHaveText(
        text.limit,
      );
      await expect(request.locator(".managed-approval-size")).toHaveText(
        text.size(text.overLimit),
      );
      await expect(request.locator("pre")).toHaveText(["export.csv"]);
      await expect(press(request, text.showWhole)).toHaveCount(0);
      await expect(press(request, text.allow)).toHaveCount(0);
      await frame(page, info, "limit");
      await press(request, text.deny).click();
      await expect(row(page)).toHaveCount(0);
      expect(await sent(page)).toEqual([
        { kind: "decide", request_id: "request-1", allow: false },
      ]);
    });

    test(`a request that came in part is not allowed and goes on, ${at}`, async ({
      page,
    }, info) => {
      const content = longNote(language);
      const { setup } = asks(
        "Write",
        { content, file_path: "notes/payments.md" },
        { stopAfter: 10_000 },
      );
      const request = await open(page, setup, width, language);
      await press(request, text.showWhole).click();
      await expect(request.getByRole("status")).toHaveText(text.failed);
      await expect(press(request, text.allow)).toHaveCount(0);
      await expect(request.locator("pre")).toHaveCount(1);
      await frame(page, info, "partial");
      await waitingCore(page, "recover");
      await press(request, text.showWhole).click();
      await expect(press(request, text.allow)).toBeVisible();
      await expect(request.getByRole("status")).toHaveText("");
      expect(await request.locator("pre").last().textContent()).toBe(content);
    });

    test(`a question with one choice is answered, ${at}`, async ({
      page,
    }, info) => {
      const question = single[language];
      const { setup, bytes } = asks("AskUserQuestion", {
        questions: [question],
      });
      const request = await open(page, setup, width, language);
      await expect(request.locator("legend")).toContainText(question.question);
      await expect(request.locator("pre")).toHaveCount(0);
      await expect(request.getByRole("radio")).toHaveCount(3);
      await expect(request).toContainText("Paylane");
      await expect(request).toContainText(question.options[1]!.description);
      await expect(press(request, text.answer)).toBeDisabled();
      await expect(request).toContainText(text.answerAll);
      await request.getByRole("radio").nth(0).check();
      await request.getByRole("radio").nth(1).check();
      await expect(request.getByRole("radio").nth(0)).not.toBeChecked();
      await expect(request).not.toContainText(text.answerAll);
      await frame(page, info, "question-one");
      await press(request, text.answer).click();
      await expect(row(page)).toHaveCount(0);
      expect(await sent(page)).toEqual([
        {
          kind: "allow",
          request_id: "request-1",
          input_bytes: bytes,
          answers: [{ choices: [1] }],
        },
      ]);
    });

    // What neither a width nor a language changes runs once.
    if (language === "ru" && width === 390)
      test(
        `a row says whether it asks or needs a permission, ${at}`,
        { tag: "@nightly-webkit" },
        async ({ page }) => {
          const { setup } = asks("AskUserQuestion", {
            questions: [single[language]],
          });
          await visit(page, setup, width, language);
          const title = row(page).locator(".waiting-title");
          await expect(title).toHaveText(labels.ru.asksAnswer);
          await row(page).getByRole("button").first().click();
          await expect(row(page).getByRole("radio")).toHaveCount(3);
          await expect(title).toHaveText(labels.ru.asksAnswer);
          // The next request of the same tab is another wait of it.
          await waitingCore(page, "next", agentTerminal);
          await expect(row(page).locator(".managed-approval pre")).toHaveText([
            "npm test",
          ]);
          await expect(title).toHaveText(labels.ru.asksPermission);
        },
      );

    test(`a question with several choices is answered, ${at}`, async ({
      page,
    }, info) => {
      const { setup } = asks("AskUserQuestion", {
        questions: [several[language]],
      });
      const request = await open(page, setup, width, language);
      await expect(request).toContainText(text.several);
      await request.getByRole("checkbox").nth(2).check();
      await request.getByRole("checkbox").nth(0).check();
      await frame(page, info, "question-several");
      await press(request, text.answer).click();
      await expect(row(page)).toHaveCount(0);
      expect(await sent(page)).toMatchObject([
        { kind: "allow", answers: [{ choices: [0, 2] }] },
      ]);
    });

    test(`several questions wait for every answer, one in own words, ${at}`, async ({
      page,
    }, info) => {
      const { setup } = asks("AskUserQuestion", {
        questions: [single[language], several[language]],
      });
      const request = await open(page, setup, width, language);
      await request.getByRole("checkbox").nth(1).check();
      await expect(press(request, text.answer)).toBeDisabled();
      await request.getByRole("radio", { name: text.own }).check();
      const words = request.getByRole("textbox", {
        name: text.ownTo(single[language].question),
      });
      await expect(press(request, text.answer)).toBeDisabled();
      await words.fill("  Paylane, sandbox  ");
      await frame(page, info, "question-two");
      await press(request, text.answer).click();
      await expect(row(page)).toHaveCount(0);
      expect(await sent(page)).toMatchObject([
        {
          kind: "allow",
          answers: [{ choices: [], own: "Paylane, sandbox" }, { choices: [1] }],
        },
      ]);
    });

    test(`a command outside the sandbox says so, ${at}`, async ({
      page,
    }, info) => {
      const { setup } = asks("Bash", {
        command: "npm run build",
        dangerouslyDisableSandbox: true,
      });
      const request = await open(page, setup, width, language);
      await expect(request.locator(".managed-approval-outside")).toHaveText(
        text.outside,
      );
      await frame(page, info, "sandbox");
    });

    test(`an edit of blanks shows which blanks, ${at}`, async ({
      page,
    }, info) => {
      const { setup } = asks("Edit", {
        file_path: "notes.md",
        new_string: "\t\n\n",
        old_string: " \n\n",
      });
      const request = await open(page, setup, width, language);
      await press(request, text.requestWhole).click();
      await expect(request.locator(".managed-approval-signs")).toHaveText([
        "·↵↵",
        "→↵↵",
      ]);
      await expect(request.locator(".managed-approval-counts")).toHaveText(
        text.counts,
      );
      await frame(page, info, "blanks");
    });
  }
}

test(
  "a command within the sandbox, or silent about it, says nothing",
  { tag: "@nightly-webkit" },
  async ({ page }) => {
    const { setup } = asks("Bash", {
      command: "npm run build",
      dangerouslyDisableSandbox: false,
    });
    const request = await open(page, setup, 1440, "ru");
    await expect(request.locator("pre")).toHaveText(["npm run build"]);
    await expect(request.locator(".managed-approval-outside")).toHaveCount(0);
  },
);

test(
  "a command without the flag says nothing about the sandbox",
  { tag: "@nightly-webkit" },
  async ({ page }) => {
    const { setup } = asks("Bash", { command: "npm run build" });
    const request = await open(page, setup, 1440, "ru");
    await expect(request.locator("pre")).toHaveText(["npm run build"]);
    await expect(request.locator(".managed-approval-outside")).toHaveCount(0);
  },
);

test(
  "a request answered elsewhere leaves while its text is loading",
  { tag: "@nightly-webkit" },
  async ({ page }) => {
    const { setup } = asks(
      "Write",
      { content: longNote("ru"), file_path: "notes/payments.md" },
      { stopAfter: 10_000, stop: "hold" },
    );
    const request = await open(page, setup, 390, "ru");
    await press(request, labels.ru.showWhole).click();
    await expect(request.getByRole("status")).toContainText("Загружаем запрос");
    await expect(press(request, labels.ru.deny)).toBeEnabled();
    await waitingCore(page, "answer", agentTerminal);
    await expect(row(page)).toHaveCount(0);
    expect(await sent(page)).toEqual([]);
  },
);

test(
  "an allow of a request that ended a moment before says so",
  { tag: "@nightly-webkit" },
  async ({ page }) => {
    const { setup } = asks("Write", {
      content: longNote("ru"),
      file_path: "notes/payments.md",
    });
    setup.waiting.endedOnAllow = true;
    const request = await open(page, setup, 1440, "ru");
    await press(request, labels.ru.showWhole).click();
    await press(request, labels.ru.allow).click();
    await expect(row(page).getByRole("alert")).toHaveText(labels.ru.changed);
    await expect(request).toHaveCount(0);
  },
);

test("a half-given answer goes along into the dialogue, and Enter sends nothing", async ({
  page,
}) => {
  const { setup } = asks("AskUserQuestion", {
    questions: [single.ru, several.ru],
  });
  const request = await open(page, setup, 1440, "ru");
  await request.getByRole("radio", { name: labels.ru.own }).check();
  await request.getByRole("textbox").fill("Paylane");
  await row(page)
    .getByRole("button", { name: labels.ru.openDialogue, exact: true })
    .click();
  const composer = page.locator(".managed-composer");
  const card = composer.locator(".managed-approval");
  await expect(card.getByRole("radio", { name: labels.ru.own })).toBeChecked();
  await expect(card.getByRole("textbox")).toHaveValue("Paylane");
  await composer.getByLabel("Сообщение агенту").fill("Черновик");
  await card.getByRole("checkbox").nth(1).check();
  await card.getByRole("checkbox").nth(1).press("Enter");
  await expect(composer.getByLabel("Сообщение агенту")).toHaveValue("Черновик");
  await press(card, labels.ru.answer).click();
  await expect(card).toHaveCount(0);
  expect(await sent(page)).toMatchObject([
    {
      kind: "allow",
      answers: [{ choices: [], own: "Paylane" }, { choices: [1] }],
    },
  ]);
});

// ADE-1190. Disposable on 011477c78. One hosted browser job, no sharding:
// bash scripts/browser-e2e.sh ui/e2e/agent-requests.spec.ts --project=webkit \
//   --grep 'a large command says that it is cut and leaves the sandbox, ru-1440$' \
//   --workers=4 --repeat-each=400 --retries=0
// Upload artifacts/browser/**/ade-1190-*.json even on failure. Count rounds
// 0..399 by arm (200 each), including failed rounds. Keep the original click.
const probeTitle =
  "a large command says that it is cut and leaves the sandbox, ru-1440";
type Sample = {
  kind: "init" | "frame" | "timer" | "pointerdown" | "click";
  ms: number;
  gapMs?: number;
  sinceFrameMs?: number;
  node?: number | null;
  box?: number[] | null;
};
type Trace = {
  arm: "frames" | "timer";
  start: number;
  events: { receivedMs: number; sample: Sample }[];
};
const traces = new WeakMap<Page, Trace>();

test.beforeEach(async ({ page }, info) => {
  if (info.project.name !== "webkit" || info.title !== probeTitle) return;
  const trace: Trace = {
    arm: info.repeatEachIndex % 2 === 0 ? "frames" : "timer",
    start: performance.now(),
    events: [],
  };
  traces.set(page, trace);
  // Keep samples in the worker. A page that stalls need not answer at teardown.
  const prefix = "ADE1190 ";
  page.on("console", (message) => {
    const text = message.text();
    if (!text.startsWith(prefix)) return;
    trace.events.push({
      receivedMs: performance.now() - trace.start,
      sample: JSON.parse(text.slice(prefix.length)) as Sample,
    });
  });
  await page.addInitScript(
    ({ id, prefix, arm }) => {
      if (window !== window.top) return;
      const selector = `[data-waiting="${id}"] button`;
      const ids = new WeakMap<Element, number>();
      let next = 0;
      const identify = (button: Element) => {
        if (!ids.has(button)) ids.set(button, ++next);
        return ids.get(button);
      };
      const emit = (data: object) => {
        console.debug(prefix + JSON.stringify(data));
      };
      const start = performance.now();
      let lastFrame = start;
      let lastTimer = start;
      let previous: number | null = null;
      const sample = (kind: "timer" | "frame", rafMs?: number) => {
        const ms = performance.now();
        const gapMs = ms - (kind === "frame" ? lastFrame : lastTimer);
        if (kind === "frame") lastFrame = ms;
        else lastTimer = ms;
        const button = document.querySelector<HTMLButtonElement>(selector);
        const node = button ? (identify(button) ?? null) : null;
        const box = button?.getBoundingClientRect();
        emit({
          kind,
          ms,
          rafMs,
          gapMs,
          sinceFrameMs: arm === "frames" ? ms - lastFrame : undefined,
          visiblePage: !document.hidden,
          ready: !!document.querySelector("[data-ui-ready]"),
          node,
          same: node === null || previous === null ? null : node === previous,
          box: box ? [box.x, box.y, box.width, box.height] : null,
          disabled: button?.disabled,
          expanded: button?.getAttribute("aria-expanded"),
        });
        previous = node;
      };
      emit({ kind: "init", ms: start, origin: performance.timeOrigin });
      if (arm === "frames") {
        const frame = (rafMs: number) => {
          sample("frame", rafMs);
          requestAnimationFrame(frame);
        };
        requestAnimationFrame(frame);
      }
      setInterval(() => sample("timer"), 250);
      for (const kind of ["pointerdown", "click"]) {
        document.addEventListener(
          kind,
          (event) => {
            const target = event.target;
            const button =
              target instanceof Element && target.closest("button");
            if (button && button.matches(selector)) {
              emit({ kind, ms: performance.now(), node: identify(button) });
            }
          },
          true,
        );
      }
    },
    { id: agentTerminal, prefix, arm: trace.arm },
  );
});

test.afterEach(async ({ page }, info) => {
  const trace = traces.get(page);
  if (!trace) return;
  const endMs = performance.now() - trace.start;
  const round = info.repeatEachIndex;
  const counts = {
    init: 0,
    frame: 0,
    timer: 0,
    pointerdown: 0,
    click: 0,
    gaps: 0,
    replacements: 0,
    disappearances: 0,
    moves: 0,
  };
  let lastNode: number | undefined;
  let present = false;
  let lastBox: string | undefined;
  let maxGapMs = 0;
  let maxFrameSilenceMs = 0;
  const tick = trace.arm === "frames" ? "frame" : "timer";
  let lastTick = 0;
  for (const { sample, receivedMs } of trace.events) {
    counts[sample.kind]++;
    if (sample.kind === "init" || sample.kind === tick) {
      lastTick = receivedMs;
    }
    if (sample.gapMs !== undefined) {
      // A 250 ms timer is late by 100 ms at 350 ms. A frame gap is raw.
      const gap = sample.gapMs - (sample.kind === "timer" ? 250 : 0);
      maxGapMs = Math.max(maxGapMs, gap);
      if (gap >= 100) counts.gaps++;
    }
    maxFrameSilenceMs = Math.max(maxFrameSilenceMs, sample.sinceFrameMs ?? 0);
    if (sample.node === null) {
      if (present) counts.disappearances++;
      present = false;
    } else if (sample.node !== undefined) {
      if (lastNode !== undefined && lastNode !== sample.node)
        counts.replacements++;
      lastNode = sample.node;
      present = true;
    }
    if (sample.box) {
      const box = JSON.stringify(sample.box);
      if (lastBox !== undefined && box !== lastBox) counts.moves++;
      lastBox = box;
    }
  }
  // The last gap may have no closing frame. Worker receipt time is an
  // independent clock, not proof of a rendering stall.
  const tailMs = endMs - lastTick;
  const keep =
    info.status !== "passed" ||
    counts.init !== 1 ||
    maxFrameSilenceMs >= 100 ||
    counts.gaps + counts.replacements + counts.moves + counts.disappearances >
      0 ||
    tailMs >= (trace.arm === "frames" ? 100 : 350);
  const body = JSON.stringify({
    id: info.testId,
    title: info.title,
    round,
    arm: trace.arm,
    worker: info.workerIndex,
    slot: info.parallelIndex,
    retry: info.retry,
    status: info.status,
    endMs,
    counts,
    maxGapMs,
    maxFrameSilenceMs: trace.arm === "frames" ? maxFrameSilenceMs : undefined,
    tailMs,
    events: keep ? trace.events : undefined,
  });
  const { writeFile } = await import("node:fs/promises");
  await writeFile(
    info.outputPath(`ade-1190-${trace.arm}-${round}.json`),
    body + "\n",
  );
});
