// Hold the core's reply so the pending layout is observable on every runner.
import { writeFile } from "node:fs/promises";
import { expect, test, type Page, type TestInfo } from "@playwright/test";
import type {
  Common_AccountClient,
  Common_dialogue_read_result,
  Common_Terminal,
} from "../src/ipc/wire.generated";
import { expectColumns } from "./support/columns";
import { addCoreBridge, shot, type FixtureBuild } from "./support/core-build";
import {
  accounts,
  epoch,
  roles,
  teamProject,
  terminals,
} from "./support/control-core";

const roleTerminal = terminals[0]!;
const shell: Common_Terminal = {
  ...roleTerminal,
  shell: { program: "/bin/bash", args: [] },
  title: "bash",
  title_user: null,
  title_program: null,
  accounts: undefined,
  agent: undefined,
};
const createdId = "01a254bc-f780-7009-8009-5eed00000021";
const prompt = "Hello from the terminal";
const answer = "Hello from the agent";

type Fixture = {
  release: (() => void) | undefined;
  releaseStart?: () => void;
  firstStartAnswerMs?: number;
  title(value: string, observed?: boolean): void;
  exchange(): void;
};

function bridge(
  setup: FixtureBuild & {
    project: typeof teamProject;
    shell: Common_Terminal;
    role: Common_Terminal;
    roleRecord: (typeof roles)[number];
    accounts: typeof accounts;
    epoch: string;
    createdId: string;
    prompt: string;
    answer: string;
    holdStartClient?: Common_AccountClient;
  },
) {
  const callbacks = new Map<number, (message: unknown) => void>();
  let channel: ((message: unknown) => void) | undefined;
  let index = 0;
  let ev = 1;
  let stream = 0;
  const terminals = [setup.shell];
  let recognized: Common_AccountClient | undefined;
  let exchanged = false;
  const encoder = new TextEncoder();
  const decoder = new TextDecoder();
  const send = (frame: object) => {
    const bytes = encoder.encode(JSON.stringify(frame));
    const message = new Uint8Array(bytes.length + 1);
    message.set(bytes, 1);
    channel?.({ index: index++, message });
  };
  const reply = (id: number, result: object) =>
    send({ t: "res", id, ev, ok: true, result });
  const publish = (name: string, data: object) =>
    send({ t: "evt", sub: 1, ev: ++ev, name, data });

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
    started_at: setup.shell.created_at,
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
    release: undefined,
    title(value, observed = true) {
      recognized =
        observed && value === "Codex"
          ? "codex"
          : observed && value.includes("Claude")
            ? "claude_code"
            : undefined;
      const terminal = {
        ...terminals[0]!,
        // The foreground process can be known before it changes the PTY title.
        ...(recognized === "codex"
          ? {}
          : { title: value, title_program: value }),
        hand_session: recognized ? { client: recognized } : undefined,
      };
      terminals[0] = terminal;
      publish("terminal.updated", { terminal });
    },
    exchange() {
      exchanged = true;
      publish("terminal.dialogue_updated", {
        terminal_id: setup.shell.id,
        generation: setup.shell.generation,
        size: 80,
      });
    },
  };

  Object.assign(window, {
    isTauri: true,
    ADE_TERMINAL_OPEN_FIXTURE: fixture,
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
          case "core_send": {
            const frame = JSON.parse(
              decoder.decode((args as Uint8Array).subarray(1)),
            ) as {
              t: string;
              id: number;
              op: string;
              args: {
                terminal_id?: string;
                client?: Common_AccountClient;
                mode?: string;
              };
            };
            if (frame.t === "hello") {
              send({
                t: "welcome",
                protocol: 1,
                core,
                limits,
                features: ["agents", "accounts"],
                principal: { kind: "owner", via: "peer" },
                grants: [{ ops: ["*"], scope: { kind: "all" } }],
              });
              return null;
            }
            if (frame.t !== "req") return null;
            const { id, op } = frame;
            switch (op) {
              case "core.status":
                return reply(id, { ...status, limits });
              case "events.subscribe":
                return reply(id, {
                  sub: 1,
                  cursor: { epoch: setup.epoch, ev },
                  snapshot: {
                    core: status,
                    projects: [setup.project],
                    terminals,
                    operations: [],
                    worktrees: [],
                    accounts: setup.accounts,
                  },
                });
              case "terminal.list":
                return reply(id, { terminals });
              case "role.list":
                return reply(id, {
                  roles: terminals.some((item) => item.agent)
                    ? [setup.roleRecord]
                    : [],
                });
              case "worktree.list":
                return reply(id, { worktrees: [] });
              case "account.list":
                return reply(id, { accounts: setup.accounts });
              case "account.resolve": {
                const account = setup.accounts.find(
                  (item) => item.client === frame.args.client,
                );
                if (account) {
                  const next = () =>
                    reply(id, {
                      account,
                      binding: {
                        client: account.client,
                        account_id: account.id,
                        resolved_by: "client_default",
                      },
                    });
                  if (setup.holdStartClient === account.client) {
                    fixture.releaseStart = next;
                    return null;
                  }
                  if (
                    setup.holdStartClient &&
                    fixture.firstStartAnswerMs === undefined
                  )
                    fixture.firstStartAnswerMs = performance.now();
                  return next();
                }
                break;
              }
              case "terminal.create":
              case "agent.start":
                fixture.release = () => {
                  fixture.release = undefined;
                  const terminal = {
                    ...(op === "agent.start" ? setup.role : setup.shell),
                    id: setup.createdId,
                    position: terminals.length,
                  };
                  terminals.push(terminal);
                  publish("terminal.added", { terminal });
                  reply(id, {
                    terminal,
                    ...(terminal.agent ? { role: setup.roleRecord } : {}),
                  });
                };
                return null;
              case "terminal.attach": {
                const terminal = terminals.find(
                  (item) => item.id === frame.args.terminal_id,
                );
                if (!terminal) break;
                stream++;
                const bytes = encoder.encode("$ ready\r\n");
                reply(id, {
                  stream,
                  mode: frame.args.mode ?? "control",
                  mode_used: "snapshot",
                  generation: terminal.generation,
                  state: terminal.state,
                  size: terminal.size,
                  output_epoch: setup.epoch,
                  seq_head: bytes.length,
                });
                send({
                  t: "evt",
                  stream,
                  name: "stream.snapshot",
                  data: {
                    snap: 1,
                    seq: bytes.length,
                    generation: terminal.generation,
                    ...terminal.size,
                    encoding: "vt-replay-1",
                    bytes: bytes.length,
                  },
                });
                const message = new Uint8Array(17 + bytes.length);
                message[0] = 1;
                const header = new DataView(message.buffer, 1);
                header.setUint8(0, 2);
                header.setUint8(1, 1);
                header.setUint32(4, stream);
                header.setBigUint64(8, BigInt(bytes.length));
                message.set(bytes, 17);
                channel?.({ index: index++, message });
                return null;
              }
              case "terminal.resize":
              case "terminal.detach":
                return reply(id, {});
              case "dialogue.read":
                if (!recognized && frame.args.terminal_id === setup.shell.id)
                  return send({
                    t: "res",
                    id,
                    ev,
                    ok: false,
                    error: {
                      code: "not_found",
                      message: "No observed hand session",
                      retryable: false,
                      admitted: false,
                      details: { kind: "role_tab", id: setup.shell.id },
                    },
                  });
                return reply(
                  id,
                  exchanged && recognized
                    ? ({
                        state: "available",
                        client: recognized,
                        session_id: "307-fixture",
                        generation: setup.shell.generation,
                        items: [
                          {
                            kind: "message",
                            offset: 0,
                            n: 0,
                            role: "user",
                            text: setup.prompt,
                            truncated: false,
                          },
                          {
                            kind: "message",
                            offset: 40,
                            n: 0,
                            role: "assistant",
                            text: setup.answer,
                            truncated: false,
                          },
                        ],
                        start: 0,
                        end: 80,
                        size: 80,
                        older: false,
                        more: false,
                      } satisfies Common_dialogue_read_result)
                    : ({
                        state: "unavailable",
                        client: recognized ?? "claude_code",
                        reason: recognized
                          ? "file_missing"
                          : "unsupported_client",
                      } satisfies Common_dialogue_read_result),
                );
            }
            send({
              t: "res",
              id,
              ev,
              ok: false,
              error: {
                code: "unsupported",
                message: op,
                retryable: false,
                admitted: false,
                details: {},
              },
            });
            return null;
          }
          default:
            return null;
        }
      },
    },
  });
}

const projectTabs = ".project-page > .project-tabs-frame";
const terminalScreen = ".project-terminals .terminal-screen";

async function open(
  page: Page,
  tab: "agents" | "terminals",
  locale = "ru",
  holdStartClient?: Common_AccountClient,
) {
  await page.addInitScript((language) => {
    localStorage.setItem("ade.ui.language.v1", language);
  }, locale);
  await addCoreBridge(page, bridge, {
    project: teamProject,
    shell,
    role: roleTerminal,
    roleRecord: { ...roles[1]!, terminal_id: createdId },
    accounts,
    epoch,
    createdId,
    prompt,
    answer,
    holdStartClient,
  });
  await page.goto(`/?project=${teamProject.id}&tab=${tab}`);
  await expect(page.locator(".project-head")).toBeVisible();
  await expectColumns(page);
  if ((page.viewportSize()?.width ?? 0) >= 1024)
    await expect(page.locator(".shell > .rail")).toBeVisible();
  await page.evaluate(() => document.fonts.ready.then(() => undefined));
}

test(
  "the palette checks the program until the complete start list arrives",
  {
    annotation: {
      type: "why-engines",
      description:
        "The desktop WebKit palette and the Chromium browser must both keep launch disabled while one account reply is held.",
    },
  },
  async ({ page }) => {
    await page.setViewportSize({ width: 1200, height: 900 });
    await open(page, "terminals", "ru", "codex");
    const startList = page.locator(".project-terminals .start-accounts");
    const waiting = await page.waitForFunction(() => {
      const { releaseStart, firstStartAnswerMs } = (
        window as unknown as { ADE_TERMINAL_OPEN_FIXTURE: Fixture }
      ).ADE_TERMINAL_OPEN_FIXTURE;
      return releaseStart && firstStartAnswerMs;
    });
    const firstStartAnswerMs = await waiting.jsonValue();
    await expect(startList).toHaveCount(0);

    await page.keyboard.press("Control+K");
    const palette = page.getByRole("dialog", { name: "Палитра команд" });
    await palette.getByRole("combobox").fill("Codex");
    const option = palette.getByRole("option", {
      name: "Запустить Codex",
      exact: true,
    });
    await expect(option).toHaveAttribute("aria-disabled", "true");
    await expect(option).toContainText("Проверяем, установлен ли Codex.");

    const releasedAt = await page.evaluate(() => {
      const now = performance.now();
      (window as unknown as { ADE_TERMINAL_OPEN_FIXTURE: Fixture })
        .ADE_TERMINAL_OPEN_FIXTURE.releaseStart!();
      return now;
    });
    await expect(startList).toContainText("Codex по ключу");
    await expect(option).not.toHaveAttribute("aria-disabled", "true");
    await expect(option).toContainText("Codex по ключу");
    const completeListMs = await page.evaluate(
      (release) => performance.now() - release,
      releasedAt,
    );
    console.log("Start list browser timings", {
      firstStartAnswerMs,
      completeListMs,
    });
  },
);

async function capture(page: Page, info: TestInfo, name: string) {
  await expectColumns(page);
  const layout = await page.evaluate(
    ({ projectTabs, terminalScreen }) => {
      const box = (selector: string) => {
        const rect = document.querySelector(selector)?.getBoundingClientRect();
        return rect?.width && rect.height
          ? { x: rect.x, y: rect.y, width: rect.width, height: rect.height }
          : null;
      };
      const scroll = (selector: string) => {
        const area = document.querySelector(selector);
        return area ? { x: area.scrollLeft, y: area.scrollTop } : null;
      };
      return {
        appHeader: box(".app-header"),
        projectHeader: box(".project-head"),
        projectTabs: box(projectTabs),
        terminalTabs: box(".terminal-tabs-row"),
        terminalFrame: box(terminalScreen),
        dialogueFrame: box(".role-view-dialogue:not([hidden])"),
        scroll: {
          page: { x: window.scrollX, y: window.scrollY },
          pane: scroll(".pane"),
          project: scroll(".project-body"),
        },
      };
    },
    { projectTabs, terminalScreen },
  );
  await shot(page, { path: info.outputPath(`${name}.png`) });
  await writeFile(
    info.outputPath(`${name}.json`),
    JSON.stringify(layout, null, 2),
  );
  expect(layout.projectTabs, "project tab bar measured").not.toBeNull();
  return layout;
}

for (const width of [390, 1024, 1200, 1440, 3433]) {
  const height = width === 3433 ? 1286 : width === 390 ? 844 : 900;
  const cases =
    width >= 1440
      ? ([
          ["terminals", "shell"],
          ["agents", "shell"],
          ["terminals", "role"],
          ["agents", "role"],
        ] as const)
      : ([["terminals", "shell"]] as const);
  for (const [from, kind] of cases) {
    test(`open ${kind} from ${from} at ${width}px`, async ({ page }, info) => {
      await page.setViewportSize({ width, height });
      await open(page, from);
      if (from === "agents" || kind === "role")
        await capture(page, info, "01-entry");
      const screen = page.locator(terminalScreen);
      const creatingRole = kind === "role";
      if (creatingRole) {
        if (from === "terminals")
          await page.getByRole("tab", { name: "Агенты", exact: true }).click();
        const form = page.locator(".single-agent-start:visible");
        await expect(form).toBeVisible();
      } else {
        if (from === "agents")
          await page.getByRole("button", { name: "Все терминалы" }).click();
        await expect(screen).toHaveAttribute("data-attachment", "attached");
      }

      const before = await capture(page, info, "02-before");
      if (creatingRole) {
        await page
          .locator(".single-agent-start:visible button[type=submit]")
          .click();
      } else {
        await page
          .getByRole("button", { name: "Новый терминал", exact: true })
          .click();
      }
      await expect
        .poll(() =>
          page.evaluate(() =>
            Boolean(
              (window as unknown as { ADE_TERMINAL_OPEN_FIXTURE: Fixture })
                .ADE_TERMINAL_OPEN_FIXTURE.release,
            ),
          ),
        )
        .toBe(true);
      await expect(screen).toHaveAttribute("data-attachment", "attached");
      const pending = await capture(page, info, "03-pending");
      await page.evaluate(() =>
        (window as unknown as { ADE_TERMINAL_OPEN_FIXTURE: Fixture })
          .ADE_TERMINAL_OPEN_FIXTURE.release!(),
      );
      const selected = page.locator(".terminal-tabs [aria-selected=true]");
      await expect(selected).toContainText("· 2");
      await expect(screen).toHaveAttribute("data-attachment", "attached");
      const after = await capture(page, info, "04-after");

      if (width < 1440) return;
      for (const layout of [pending, after]) {
        expect.soft(layout.appHeader).toEqual(before.appHeader);
        expect.soft(layout.projectHeader).toEqual(before.projectHeader);
        expect.soft(layout.projectTabs).toEqual(before.projectTabs);
        expect.soft(layout.scroll).toEqual(before.scroll);
      }
      if (creatingRole) {
        expect.soft(after.terminalTabs).toEqual(pending.terminalTabs);
      } else {
        expect.soft(pending.terminalTabs).toEqual(before.terminalTabs);
        expect.soft(pending.terminalFrame).toEqual(before.terminalFrame);
        expect.soft(after.terminalTabs).toEqual(before.terminalTabs);
        expect.soft(after.terminalFrame).toEqual(before.terminalFrame);
      }
    });
  }
}

function expectSplit(layout: Awaited<ReturnType<typeof capture>>) {
  const { terminalFrame, dialogueFrame } = layout;
  expect(terminalFrame, "terminal frame is visible").not.toBeNull();
  expect(dialogueFrame, "Dialogue pane is visible").not.toBeNull();
  expect(terminalFrame!.x + terminalFrame!.width).toBeLessThan(
    dialogueFrame!.x,
  );
  expect(terminalFrame!.y).toBeLessThan(
    dialogueFrame!.y + dialogueFrame!.height,
  );
  expect(dialogueFrame!.y).toBeLessThan(
    terminalFrame!.y + terminalFrame!.height,
  );
}

for (const width of [1024, 1440, 3433]) {
  for (const locale of width === 1024 ? ["ru"] : ["ru", "en"]) {
    for (const title of ["✳ Claude Code", "Codex"]) {
      test(`${title} offers dialogue on recognition at ${width}px in ${locale}`, async ({
        page,
      }, info) => {
        await page.setViewportSize({
          width,
          height: width === 3433 ? 1286 : 900,
        });
        await open(page, "terminals", locale);
        const view = page.locator(".role-views");
        await expect(view).toHaveCount(0);
        await page.evaluate(
          (value) =>
            (
              window as unknown as { ADE_TERMINAL_OPEN_FIXTURE: Fixture }
            ).ADE_TERMINAL_OPEN_FIXTURE.title(value),
          title,
        );
        const split = width >= 1440;
        const screen = page.locator(terminalScreen);
        if (split) {
          await expect(screen).toHaveAttribute("data-attachment", "attached");
        } else {
          const dialogue = view.getByRole("button", {
            name: "Диалог",
            exact: true,
          });
          await expect(dialogue).toBeVisible();
          await dialogue.click();
          await expect(dialogue).toHaveAttribute("aria-pressed", "true");
          await expect(screen).toBeHidden();
        }
        const pane = page.locator(".role-view-dialogue:visible");
        await expect(pane).toContainText(
          locale === "ru"
            ? "Записи сессии пока нет."
            : "There is no session record yet.",
        );
        const empty = await capture(page, info, "01-empty-dialogue");
        if (split) {
          expectSplit(empty);
          await expect(view).toBeHidden();
        }
        await page.evaluate(() =>
          (
            window as unknown as { ADE_TERMINAL_OPEN_FIXTURE: Fixture }
          ).ADE_TERMINAL_OPEN_FIXTURE.exchange(),
        );
        await expect(pane.getByRole("log")).toContainText(prompt);
        await expect(pane.getByRole("log")).toContainText(answer);
        const filled = await capture(page, info, "02-first-exchange");
        if (split) {
          expectSplit(filled);
          await expect(view).toBeHidden();
        } else {
          await view
            .getByRole("button", { name: "Терминал", exact: true })
            .click();
          await expect(screen).toHaveAttribute("data-attachment", "attached");
        }
      });
    }
  }
}

for (const [title, width] of [
  ["✳ Claude Code", 1024],
  ["Codex", 3433],
] as const) {
  test(`${title} stays terminal-only when detected by title at ${width}px`, async ({
    page,
  }) => {
    await page.setViewportSize({ width, height: width === 3433 ? 1286 : 900 });
    await open(page, "terminals");
    await page.evaluate(
      (value) =>
        (
          window as unknown as { ADE_TERMINAL_OPEN_FIXTURE: Fixture }
        ).ADE_TERMINAL_OPEN_FIXTURE.title(value, false),
      title,
    );
    await expect(
      page.locator(".terminal-tabs [aria-selected=true]"),
    ).toContainText(title.replace("✳ ", ""));
    await expect(page.locator(terminalScreen)).toHaveAttribute(
      "data-attachment",
      "attached",
    );
    await expect(page.locator(".role-views")).toHaveCount(0);
    await expect(page.locator(".role-view-dialogue")).toBeHidden();
  });
}
