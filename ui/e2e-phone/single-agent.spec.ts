// ADE-65 (S2-4): single-agent mode against a real core (ui/e2e-phone/core.mjs)
// with one Claude Code account and the stand-in for Claude Code
// (fake-claude.mjs), which reports through ADE's real hooks. The owner opens
// the project and presses one button; the agent's tab starts and shows
// waiting for you, working, waiting again with the run's tokens. A second
// role is unavailable and the Overview shows the mode without a link on
// this core without role control. The actions that stop a working agent ask
// first while it works (ADE-58 N2), bound to the run they were asked about
// (review B1). Screens at 1440 and 390 px.
//
// The tests run in order on one core and one agent, and each pairs this
// browser anew. The first four follow the start; from the fifth on, each
// brings the agent mid-turn itself, so one red check does not decide the next.
import { readFileSync } from "node:fs";
import {
  expect,
  test,
  type APIRequestContext,
  type Locator,
  type Page,
  type TestInfo,
} from "@playwright/test";

const restartSession = "Перезапустить ту же сессию";

const fixture = JSON.parse(readFileSync(".tmp/phone-e2e.json", "utf8")) as {
  origin: string;
  projectName: string;
  claudeAccount: string;
};

test.use({ locale: "ru-RU" });
test.describe.configure({ timeout: 90_000 });

/** Pairs anew and opens the project's «Обзор»; returns the agent's region. */
async function openAgent(
  page: Page,
  request: APIRequestContext,
): Promise<Locator> {
  const offer = await request.post("/_phone-e2e/offer");
  expect(offer.ok()).toBe(true);
  const { link } = (await offer.json()) as { link: string };
  await page.setViewportSize({ width: 1440, height: 900 });
  await page.goto(link);
  await expect(page).toHaveURL(`${fixture.origin}/`);
  await page
    .locator("#projects .project-item")
    .filter({ has: page.getByText(fixture.projectName, { exact: true }) })
    .click({ timeout: 20_000 });
  const agent = page.getByRole("region", { name: "Агент проекта" });
  await expect(agent).toBeVisible({ timeout: 20_000 });
  return agent;
}

/** The role tab's header inside the agent's region. */
const roleHeader = (agent: Locator) =>
  agent.getByRole("region", { name: "Agent", exact: true });

const roleState = (agent: Locator) =>
  roleHeader(agent).locator(".role-tab-state");

/** ADE-73: the header shows one action; the others are under «⋯». */
async function openMore(agent: Locator) {
  const more = roleHeader(agent).getByRole("button", { name: "Ещё действия" });
  if ((await more.getAttribute("aria-expanded")) !== "true") await more.click();
}

/** The area at desktop and phone widths, with nothing wider than the window. */
async function shots(page: Page, area: Locator, info: TestInfo, name: string) {
  await page.evaluate(() => document.fonts.ready);
  for (const [width, height] of [
    [1440, 900],
    [390, 844],
  ] as const) {
    await page.setViewportSize({ width, height });
    await expect
      .poll(() => page.evaluate(() => document.documentElement.scrollWidth))
      .toBeLessThanOrEqual(width);
    // A narrower terminal is refitted through the core before xterm redraws
    // it, and xterm draws nothing while it is out of view: bring it into
    // view, wait for its screen to fit the box, then for two frames.
    const screen = area.locator(".xterm-screen");
    if ((await screen.count()) > 0) {
      await screen.scrollIntoViewIfNeeded();
      await expect
        .poll(() =>
          screen.evaluate((element) => {
            const box = element.closest(".xterm")?.getBoundingClientRect();
            return box !== undefined &&
              element.getBoundingClientRect().width <= box.width
              ? "fits"
              : "wider";
          }),
        )
        .toBe("fits");
      await page.evaluate(
        () =>
          new Promise((done) =>
            requestAnimationFrame(() => requestAnimationFrame(done)),
          ),
      );
      await area.locator(".xterm").screenshot({
        path: info.outputPath(`${name}-${width}-terminal.png`),
        animations: "disabled",
      });
    }
    // Back to the top of the page, where the agent's panel starts: scrolled
    // down, the panel's top sits under the app bar. The terminal keeps the
    // frame it drew.
    await area.evaluate((element) => {
      for (let node = element.parentElement; node; node = node.parentElement)
        node.scrollTop = 0;
    });
    await area.screenshot({
      path: info.outputPath(`${name}-${width}.png`),
      animations: "disabled",
    });
  }
  await page.setViewportSize({ width: 1440, height: 900 });
}

/**
 * A line typed into the agent's terminal, as the owner types it. ADE-73: the
 * terminal is on «Терминалы», which «Диалог» opens; then back to «Обзор».
 */
async function typeLine(agent: Locator, line: string) {
  const page = agent.page();
  await roleHeader(agent)
    .getByRole("button", { name: "Диалог", exact: true })
    .click();
  const terminals = page.locator(".project-terminals");
  await expect(
    terminals.getByRole("button", { name: "Отключить" }),
  ).toBeVisible({
    timeout: 20_000,
  });
  await terminals.locator("textarea.xterm-helper-textarea").focus();
  await page.keyboard.type(line);
  await page.keyboard.press("Enter");
  await page.getByRole("tab", { name: "Обзор", exact: true }).click();
}

/** ADE-73: before its start the agent is one row; «Запустить» opens the form. */
async function openStart(agent: Locator) {
  const open = agent.locator(".single-agent-open");
  if ((await open.getAttribute("aria-expanded")) !== "true") await open.click();
}

test("the project shows its one agent and nothing of a team", async ({
  page,
  request,
}, info) => {
  const agent = await openAgent(page, request);
  await expect(page.getByRole("tab", { name: "Обзор" })).toHaveAttribute(
    "aria-selected",
    "true",
  );
  await expect(page.getByRole("tab", { name: "Worktree" })).toBeVisible();
  await expect(page.getByRole("tab", { name: "Задачи" })).toBeVisible();
  await expect(page.getByRole("tab", { name: "Агенты" })).toHaveCount(0);
  for (const block of ["pm", "waiting", "limits"])
    await expect(page.locator(`.ov [data-block="${block}"]`)).toHaveCount(0);
  await openStart(agent);

  // ADE-73: the native selects became the app's dropdowns, whose hidden
  // inputs carry the values the form sends.
  await expect(agent.locator('input[name="client"]')).toHaveValue(
    "claude_code",
  );
  await expect(agent.locator('input[name="account"]')).toHaveValue("");
  await expect(
    agent.getByRole("combobox", { name: "Аккаунт", exact: true }),
  ).toHaveText(`По порядку запуска: «${fixture.claudeAccount}»`);
  await expect(
    agent.getByRole("button", { name: "Запустить Claude Code", exact: true }),
  ).toBeEnabled();
  await shots(page, agent, info, "single-agent-start");
});

test("one button starts Claude Code, whose fresh session is not written yet", async ({
  page,
  request,
}) => {
  const agent = await openAgent(page, request);
  await openStart(agent);
  await agent
    .getByRole("button", { name: "Запустить Claude Code", exact: true })
    .click();
  await expect(roleState(agent)).toHaveText("Свободен", { timeout: 20_000 });
  await expect(roleHeader(agent)).toContainText(fixture.claudeAccount);
  // The unwritten session cannot be restarted. A new session is available.
  await openMore(agent);
  const header = roleHeader(agent);
  await expect(
    header.getByRole("button", { name: restartSession }),
  ).toBeDisabled();
  await expect(
    header.getByRole("button", { name: "Перезапустить с новой сессией" }),
  ).toBeEnabled();
});

test("the agent works, then waits for you, with this run's tokens", async ({
  page,
  request,
}, info) => {
  const agent = await openAgent(page, request);
  await typeLine(agent, "hello");
  await expect(roleState(agent)).toHaveText("Работает");
  await shots(page, agent, info, "single-agent-working");
  await typeLine(agent, "done");
  await expect(roleState(agent)).toHaveText("Свободен");
  // The stand-in's one response: 1,200 tokens in and 34 out.
  await expect(roleHeader(agent).getByText(/^1\s234$/)).toBeVisible();
});

// ADE-701: an older pairing page still ships its unread-dot rule.
// The app shows its own controls and the state beside them.
test("an older page's styles do not reach the app, and draw the pairing again", async ({
  page,
  request,
  browserName,
}, info) => {
  test.skip(browserName !== "webkit", "looks: the engine of the iPhone");
  let olderPages = 0;
  await page.route("**/assets/phone-*.css", async (route) => {
    const response = await route.fetch();
    olderPages += 1;
    await route.fulfill({
      response,
      body: `${await response.text()}
.unread-mail-mark {
  display: inline-block;
  flex: none;
  inline-size: 0.5rem;
  block-size: 0.5rem;
  margin-inline-start: var(--space-1);
  border-radius: 50%;
  background: var(--accent);
  vertical-align: middle;
}`,
    });
  });
  // The real core's terminals, each role's with one unread message.
  await page.route("**/ade_phone.js", async (route) => {
    const response = await route.fetch();
    await route.fulfill({
      response,
      body: `${await response.text()}
const receiveFrame = PhoneStream.prototype.receive_frame;
const decoder = new TextDecoder();
PhoneStream.prototype.receive_frame = async function (limit) {
  const body = await receiveFrame.call(this, limit);
  if (body[0] !== 0) return body;
  const frame = JSON.parse(decoder.decode(body.subarray(1)), (_key, value) =>
    value?.agent && value.generation
      ? { ...value, unread_mail: true, unread_mail_count: 1 }
      : value,
  );
  const payload = new TextEncoder().encode(JSON.stringify(frame));
  const marked = new Uint8Array(payload.length + 1);
  marked.set(payload, 1);
  return marked;
};`,
    });
  });
  const appStyles: string[] = [];
  page.on("request", (asked) => {
    const { pathname } = new URL(asked.url());
    if (pathname.endsWith("/app.css")) appStyles.push(pathname);
  });
  // Fonts are all that the app's stylesheet asks for.
  const missingFonts: string[] = [];
  page.on("response", (response) => {
    const { pathname } = new URL(response.url());
    if (pathname.endsWith(".woff2") && !response.ok())
      missingFonts.push(`${response.status()} ${pathname}`);
  });

  const agent = await openAgent(page, request);
  await page.setViewportSize({ width: 390, height: 844 });
  const letters = { name: "Письма", exact: true };
  const checkMenu = async (area: Locator) => {
    const more = roleHeader(area).getByRole("button", { name: "Ещё действия" });
    await openMore(area);
    await expect(
      roleHeader(area).getByRole("group", {
        name: "Ещё действия",
        exact: true,
      }),
    ).toBeVisible();
    await expect(
      area.getByRole("button", letters).or(area.getByRole("link", letters)),
    ).toHaveCount(0);
    await more.click();
  };
  await expect(roleHeader(agent)).toBeVisible();
  await checkMenu(agent);
  await page.getByRole("tab", { name: "Терминалы", exact: true }).click();
  const terminals = page.locator(".project-terminals");
  const header = roleHeader(terminals);
  await expect(header.locator(".unread-mail-mark")).toHaveCount(0);
  const detailsToggle = header.locator(".role-details > .more-menu-toggle");
  await expect(detailsToggle).toBeVisible();
  await expect(detailsToggle).toHaveAccessibleName("Об агенте, Свободен");
  await detailsToggle.click();
  const detailsState = header.locator(".role-details .role-tab-state");
  await expect(detailsState).toBeVisible();
  await expect(detailsState).toHaveText("Свободен");
  await detailsToggle.click();
  await checkMenu(terminals);
  const terminalView = page
    .getByRole("group", { name: "Что показать у роли" })
    .getByRole("button", { name: "Терминал", exact: true });
  await expect(terminalView).toBeVisible();
  // The page's fonts are off with its styles: the app has to bring its own.
  const faces = await page.evaluate(async () => {
    const all = [...document.fonts];
    await Promise.allSettled(all.map((face) => face.load()));
    const found = all.map(
      ({ family, status }) => `${family.replaceAll('"', "")}: ${status}`,
    );
    return [...new Set(found)].sort();
  });
  expect({ faces, missingFonts }, "the app's own fonts").toEqual({
    faces: [
      "ADE Terminal Icons: loaded",
      "ADE Terminal Symbols: loaded",
      "Inter: loaded",
      "JetBrains Mono: loaded",
    ],
    missingFonts: [],
  });
  await page.evaluate(() => document.fonts.ready.then(() => undefined));
  await page.screenshot({
    path: info.outputPath("ade-701-unread-ru-390.png"),
    animations: "disabled",
  });
  expect(olderPages, "the page came with the older rule").toBe(1);
  const { spill, gap } = await terminalView.evaluate((button) => {
    const range = document.createRange();
    range.selectNodeContents(button);
    const words = range.getBoundingClientRect();
    const plate = button.getBoundingClientRect();
    const state = document
      .querySelector(".project-terminals .role-details > .more-menu-toggle")!
      .getBoundingClientRect();
    return {
      spill: Math.max(
        plate.left - words.left,
        plate.top - words.top,
        words.right - plate.right,
        words.bottom - plate.bottom,
      ),
      gap: Math.max(
        state.left - plate.right,
        plate.left - state.right,
        state.top - plate.bottom,
        plate.top - state.bottom,
      ),
    };
  });
  expect(spill, "the words stay inside their button").toBeLessThanOrEqual(0.5);
  expect(gap, "the button and the state stand apart").toBeGreaterThanOrEqual(0);
  // A second request would leave the app without styles until its answer.
  expect(appStyles, "the app's styles are requested once").toHaveLength(1);

  const revoked = await request.post("/_phone-e2e/revoke");
  expect(revoked.ok()).toBe(true);
  // Only the page's own styles draw this screen.
  await expect(page.locator(".pairing-card")).toHaveCSS("display", "grid");
});

test("a paired phone without role control shows the mode without a team action", async ({
  page,
  request,
}) => {
  const agent = await openAgent(page, request);
  const header = roleHeader(agent);
  await openMore(agent);
  const menu = header.getByRole("group", { name: "Ещё действия" });
  await expect(
    menu.getByRole("button", { name: "Добавить агента" }),
  ).toHaveCount(0);
  await header.getByRole("button", { name: "Ещё действия" }).click();
  await expect(
    agent.getByText("Режим: один агент", { exact: true }),
  ).toBeVisible();
  await expect(
    agent
      .getByRole("link", { name: "Собрать команду", exact: true })
      .or(agent.getByRole("button", { name: "Собрать команду", exact: true })),
  ).toHaveCount(0);
  await page.getByRole("tab", { name: "Настройки", exact: true }).click();
  const settings = page.getByRole("tabpanel", { name: "Настройки" });
  await expect(settings).toBeVisible();
  await expect(
    settings.getByRole("combobox", { name: "Режим проекта", exact: true }),
  ).toHaveCount(0);
  await page.getByRole("tab", { name: "Обзор", exact: true }).click();
  await expect(
    agent.getByText("Режим: один агент", { exact: true }),
  ).toBeVisible();
  await expect(
    page.getByRole("tab", { name: "Агенты", exact: true }),
  ).toHaveCount(0);
});

/** Start a new generation, asking for a fresh session when Start would resume. */
async function startFresh(agent: Locator) {
  const header = roleHeader(agent);
  const fresh = header.getByRole("button", {
    name: "Перезапустить с новой сессией",
  });
  const start = header.getByRole("button", { name: "Запустить", exact: true });
  await ((await fresh.isVisible()) ? fresh : start).click();
}

/**
 * The agent mid-turn («Работает»), whatever an earlier test left: started if
 * there is none, a new session after a stop, then one line typed. It reads
 * the state the core reports, not its label, which a test of its own covers.
 */
async function workingAgent(
  page: Page,
  request: APIRequestContext,
): Promise<Locator> {
  const agent = await openAgent(page, request);
  const open = agent.locator(".single-agent-open");
  const state = roleState(agent);
  await expect(open.or(state)).toBeVisible({ timeout: 20_000 });
  if (await open.isVisible()) {
    await openStart(agent);
    await agent
      .getByRole("button", { name: "Запустить Claude Code", exact: true })
      .click();
  }
  await expect(state).toHaveAttribute(
    "data-state",
    /^(running|waiting_input|ended)$/,
    { timeout: 20_000 },
  );
  if ((await state.getAttribute("data-state")) === "ended") {
    await startFresh(agent);
    await expect(state).toHaveAttribute("data-state", "waiting_input", {
      timeout: 20_000,
    });
  }
  if ((await state.getAttribute("data-state")) === "waiting_input")
    await typeLine(agent, "hello");
  await expect(state).toHaveAttribute("data-state", "running", {
    timeout: 20_000,
  });
  return agent;
}

/** The agent tab's generation and process state, as the core's owner reads them. */
async function agentState(
  request: APIRequestContext,
): Promise<{ generation: number; state: string }> {
  const response = await request.post("/_phone-e2e/agent/state");
  expect(response.ok()).toBe(true);
  return (await response.json()) as { generation: number; state: string };
}

const question = (agent: Locator) =>
  roleHeader(agent).getByRole("group", { name: "Прервать работу агента?" });

test("restarting the current session stays a secondary action", async ({
  page,
  request,
}) => {
  const agent = await workingAgent(page, request);
  await openMore(agent);
  await expect(
    roleHeader(agent).getByRole("button", { name: restartSession }),
  ).toHaveClass("quiet");
});

test("«Остановить» asks first while the agent works", async ({
  page,
  request,
}, info) => {
  const agent = await workingAgent(page, request);
  const header = roleHeader(agent);
  const stop = header.getByRole("button", { name: "Остановить", exact: true });
  await stop.click();
  await expect(question(agent)).toContainText(
    "«Остановить» остановит агента, и его текущий ответ прервётся.",
  );
  await expect(
    question(agent).getByRole("button", { name: "Да, остановить" }),
  ).toBeFocused();
  await shots(page, agent, info, "single-agent-confirm");
  await question(agent).getByRole("button", { name: "Отмена" }).click();
  await expect(question(agent)).toHaveCount(0);
  await expect(roleState(agent)).toHaveAttribute("data-state", "running");

  await stop.click();
  await question(agent).getByRole("button", { name: "Да, остановить" }).click();
  await expect(roleState(agent)).toHaveText("Остановлен", { timeout: 20_000 });
  // A stopped agent starts again at once, in the same tab, without a question.
  const stopped = await agentState(request);
  await startFresh(agent);
  await expect(question(agent)).toHaveCount(0);
  await expect
    .poll(async () => (await agentState(request)).generation)
    .toBe(stopped.generation + 1);
  await expect(roleState(agent)).toHaveText("Свободен", { timeout: 20_000 });
  await shots(page, agent, info, "single-agent-waiting");
});

test("«Перезапустить с новой сессией» asks first while the agent works", async ({
  page,
  request,
}) => {
  const agent = await workingAgent(page, request);
  const fresh = roleHeader(agent).getByRole("button", {
    name: "Перезапустить с новой сессией",
  });
  await openMore(agent);
  await fresh.click();
  await expect(
    question(agent).getByRole("button", { name: "Отмена" }),
  ).toBeFocused();
  await expect(
    question(agent).getByText("Аккаунт может быть платным.", { exact: true }),
  ).toBeVisible();
  await page.keyboard.press("Escape");
  await expect(question(agent)).toHaveCount(0);
  await expect(roleState(agent)).toHaveAttribute("data-state", "running");

  const { generation } = await agentState(request);
  await openMore(agent);
  await fresh.click();
  await question(agent)
    .getByRole("button", { name: "Да, перезапустить с новой сессией" })
    .click();
  await expect
    .poll(async () => (await agentState(request)).generation, {
      timeout: 20_000,
    })
    .toBe(generation + 1);
  await expect(roleState(agent)).toHaveAttribute(
    "data-state",
    "waiting_input",
    {
      timeout: 20_000,
    },
  );
});

test("restarting the current session asks first while the agent works", async ({
  page,
  request,
}) => {
  const agent = await workingAgent(page, request);
  const resume = roleHeader(agent).getByRole("button", {
    name: restartSession,
  });
  await openMore(agent);
  await expect(resume).toBeEnabled({ timeout: 20_000 });
  await resume.click();
  await expect(question(agent)).toContainText(
    `«${restartSession}» остановит агента, и его текущий ответ прервётся.`,
  );
  await expect(
    question(agent).getByRole("button", { name: "Отмена" }),
  ).toBeFocused();
  await expect(
    question(agent).getByText("Аккаунт может быть платным.", { exact: true }),
  ).toBeVisible();
  // Confirming is not tried here: on CI the stopped run may keep its lease,
  // and Resume is then refused (adapters.md I4, ADE-58 N1).
  await question(agent).getByRole("button", { name: "Отмена" }).click();
  await expect(question(agent)).toHaveCount(0);
  await expect(roleState(agent)).toHaveAttribute("data-state", "running");
});

test("a question asked before a restart from another connection sends nothing", async ({
  page,
  request,
}, info) => {
  const agent = await workingAgent(page, request);
  const header = roleHeader(agent);
  await openMore(agent);
  await header
    .getByRole("button", { name: "Перезапустить с новой сессией" })
    .click();
  const yes = question(agent).getByRole("button", {
    name: "Да, перезапустить с новой сессией",
  });
  await expect(
    question(agent).getByRole("button", { name: "Отмена" }),
  ).toBeFocused();
  await expect(
    question(agent).getByText("Аккаунт может быть платным.", { exact: true }),
  ).toBeVisible();

  // The owner restarts the agent from the core's other connection.
  const restart = await request.post("/_phone-e2e/agent/restart");
  expect(restart.ok()).toBe(true);
  const { generation } = (await restart.json()) as { generation: number };
  // The page follows the newer run, which waits for you; the question stays.
  await expect(roleState(agent)).toHaveAttribute(
    "data-state",
    "waiting_input",
    {
      timeout: 20_000,
    },
  );
  await expect(yes).toBeVisible();

  await yes.click();
  await expect(question(agent)).toHaveCount(0);
  await expect(header.getByRole("status")).toHaveText(
    "Пока вопрос был открыт, агента перезапустили. Ничего не отправлено.",
  );
  await shots(page, agent, info, "single-agent-restarted");
  // Nothing was sent: the newer run is still the agent's, and it answers.
  await typeLine(agent, "hello");
  await expect(roleState(agent)).toHaveAttribute("data-state", "running");
  expect(await agentState(request)).toEqual({ generation, state: "running" });
});

test("a line typed on «Терминалы» reaches the agent whole when «Обзор» opens right after Enter", async ({
  page,
  request,
}) => {
  // ADE-73 review 2, B1: leaving «Терминалы» sends what the terminal already
  // accepted before it lets go of the stream. The rows are read as text.
  await page.addInitScript(() => (window.ADE_RENDERER = "dom"));
  const agent = await workingAgent(page, request);
  await typeLine(agent, "done");
  await expect(roleState(agent)).toHaveAttribute(
    "data-state",
    "waiting_input",
    {
      timeout: 20_000,
    },
  );
  // Long, so many keys are still queued for the core when «Обзор» opens:
  // typeLine clicks it right after Enter.
  const line = `ade73-whole-line-${"0123456789".repeat(8)}-end`;
  await typeLine(agent, line);
  // The agent took the line as a new prompt.
  await expect(roleState(agent)).toHaveAttribute("data-state", "running", {
    timeout: 20_000,
  });
  // All of it: the terminal echoed the whole line, then the agent answered.
  await page.getByRole("tab", { name: "Терминалы", exact: true }).click();
  await expect(page.locator(".project-terminals .xterm-rows")).toContainText(
    new RegExp(`${line}\\s*ADE65 working \\d+`),
    { timeout: 20_000 },
  );
});

test("stopping a full-screen role reveals its output only on demand", async ({
  page,
  request,
}) => {
  await page.addInitScript(() => {
    window.ADE_RENDERER = "dom";
  });
  const agent = await workingAgent(page, request);
  await typeLine(agent, "ade279-full-screen");
  await page.setViewportSize({ width: 390, height: 844 });
  await page.getByRole("tab", { name: "Терминалы", exact: true }).click();
  const terminals = page.locator(".project-terminals");
  await terminals
    .getByRole("button", { name: "Терминал", exact: true })
    .click();
  const header = roleHeader(terminals);
  const rows = terminals.locator(".xterm-rows");
  await expect(rows).toContainText("ADE279 full-screen fixture");
  await header.getByRole("button", { name: "Остановить", exact: true }).click();
  await question(terminals)
    .getByRole("button", { name: "Да, остановить" })
    .click();
  const card = terminals.locator(".role-view-terminal .stopped-role");
  const start = card.getByRole("button", { name: "Запустить", exact: true });
  await expect(start).toBeEnabled({ timeout: 20_000 });
  await expect(rows).toHaveCount(0);
  await expect(
    card.getByRole("status").filter({
      hasText: /^Агент остановлен в \d{2}:\d{2}$/,
    }),
  ).toBeVisible();
  await expect(terminals.getByText("ADE279 full-screen fixture")).toHaveCount(
    0,
  );

  await card.getByRole("button", { name: "Показать вывод" }).click();
  const transcript = terminals.getByRole("region", {
    name: "Запись терминала",
  });
  await expect(transcript).toContainText("ADE279 full-screen fixture");
  await expect(transcript).toContainText("ADE279 scrollback");
  await expect(terminals.locator(".xterm")).toHaveCount(0);

  await start.click();
  await expect(transcript).toHaveCount(0);
  await expect(rows).toContainText("ADE65 ready", { timeout: 20_000 });
  await expect(rows).not.toContainText("ADE279 full-screen fixture");

  await terminals.getByRole("textbox", { name: "Ввод в терминал" }).focus();
  await page.keyboard.type("ade279-exit");
  await page.keyboard.press("Enter");
  await expect(
    terminals.getByText("Агент завершился с ошибкой (код выхода 37)", {
      exact: true,
    }),
  ).toBeVisible({ timeout: 20_000 });
  await expect(rows).toHaveCount(0);
  await card.getByRole("button", { name: "Показать вывод" }).click();
  await expect(transcript).toContainText("ADE279 final output");
  await expect(transcript).not.toContainText("ADE279 full-screen fixture");
});
