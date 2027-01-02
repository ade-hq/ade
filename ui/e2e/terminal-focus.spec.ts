// ADE-506: where the keyboard goes. A press anywhere in the terminal's field
// takes the focus, and so does an agent a person starts, unless the person has
// moved on. The core holds each start's reply, so a case acts in between.
import { expect, test, type Locator, type Page } from "@playwright/test";
import type {
  Common_AgentQuestion,
  Common_Terminal,
} from "../src/ipc/wire.generated";
import { addCoreBridge, shot, type FixtureBuild } from "./support/core-build";
import {
  accounts,
  ago,
  epoch,
  roles,
  teamProject,
  terminals,
} from "./support/control-core";
import { heldEnterProof, repeatEnterOn } from "./support/held-enter";

const role: Common_Terminal = terminals[0]!;
const shell: Common_Terminal = {
  ...role,
  id: "01a254bc-f780-7009-8009-5eed00000050",
  shell: { program: "/bin/bash", args: [] },
  title: "bash",
  title_user: null,
  accounts: undefined,
  agent: undefined,
};
/** What the terminal menu's «Запустить Claude» opens. */
const claude: Common_Terminal = {
  ...shell,
  id: "01a254bc-f780-7009-8009-5eed00000051",
  shell: { program: "/usr/bin/claude", args: [] },
  title: "Claude Code",
  title_user: "Claude Code",
  position: 1,
};
const ended = {
  state: "exited",
  exit: {
    status: { kind: "unix_code", code: 0 },
    reason: "exited",
    forced: false,
    at: ago(1),
  },
} as const satisfies Partial<Common_Terminal>;

type Fixture = {
  /** What each terminal was sent, by its id. */
  input: Record<string, string>;
  /** Every view opened, as `id:generation`. */
  attached: string[];
  /** Answers the start under way, as the core does once the agent runs. */
  release?: () => void;
  /** The core adds or changes a terminal without a request of this window. */
  publish(terminal: Common_Terminal): void;
  /** The question the core has open, and every answer it was sent. */
  question: Common_AgentQuestion | null;
  answers: { id: string; choice: string }[];
  /** The agent is being stopped, and no answer reaches it. */
  stopping?: boolean;
};

function bridge(
  setup: FixtureBuild & {
    project: typeof teamProject;
    terminals: Common_Terminal[];
    created: Common_Terminal;
    roles: typeof roles;
    accounts: typeof accounts;
    epoch: string;
    output: string;
    refuseCodexStorage?: boolean;
    /** The core takes answers to an agent's question (waiting.md 6). */
    answers?: boolean;
  },
) {
  const callbacks = new Map<number, (message: unknown) => void>();
  const streams = new Map<number, string>();
  const list = setup.terminals;
  const encoder = new TextEncoder();
  const decoder = new TextDecoder();
  let channel: ((message: unknown) => void) | undefined;
  let index = 0;
  let ev = 1;
  let stream = 0;
  const send = (frame: object) => {
    const bytes = encoder.encode(JSON.stringify(frame));
    const message = new Uint8Array(bytes.length + 1);
    message.set(bytes, 1);
    channel?.({ index: index++, message });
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
  const core = {
    version: "0.1.0",
    instance_id: setup.epoch,
    boot: "fixture",
    state: "ready",
    started_at: setup.created.created_at,
    build: setup.build,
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
    environment: { source: "inherited", warning: null, read_at: null },
    git: { available: true, version: null },
    projects_root: "/projects",
  };
  const fixture: Fixture = {
    input: {},
    attached: [],
    question: null,
    answers: [],
    publish(terminal) {
      const at = list.findIndex((item) => item.id === terminal.id);
      if (at < 0) list.push(terminal);
      else list[at] = terminal;
      send({
        t: "evt",
        sub: 1,
        ev: ++ev,
        name: at < 0 ? "terminal.added" : "terminal.updated",
        data: { terminal },
      });
    },
  };
  Object.assign(window, {
    isTauri: true,
    ADE_RENDERER: "dom",
    ADE_FOCUS_FIXTURE: fixture,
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
          case "desktop_build":
            return setup.desktop;
          case "list_repositories":
            return [];
          case "core_open":
            channel = callbacks.get(
              (args as { channel: { id: number } }).channel.id,
            );
            index = 0;
            return { conn: 1 };
          case "core_send":
            break;
          default:
            return null;
        }
        const frame = JSON.parse(
          decoder.decode((args as Uint8Array).subarray(1)),
        ) as {
          t: string;
          id: number;
          op: string;
          args: {
            terminal_id?: string;
            role_id?: string;
            stream?: number;
            data?: string;
            id?: string;
            choice?: string;
          };
        };
        if (frame.t === "hello")
          send({
            t: "welcome",
            protocol: 1,
            core,
            limits,
            features: [
              "agents",
              "accounts",
              ...(setup.answers ? ["agent_answer"] : []),
            ],
            principal: { kind: "owner", via: "peer" },
            grants: [{ ops: ["*"], scope: { kind: "all" } }],
          });
        if (frame.t !== "req") return null;
        const reply = (result: object) =>
          send({ t: "res", id: frame.id, ev, ok: true, result });
        const target = list.find(
          (item) =>
            item.id === frame.args.terminal_id ||
            (frame.args.role_id !== undefined &&
              item.agent?.role_id === frame.args.role_id),
        );
        const hold = (terminal: Common_Terminal) => {
          fixture.release = () => {
            fixture.release = undefined;
            fixture.publish(terminal);
            reply({ terminal, role: setup.roles[1] });
          };
          return null;
        };
        switch (frame.op) {
          case "core.status":
            return reply({ ...status, limits });
          case "events.subscribe":
            return reply({
              sub: 1,
              cursor: { epoch: setup.epoch, ev },
              snapshot: {
                core: status,
                projects: [setup.project],
                terminals: list,
                operations: [],
                worktrees: [],
                accounts: setup.accounts,
              },
            });
          case "terminal.list":
            return reply({ terminals: list });
          case "role.list":
            return reply({
              roles: list.some((item) => item.agent) ? [setup.roles[1]] : [],
            });
          case "worktree.list":
            return reply({ worktrees: [] });
          case "account.list":
            return reply({ accounts: setup.accounts });
          case "terminal.create":
            return hold(setup.created);
          case "terminal.respawn":
          case "agent.relaunch":
            if (!target) break;
            if (frame.op === "agent.relaunch" && setup.refuseCodexStorage) {
              return send({
                t: "res",
                id: frame.id,
                ev,
                ok: false,
                error: {
                  code: "spawn_failed",
                  message: "The synthetic Codex sessions link has no target.",
                  retryable: false,
                  admitted: false,
                  details: {
                    platform_code: "sandbox_setup_failed",
                    what: "codex_sandbox_storage",
                    reason: "missing",
                    storage: "sessions",
                  },
                },
              });
            }
            return hold({
              ...target,
              state: "running",
              exit: null,
              generation: target.generation + 1,
            });
          case "terminal.attach": {
            if (!target) break;
            const id = ++stream;
            streams.set(id, target.id);
            fixture.attached.push(`${target.id}:${target.generation}`);
            const bytes = encoder.encode(setup.output);
            reply({
              stream: id,
              mode: "control",
              mode_used: "snapshot",
              generation: target.generation,
              state: target.state,
              size: target.size,
              output_epoch: setup.epoch,
              seq_head: bytes.length,
            });
            send({
              t: "evt",
              stream: id,
              name: "stream.snapshot",
              data: {
                snap: 1,
                seq: bytes.length,
                generation: target.generation,
                ...target.size,
                encoding: "vt-replay-1",
                bytes: bytes.length,
              },
            });
            const message = new Uint8Array(17 + bytes.length);
            message[0] = 1;
            const header = new DataView(message.buffer, 1);
            header.setUint8(0, 2);
            header.setUint8(1, 1);
            header.setUint32(4, id);
            header.setBigUint64(8, BigInt(bytes.length));
            message.set(bytes, 17);
            channel?.({ index: index++, message });
            return null;
          }
          case "terminal.input": {
            const bytes = atob(frame.args.data!);
            const id = streams.get(frame.args.stream!)!;
            fixture.input[id] = (fixture.input[id] ?? "") + bytes;
            return reply({ written: bytes.length });
          }
          // The grid keeps its 24 rows, so a strip stays free under them.
          case "terminal.resize":
          case "terminal.detach":
            return reply({});
          case "agent.question":
            if (!setup.answers) break;
            return reply({ question: fixture.question });
          case "agent.answer": {
            if (!setup.answers) break;
            const { id, choice } = frame.args;
            fixture.answers.push({ id: id!, choice: choice! });
            if (fixture.stopping) {
              send({
                t: "res",
                id: frame.id,
                ev,
                ok: false,
                error: {
                  code: "timeout",
                  message: "The agent is still being stopped",
                  retryable: true,
                  admitted: false,
                  details: { what: "stop", after_ms: 15_000 },
                },
              });
              return null;
            }
            if (fixture.question?.id !== id) {
              send({
                t: "res",
                id: frame.id,
                ev,
                ok: false,
                error: {
                  code: "conflict",
                  message: "The question is answered",
                  retryable: false,
                  admitted: false,
                  details: { reason: "question_answered" },
                },
              });
              return null;
            }
            fixture.question = null;
            return reply({});
          }
          case "dialogue.read":
            if (!target?.agent) break;
            return reply({
              state: "unavailable",
              client: "claude_code",
              reason: "file_missing",
            });
        }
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
        return null;
      },
    },
  });
}

const screen = (page: Page) =>
  page.locator(".project-terminals .terminal-screen");
const input = (page: Page) =>
  page.getByRole("textbox", { name: "Ввод в терминал" });
const selectedTab = (page: Page) =>
  page.locator(".terminal-tabs [aria-selected=true]");

async function open(page: Page, listed: Common_Terminal[], width = 1440) {
  await page.setViewportSize({ width, height: width === 390 ? 844 : 1000 });
  await addCoreBridge(page, bridge, {
    project: teamProject,
    terminals: listed,
    created: claude,
    roles,
    accounts,
    epoch,
    output:
      "ready\r\n\x1b]8;;https://destination.example/guide\x07Guide\x1b]8;;\x07",
  });
  await page.goto(`/?project=${teamProject.id}&tab=terminals`);
}

/** The view of this generation is open, and what asked for the focus is done. */
async function shown(page: Page, terminal: Common_Terminal) {
  await expect(selectedTab(page)).toHaveAttribute("data-terminal", terminal.id);
  await expect
    .poll(() =>
      page.evaluate(
        () =>
          (window as unknown as { ADE_FOCUS_FIXTURE: Fixture })
            .ADE_FOCUS_FIXTURE.attached,
      ),
    )
    .toContain(`${terminal.id}:${terminal.generation}`);
  await expect(screen(page)).toHaveAttribute("data-attachment", "attached");
}

/** The page has taken the core's reply to the start. */
const answered = (page: Page) =>
  expect(page.locator(".project-terminals .core-progress")).toHaveCount(0);

/** Presses it as Safari does: the button gets no focus, the page has none. */
async function openFromNothing(page: Page, button: Locator) {
  await button.evaluate((element: HTMLElement) => {
    (document.activeElement as HTMLElement | null)?.blur();
    element.click();
  });
}

const sent = (page: Page, terminal: Common_Terminal) =>
  page.evaluate(
    (id) =>
      (window as unknown as { ADE_FOCUS_FIXTURE: Fixture }).ADE_FOCUS_FIXTURE
        .input[id],
    terminal.id,
  );

/** The key a person types next reaches this terminal. */
async function typed(page: Page, terminal: Common_Terminal, letter = "k") {
  await page.keyboard.press(letter);
  await expect.poll(() => sent(page, terminal)).toBe(letter);
}

/** «Терминал с агентом», «Запустить Claude»; the core holds its reply. */
async function startClaude(page: Page) {
  const bar = page.locator(".terminals-bar");
  await bar.getByRole("button", { name: "Терминал с агентом" }).click();
  await bar
    .getByRole("button", { name: "Запустить Claude", exact: true })
    .click();
  await held(page);
}

async function held(page: Page) {
  await page.waitForFunction(() =>
    Boolean(
      (window as unknown as { ADE_FOCUS_FIXTURE: Fixture }).ADE_FOCUS_FIXTURE
        .release,
    ),
  );
}

const release = (page: Page) =>
  page.evaluate(() =>
    (window as unknown as { ADE_FOCUS_FIXTURE: Fixture }).ADE_FOCUS_FIXTURE
      .release!(),
  );
const publish = (page: Page, terminal: Common_Terminal) =>
  page.evaluate(
    (value) =>
      (
        window as unknown as { ADE_FOCUS_FIXTURE: Fixture }
      ).ADE_FOCUS_FIXTURE.publish(value),
    terminal,
  );

/** Places in the terminal's field that no row covers, from its corner. */
async function besideRows(page: Page) {
  await screen(page).scrollIntoViewIfNeeded();
  const places = await screen(page).evaluate((field) => {
    const box = field.getBoundingClientRect();
    const mount = field
      .querySelector(".terminal-mount")!
      .getBoundingClientRect();
    const rows = field.querySelector(".xterm")!.getBoundingClientRect();
    return {
      strip: mount.bottom - rows.bottom,
      edge: { x: 5, y: 5 },
      under: {
        x: mount.left - box.left + 40,
        y: (rows.bottom + mount.bottom) / 2 - box.top,
      },
    };
  });
  expect(places.strip, "the strip under the last row").toBeGreaterThan(4);
  return places;
}

for (const place of ["edge", "under"] as const)
  test(`a press ${place === "edge" ? "on the edge" : "under the last row"} takes the focus and keeps it`, async ({
    page,
  }) => {
    await open(page, [role]);
    await shown(page, role);
    const position = (await besideRows(page))[place];
    await selectedTab(page).focus();
    await screen(page).click({ position });
    await expect(input(page)).toBeFocused();
    await screen(page).click({ position });
    await expect(input(page)).toBeFocused();
    await typed(page, role);
  });

test("a selection that ends under the last row stays", async ({ page }) => {
  await open(page, [role]);
  await shown(page, role);
  const { under } = await besideRows(page);
  const box = (await screen(page).boundingBox())!;
  const line = (await page.locator(".xterm-rows > div").first().boundingBox())!;
  await page.mouse.move(line.x + 2, line.y + line.height / 2);
  await page.mouse.down();
  await page.mouse.move(box.x + under.x, box.y + under.y, { steps: 6 });
  await page.mouse.up();
  await expect(page.locator(".xterm-selection > div")).not.toHaveCount(0);
  await expect(input(page)).toBeFocused();
});

test("a link in the terminal still opens", async ({ page }) => {
  await open(page, [role]);
  await shown(page, role);
  await screen(page).scrollIntoViewIfNeeded();
  const link = (await page
    .locator(".xterm-rows > div")
    .filter({ hasText: "Guide" })
    .boundingBox())!;
  await page.mouse.move(link.x + 10, link.y + link.height / 2, { steps: 4 });
  await expect(
    page.locator(".terminal-screen .xterm-cursor-pointer"),
  ).toHaveCount(1);
  await page.mouse.down();
  await page.mouse.up();
  await expect(page.locator(".link-menu")).toContainText(
    "https://destination.example/guide",
  );
});

test("the output panel opens by its own button", async ({
  page,
  browserName,
}) => {
  test.skip(browserName !== "chromium", "a button, in no engine's way");
  await open(page, [role]);
  await shown(page, role);
  await page.getByRole("button", { name: "Действия с выводом" }).click();
  await expect(page.locator(".terminal-output")).toContainText(
    "https://destination.example/guide",
  );
});

test("an agent started from the menu gets the focus", async ({ page }) => {
  await open(page, [shell]);
  await shown(page, shell);
  await startClaude(page);
  await expect(input(page)).not.toBeFocused();
  await release(page);
  await shown(page, claude);
  await expect(input(page)).toBeFocused();
  await typed(page, claude);
});

for (const language of ["en", "ru"] as const) {
  for (const width of [390, 1024, 1200, 1440]) {
    test(
      `ADE-1207 shows the last client error and output at ${width} in ${language}`,
      {
        tag: width === 390 ? [] : "@webkit",
        annotation: [
          {
            type: "why-widths",
            description:
              "Capture the exit, output and refusal at each requested layout width.",
          },
          {
            type: "why-languages",
            description:
              "Confirm the localized headings and refusal while the Codex text stays verbatim.",
          },
          ...(width === 390
            ? [
                {
                  type: "why-engines",
                  description:
                    "Verify opening the output, closing it with Escape and restoring focus in both mobile engines.",
                },
              ]
            : []),
        ],
      },
      async ({ page, browserName }, info) => {
        await page.addInitScript(
          (value) => localStorage.setItem("ade.ui.language.v1", value),
          language,
        );
        const failure =
          "Failed to start a fresh session through the app server: thread-store internal error: Read-only file system (os error 30)";
        const tail = "x".repeat(300 - failure.length) + failure;
        const output = `Earlier error: omitted from the card\r\n\x1b[31mError: ${tail}\x1b[0m\r\nNeutral final line\r\n`;
        await page.setViewportSize({
          width,
          height: width === 390 ? 844 : 1000,
        });
        const stopped: Common_Terminal = {
          ...role,
          ...ended,
          agent: { ...role.agent!, client: "codex", state: "ended" },
          exit: { ...ended.exit, status: { kind: "unix_code", code: 1 } },
        };
        await addCoreBridge(page, bridge, {
          project: teamProject,
          terminals: [stopped],
          created: claude,
          roles: roles.map((item) =>
            item.id === stopped.agent?.role_id
              ? { ...item, client: "codex" }
              : item,
          ),
          accounts,
          epoch,
          output,
          refuseCodexStorage: true,
        });
        await page.goto(`/?project=${teamProject.id}&tab=terminals`);
        if (width === 390)
          await page
            .getByRole("button", {
              name: language === "en" ? "Terminal" : "Терминал",
              exact: true,
            })
            .click();
        const card = page.locator(".stopped-role");
        await expect(card.getByRole("status")).toHaveText(
          language === "en"
            ? "Agent ended with an error (exit code 1)"
            : "Агент завершился с ошибкой (код выхода 1)",
        );
        await expect(card.locator(".stopped-role-error")).toHaveText(
          `${language === "en" ? "Codex said:" : "Codex сообщил:"} ${tail}`,
        );
        const toggle = card.getByRole("button", {
          name: language === "en" ? "Show output" : "Показать вывод",
        });
        if (browserName === "webkit") {
          await page.evaluate(() => document.fonts.ready.then(() => undefined));
          await shot(page, {
            path: info.outputPath(`ade-1207-ended-${language}-${width}.png`),
            animations: "disabled",
          });
        }
        await toggle.click();
        const transcript = page.locator(".terminal-transcript");
        await expect(transcript).toContainText("Earlier error");
        await expect(transcript).toContainText("os error 30");
        await expect(transcript).toContainText("Neutral final line");
        if (width === 390) {
          const pane = page.locator(".role-view-terminal:visible");
          const cardBox = (await card.boundingBox())!;
          const paneBox = (await pane.boundingBox())!;
          expect(cardBox.x + cardBox.width).toBeLessThanOrEqual(
            Math.min(width, paneBox.x + paneBox.width),
          );
        }
        if (browserName === "webkit") {
          await shot(page, {
            path: info.outputPath(`ade-1207-output-${language}-${width}.png`),
            animations: "disabled",
          });
        }
        await transcript.locator("pre").press("Escape");
        await expect(transcript).toHaveCount(0);
        await expect(toggle).toBeFocused();
        await card
          .getByRole("button", {
            name: language === "en" ? "Start" : "Запустить",
            exact: true,
          })
          .click();
        const refusal = page.getByRole("alert").filter({
          hasText:
            language === "en"
              ? "Codex was not started: the sandbox cannot open a folder it needs"
              : "Codex не запущен: песочница не открывает нужную ему папку",
        });
        await expect(refusal).toContainText(
          language === "en"
            ? "The folder “sessions” that this account links to is not on the disk. Start the agent without the sandbox or on another account."
            : "Папки «sessions», на которую ссылается аккаунт, нет на диске. Запустите агента без песочницы или на другом аккаунте.",
        );
        if (browserName === "webkit") {
          await shot(page, {
            path: info.outputPath(`ade-1207-refused-${language}-${width}.png`),
            animations: "disabled",
          });
        }
      },
    );
  }
}

test("a stopped role started again gets the focus", async ({ page }) => {
  await open(page, [{ ...role, ...ended }]);
  await page
    .locator(".stopped-role")
    .getByRole("button", { name: "Запустить", exact: true })
    .click();
  await held(page);
  await release(page);
  await shown(page, { ...role, generation: 2 });
  await expect(input(page)).toBeFocused();
  await typed(page, role);
});

test("an ended agent of its own tab started again gets the focus", async ({
  page,
}) => {
  await open(page, [{ ...claude, ...ended }]);
  await shown(page, claude);
  const menu = page.locator(".terminal-standalone-menu");
  await menu.locator(".more-menu-toggle").click();
  await menu.getByRole("button", { name: "Запустить снова" }).click();
  await held(page);
  await release(page);
  await shown(page, { ...claude, generation: 2 });
  await expect(input(page)).toBeFocused();
  await typed(page, claude);
});

for (const respawn of [false, true]) {
  test(
    respawn
      ? "ADE-1010 a terminal respawn requires a new Enter"
      : "ADE-1010 the terminal agent menu requires a new Enter",
    heldEnterProof,
    async ({ page }) => {
      const initial = respawn ? { ...claude, ...ended } : shell;
      await open(page, [initial]);
      await shown(page, initial);
      const bar = page.locator(
        respawn ? ".terminal-standalone-menu" : ".terminals-bar",
      );
      await (
        respawn
          ? bar.locator(".more-menu-toggle")
          : bar.getByRole("button", { name: "Терминал с агентом" })
      ).click();
      const press = bar.getByRole("button", {
        name: respawn ? "Запустить снова" : "Запустить Claude",
        exact: true,
      });
      await repeatEnterOn(page, press);
      expect(
        await page.evaluate(() =>
          Boolean(
            (window as unknown as { ADE_FOCUS_FIXTURE: Fixture })
              .ADE_FOCUS_FIXTURE.release,
          ),
        ),
        "a repeated Enter sent a terminal launch",
      ).toBe(false);
      await expect(press).toBeEnabled();
      await press.press("Enter");
      await held(page);
      await release(page);
      await shown(page, respawn ? { ...claude, generation: 2 } : claude);
    },
  );
}

test("a person on another tab keeps the focus there", async ({ page }) => {
  await open(page, [shell]);
  await shown(page, shell);
  await startClaude(page);
  const tab = page.locator(`.terminal-tabs [data-terminal="${shell.id}"]`);
  await tab.press("Enter");
  await expect(tab).toBeFocused();
  await release(page);
  await shown(page, claude);
  await expect(tab).toBeFocused();
});

test("a person typing in another terminal goes on typing there", async ({
  page,
}) => {
  await open(page, [shell]);
  await shown(page, shell);
  const { edge } = await besideRows(page);
  await startClaude(page);
  await screen(page).click({ position: edge });
  await expect(input(page)).toBeFocused();
  await typed(page, shell, "a");
  await release(page);
  await answered(page);
  await expect(
    page.locator(`.terminal-tabs [data-terminal="${claude.id}"]`),
  ).toBeVisible();
  // One text field serves every tab, so the tab stays with what is typed.
  await expect(selectedTab(page)).toHaveAttribute("data-terminal", shell.id);
  await expect(input(page)).toBeFocused();
  await page.keyboard.press("b");
  await expect.poll(() => sent(page, shell)).toBe("ab");
  expect(await sent(page, claude)).toBeUndefined();
});

test("a start that lands in the dialogue asks for nothing later", async ({
  page,
}) => {
  await open(page, [{ ...role, ...ended }], 900);
  const views = page.locator(".terminal-head .role-views");
  await views.getByRole("button", { name: "Диалог", exact: true }).click();
  await page
    .locator(".role-tab-header")
    .getByRole("button", { name: "Запустить", exact: true })
    .click();
  await held(page);
  await release(page);
  await answered(page);
  await expect(screen(page)).toHaveCount(0);
  await openFromNothing(
    page,
    views.getByRole("button", { name: "Терминал", exact: true }),
  );
  await shown(page, { ...role, generation: 2 });
  await expect(input(page)).not.toBeFocused();
});

test("a start whose page was left asks for nothing on the way back", async ({
  page,
}) => {
  await open(page, [shell]);
  await shown(page, shell);
  await startClaude(page);
  const tabs = page.locator(".project-page > .project-tabs-frame");
  await tabs.getByRole("tab", { name: "Обзор", exact: true }).click();
  await expect(screen(page)).toBeHidden();
  await page.evaluate(() => (document.activeElement as HTMLElement).blur());
  await release(page);
  await answered(page);
  await openFromNothing(
    page,
    tabs.getByRole("tab", { name: "Терминалы", exact: true }),
  );
  await shown(page, claude);
  await expect(input(page)).not.toBeFocused();
});

test("a person in another section keeps the focus, also on the way back", async ({
  page,
}) => {
  await open(page, [shell]);
  await shown(page, shell);
  await startClaude(page);
  const tabs = page.locator(".project-page > .project-tabs-frame");
  const overview = tabs.getByRole("tab", { name: "Обзор", exact: true });
  await overview.press("Enter");
  await expect(screen(page)).toBeHidden();
  await release(page);
  await expect(overview).toBeFocused();
  const back = tabs.getByRole("tab", { name: "Терминалы", exact: true });
  await back.press("Enter");
  await shown(page, claude);
  await expect(back).toBeFocused();
});

test("the open palette keeps the focus and what is typed", async ({ page }) => {
  await open(page, [shell]);
  await shown(page, shell);
  await startClaude(page);
  await page.keyboard.press("Control+K");
  const field = page.getByRole("dialog").getByRole("combobox");
  await expect(field).toBeFocused();
  await release(page);
  await shown(page, claude);
  await expect(field).toBeFocused();
  await page.keyboard.type("abc");
  await expect(field).toHaveValue("abc");
});

test("a menu opened meanwhile stays open without the focus going", async ({
  page,
}) => {
  await open(page, [shell]);
  await shown(page, shell);
  await startClaude(page);
  const menu = page.getByRole("button", { name: "Терминал с агентом" });
  await menu.click();
  await expect(menu).toHaveAttribute("aria-expanded", "true");
  await release(page);
  await shown(page, claude);
  await expect(menu).toHaveAttribute("aria-expanded", "true");
  await expect(input(page)).not.toBeFocused();
});

test("an agent this window did not start takes nothing", async ({ page }) => {
  await open(page, []);
  await expect(page.locator(".terminals-empty")).toBeVisible();
  // Another agent's start, then a recovery of the same role.
  for (const generation of [1, 2]) {
    await publish(page, { ...role, generation });
    await shown(page, { ...role, generation });
    await expect(input(page)).not.toBeFocused();
  }
});

test.describe("on a phone", () => {
  test.use({ hasTouch: true });

  test("a start leaves the keyboard shut and a tap opens it", async ({
    page,
  }) => {
    await open(page, [shell], 390);
    await shown(page, shell);
    await startClaude(page);
    await release(page);
    await shown(page, claude);
    await expect(input(page)).not.toBeFocused();
    const { under } = await besideRows(page);
    await screen(page).tap({ position: under });
    await expect(input(page)).toBeFocused();
  });
});

// ADE-722: a phone answers an agent's question without its keyboard.
test.describe("the keys under a question on a phone", () => {
  test.use({
    viewport: { width: 390, height: 844 },
    isMobile: true,
    hasTouch: true,
  });

  test(
    "a press sends one key and takes no focus",
    // WebKit: touch and focus decide here, and it is the iPhone's engine.
    { tag: "@webkit" },
    async ({ page }, info) => {
      const works: Common_Terminal = {
        ...role,
        size: { cols: 38, rows: 33 },
        agent: { ...role.agent!, state: "running" },
      };
      const asks: Common_Terminal = {
        ...works,
        agent: { ...role.agent!, state: "waiting_approval" },
        waits: { id: "permission:1", reason: "permission", since: ago(1) },
      };
      const question = [
        "─".repeat(38),
        " Bash command",
        "",
        "   git push origin main",
        "   Push the branch",
        "",
        " Run this command?",
        " ❯ 1. Yes",
        "   2. Yes, and allow git push in this",
        "      project from now on",
        "   3. No, and say what to do instead",
        "      (esc)",
      ];
      await addCoreBridge(page, bridge, {
        project: teamProject,
        terminals: [works],
        created: claude,
        roles,
        accounts,
        epoch,
        // The question stands on the last rows, as a client draws it.
        output: `\x1b[?25l● The tests pass. I will push now.\x1b[22;1H${question.join("\r\n")}`,
      });
      await page.goto(`/?project=${teamProject.id}&tab=terminals`);
      await shown(page, works);
      const keys = page.getByRole("group", { name: "Клавиши", exact: true });
      await expect(keys).toHaveCount(0);

      // The person reads the terminal's end as the question comes.
      await screen(page).evaluate((field) =>
        field.scrollIntoView({ block: "end" }),
      );
      const before = (await screen(page).boundingBox())!;
      await publish(page, asks);
      await expect(keys).toBeInViewport({ ratio: 1 });
      const field = (await screen(page).boundingBox())!;
      expect(field.height, "the agent's window keeps its size").toBe(
        before.height,
      );
      expect(
        (await keys.boundingBox())!.y,
        "nothing of the terminal is covered",
      ).toBeGreaterThanOrEqual(field.y + field.height);
      for (const text of ["Bash command", "(esc)"])
        await expect(
          page.locator(".xterm-rows > div").filter({ hasText: text }),
        ).toBeInViewport({ ratio: 1 });
      const targets = await keys.getByRole("button").evaluateAll((buttons) =>
        buttons.map((button) => {
          const { top, width, height } = button.getBoundingClientRect();
          return { top, side: Math.min(width, height) };
        }),
      );
      expect(targets).toHaveLength(8);
      expect(new Set(targets.map(({ top }) => top)).size, "one line").toBe(1);
      expect(
        Math.min(...targets.map(({ side }) => side)),
        "a finger's target",
      ).toBeGreaterThanOrEqual(44);
      await page.evaluate(() => document.fonts.ready.then(() => undefined));
      await shot(page, {
        path: info.outputPath("ade-722-question-ru-390.png"),
        animations: "disabled",
      });

      await keys.getByRole("button", { name: "1", exact: true }).tap();
      await expect.poll(() => sent(page, asks)).toBe("1");
      // A phone's keyboard comes only with the focus in a text field.
      await expect(input(page)).not.toBeFocused();

      await publish(page, works);
      await expect(keys).toHaveCount(0);
      expect(await sent(page, asks)).toBe("1");
    },
  );

  // ADE-723: an answer names the question it was read with.
  test(
    "a button answers the question it stands under, and says what comes next",
    { tag: "@webkit" },
    async ({ page }, info) => {
      const works: Common_Terminal = {
        ...role,
        size: { cols: 38, rows: 33 },
        agent: { ...role.agent!, client: "open_code2", state: "running" },
      };
      const stands: Common_Terminal = {
        ...works,
        agent: { ...works.agent!, state: "waiting_input" },
      };
      const permission: Common_AgentQuestion = {
        id: "permission:1:one",
        kind: "permission",
        tool: "read",
        text: ".env",
        cut: false,
        others: 0,
        choices: [{ id: "once" }, { id: "reject" }],
      };
      await addCoreBridge(page, bridge, {
        project: teamProject,
        terminals: [works],
        created: claude,
        roles,
        accounts,
        epoch,
        output: "\x1b[?25l┃ △ Permission required",
        answers: true,
      });
      await page.goto(`/?project=${teamProject.id}&tab=terminals`);
      await shown(page, works);

      const keys = page.getByRole("group", { name: "Клавиши", exact: true });
      const strip = page.locator(".terminal-answer");
      const line = page.locator(".terminal-answer-line");
      const button = (name: string | RegExp) =>
        strip.getByRole("button", { name });
      /** A press of its own, not the second tap of the one before it. */
      const press = async (name: string | RegExp) => {
        await page.waitForTimeout(600);
        await button(name).tap();
      };
      const answers = () =>
        page.evaluate(
          () =>
            (window as unknown as { ADE_FOCUS_FIXTURE: Fixture })
              .ADE_FOCUS_FIXTURE.answers,
        );
      const waiting = (question: Common_AgentQuestion): Common_Terminal => ({
        ...works,
        agent: { ...works.agent!, state: "waiting_approval" },
        waits: { id: question.id, reason: question.kind, since: ago(1) },
      });
      /** The agent asks; the tab waits with this question. */
      const asks = async (question: Common_AgentQuestion) => {
        await page.evaluate((question) => {
          (
            window as unknown as { ADE_FOCUS_FIXTURE: Fixture }
          ).ADE_FOCUS_FIXTURE.question = question;
        }, question);
        await publish(page, waiting(question));
        await expect(strip).toBeVisible();
      };
      const frame = async (name: string) => {
        await page.evaluate(() => document.fonts.ready.then(() => undefined));
        await shot(page, {
          path: info.outputPath(`ade-723-${name}-ru-390.png`),
          animations: "disabled",
        });
      };
      // The person reads the terminal's end as the question comes.
      await screen(page).evaluate((field) =>
        field.scrollIntoView({ block: "end" }),
      );

      await asks(permission);
      await expect(strip).toHaveAccessibleName("Прочитать файл?");
      await expect(strip).toBeInViewport({ ratio: 1 });
      await expect(keys).toBeInViewport({ ratio: 1 });
      await expect(button("Показать целиком")).toHaveCount(0);
      await frame("one-request");
      await press("Разрешить один раз");
      await expect(line).toHaveText("Ответ отправлен");
      await publish(page, works);
      await expect(keys).toHaveCount(0);

      // The number of the others changes while the finger is down. The button
      // under it stays, and the tap counts.
      const held = { ...permission, id: "permission:1:held", others: 1 };
      await asks(held);
      await page.waitForTimeout(600);
      const under = (await button("Разрешить один раз").boundingBox())!;
      await page.mouse.move(
        under.x + under.width / 2,
        under.y + under.height / 2,
      );
      await page.mouse.down();
      await asks({ ...held, others: 2 });
      await expect(strip).toContainText("Отказ закроет и другие запросы: 2");
      await page.mouse.up();
      await expect(line).toHaveText("Ответ отправлен");
      await page.mouse.move(0, 0);
      await publish(page, works);

      // What the strip is for: a double tap, and by the second tap the next
      // request has its button in the same place. The page makes both taps, so
      // no step of this case comes between them.
      const tapped = { ...permission, id: "permission:1:tapped" };
      const next = { ...permission, id: "permission:1:next", text: ".npmrc" };
      await asks(tapped);
      await page.waitForTimeout(600);
      const place = (await button("Разрешить один раз").boundingBox())!;
      const apart = await page.evaluate(
        async ({ x, y, next, tab }) => {
          const fixture = (window as unknown as { ADE_FOCUS_FIXTURE: Fixture })
            .ADE_FOCUS_FIXTURE;
          const there = () => document.elementFromPoint(x, y)!;
          const tap = () => {
            for (const event of [
              new PointerEvent("pointerdown", { bubbles: true }),
              new MouseEvent("click", { bubbles: true }),
            ])
              there().dispatchEvent(event);
            return performance.now();
          };
          const until = async (ready: () => boolean) => {
            while (!ready())
              await new Promise((frame) => requestAnimationFrame(frame));
          };
          const before = fixture.answers.length;
          const first = tap();
          await until(() => fixture.answers.length > before);
          fixture.question = next;
          fixture.publish(tab);
          await until(
            () =>
              document.querySelector(".terminal-answer-text")?.textContent ===
                next.text &&
              there().closest("button:enabled")?.textContent ===
                "Разрешить один раз",
          );
          return tap() - first;
        },
        {
          x: place.x + place.width / 2,
          y: place.y + place.height / 2,
          next,
          tab: waiting(next),
        },
      );
      expect(apart, "ms between the two taps").toBeLessThan(500);
      // By now a second answer would have come in.
      await page.waitForTimeout(600);
      expect((await answers()).map(({ id }) => id)).toEqual([
        "permission:1:one",
        "permission:1:held",
        "permission:1:tapped",
      ]);
      await press("Разрешить один раз");
      await expect(line).toHaveText("Ответ отправлен");
      await publish(page, works);

      // Two requests more, and a command whose end the strip leaves out.
      const command = `npm run build && ${"rsync -a dist/ files/ && ".repeat(15)}rm -rf dist`;
      const long = { ...permission, id: "permission:1:two", others: 2 };
      await asks({ ...long, tool: "shell", text: command });
      await expect(strip).toContainText("Отказ закроет и другие запросы: 2");
      await expect(button("Показать целиком")).toBeVisible();
      await expect(keys).toBeInViewport({ ratio: 1 });
      await frame("long-command");
      // A double tap here opens nothing and sends nothing.
      await page.waitForTimeout(600);
      const allow = (await button("Разрешить один раз").boundingBox())!;
      for (const _ of [1, 2])
        await page.touchscreen.tap(
          allow.x + allow.width / 2,
          allow.y + allow.height / 2,
        );
      const hint = strip.getByRole("alert");
      await expect(hint).toHaveText(
        "Чтобы разрешить запрос, сначала откройте его целиком.",
      );
      for (const part of [
        hint,
        button("Отклонить"),
        button("Разрешить один раз"),
      ])
        await expect(part).toBeInViewport({ ratio: 1 });
      const said = (await hint.boundingBox())!;
      expect(
        (await keys.boundingBox())!.y,
        "the row of keys does not cover the sentence",
      ).toBeGreaterThanOrEqual(said.y + said.height);
      await frame("open-first");
      await expect(button("Показать целиком")).toBeVisible();
      await expect(strip.locator("pre")).toHaveAttribute("data-folded", "");
      expect(await answers()).toHaveLength(4);
      await press("Показать целиком");
      await expect(button("Показать целиком")).toHaveCount(0);
      const views = page.locator(".terminal-head .role-views");
      const beforeRefusal = await views.evaluateHandle((node) => node);
      await press("Отклонить");
      await expect(line).toHaveText(
        "Отказ отправлен, агент остановился. В терминале мог остаться закрытый вопрос: нажмите Enter ниже, потом пишите.",
      );
      await publish(page, stands);
      await expect(strip).toHaveCount(0);
      expect
        .soft(
          await views.evaluate(
            (node, original) => node === original,
            beforeRefusal,
          ),
          "the role view switch keeps its DOM node after a refusal",
        )
        .toBe(true);
      await beforeRefusal.dispose();
      await expect(keys).toBeInViewport({ ratio: 1 });
      await frame("refused-several");
      // Enter keeps to the half second after the answer as well.
      await page.waitForTimeout(600);
      await keys.getByRole("button", { name: "Enter", exact: true }).tap();
      await expect.poll(() => sent(page, works)).toBe("\r");
      await expect(line).toHaveText("");
      await expect(keys).toHaveCount(0);

      const colour: Common_AgentQuestion = {
        id: "permission:1:three",
        kind: "question",
        text: "Каким цветом выделить кнопку оплаты?",
        cut: false,
        others: 0,
        choices: [
          { id: "option_1", label: "Синий", detail: "Как остальные кнопки" },
          { id: "option_2", label: "Зелёный", detail: "Заметнее на белом" },
        ],
      };
      await asks(colour);
      await expect(strip).toHaveAccessibleName("Агент задаёт вопрос");
      await frame("question");
      await press(/Зелёный/);
      await expect(line).toHaveText("Ответ отправлен");
      await publish(page, works);

      await asks({ ...permission, id: "permission:1:four" });
      await press("Отклонить");
      const refused =
        "Отказ отправлен. Агент остановился, напишите ему, что делать дальше.";
      await expect(line).toHaveText(refused);
      // The refused turn runs for a moment more, and only then stands.
      await publish(page, works);
      await publish(page, stands);
      await expect(line).toHaveText(refused);
      await frame("refused-one");
      await publish(page, works);
      await expect(line).toHaveText("");

      // Somebody answers at the computer, and the update is still on its way.
      await asks({ ...permission, id: "permission:1:five" });
      await page.evaluate(() => {
        (
          window as unknown as { ADE_FOCUS_FIXTURE: Fixture }
        ).ADE_FOCUS_FIXTURE.question = null;
      });
      await press("Разрешить один раз");
      await expect(line).toHaveText("На этот вопрос уже ответили");
      await expect(strip).toHaveCount(0);
      expect(await answers()).toEqual([
        { id: "permission:1:one", choice: "once" },
        { id: "permission:1:held", choice: "once" },
        { id: "permission:1:tapped", choice: "once" },
        { id: "permission:1:next", choice: "once" },
        { id: "permission:1:two", choice: "reject" },
        { id: "permission:1:three", choice: "option_2" },
        { id: "permission:1:four", choice: "reject" },
        // It was sent and came too late.
        { id: "permission:1:five", choice: "once" },
      ]);
    },
  );

  // ADE-918: the question ends with the agent's run, so the words send nobody back to the button.
  test("an answer to an agent that is being stopped says when to answer", async ({
    page,
  }) => {
    const asked: Common_AgentQuestion = {
      id: "permission:1:stopped",
      kind: "permission",
      tool: "read",
      text: ".env",
      cut: false,
      others: 0,
      choices: [{ id: "once" }, { id: "reject" }],
    };
    const waits: Common_Terminal = {
      ...role,
      size: { cols: 38, rows: 33 },
      agent: {
        ...role.agent!,
        client: "open_code2",
        state: "waiting_approval",
      },
      waits: { id: asked.id, reason: asked.kind, since: ago(1) },
    };
    await addCoreBridge(page, bridge, {
      project: teamProject,
      terminals: [waits],
      created: claude,
      roles,
      accounts,
      epoch,
      output: "\x1b[?25l┃ △ Permission required",
      answers: true,
    });
    await page.goto(`/?project=${teamProject.id}&tab=terminals`);
    await shown(page, waits);
    await page.evaluate((question) => {
      const fixture = (window as unknown as { ADE_FOCUS_FIXTURE: Fixture })
        .ADE_FOCUS_FIXTURE;
      fixture.question = question;
      fixture.stopping = true;
    }, asked);
    // The page reads the question with the next update of the tab.
    await publish(page, {
      ...waits,
      waits: { ...waits.waits!, since: ago(2) },
    });
    const strip = page.locator(".terminal-answer");
    await expect(strip).toBeVisible();
    // A press right after the question came would not count.
    await page.waitForTimeout(600);
    await strip.getByRole("button", { name: "Разрешить один раз" }).tap();
    await expect(strip.getByRole("alert")).toHaveText(
      "Агент останавливается и ваш ответ не получил. Ответьте, когда он снова запустится.",
    );
  });
});
