import { expect, test, type Locator, type Page } from "@playwright/test";
import type { Args, Result } from "../src/ipc/wire";
import type {
  Common_AdapterRole,
  Common_Project,
  Common_Terminal,
  Events_stream_resized,
  Events_stream_snapshot,
  Projects_run_binding,
} from "../src/ipc/wire.generated";
import { expectColumns } from "./support/columns";
import { terminals as agentTerminals } from "./support/control-core";
import { addCoreBridge, shot, type FixtureBuild } from "./support/core-build";

type Snapshot = Result<"project.run.show">;
type Delivery = NonNullable<Snapshot["run"]>["delivery"];
type Locale = "ru" | "en";
type Setup = FixtureBuild & {
  project: Common_Project;
  binding: Projects_run_binding;
  locale: Locale;
  roles: Common_AdapterRole[];
  terminalIds: [string, string];
  initiallyFinished?: boolean;
  roomCase?: "retry" | "pressure";
  /** A running agent in place of the two ended terminals. */
  agentTerminal?: Common_Terminal;
};

const projectId = "01a254bc-f780-7001-8001-82000000001a";
const failureTerminalId = "01a254bc-f780-7005-8001-82000000001a";
const successTerminalId = "01a254bc-f780-7006-8001-82000000001a";
const terminalIds: [string, string] = [failureTerminalId, successTerminalId];
const pmId = "01a254bc-f780-7007-8001-82000000001a";
const leadId = "01a254bc-f780-7008-8001-82000000001a";
const project: Common_Project = {
  id: projectId,
  key: "reverie",
  name: "Reverie",
  path: "/home/user/project/Reverie",
  canonical_path: "/home/user/project/Reverie",
  common_dir: "/home/user/project/Reverie/.git",
  default_branch: "main",
  agent_mode: "team",
  state: "ok",
  summary: {
    worktrees: {
      total: 1,
      sibling: 0,
      external: 0,
      missing: 0,
      possible_survivors: 0,
    },
    terminals: { running: 0 },
  },
  added_at: "2026-12-17T02:40:00.000Z",
};

declare global {
  interface Window {
    adeRunFixture: {
      display: (delivery?: Delivery | "success", active?: boolean) => void;
      /** Another writer saves the run's settings. */
      save: (changed: Partial<Projects_run_binding>) => void;
      /** A finished run of a project that still has no command. */
      runWithoutBinding: () => void;
      starts: unknown[];
      stops: unknown[];
      mail: Args<"mail.send">[];
      attachments: string[];
      openProject: (id?: string) => void;
      fillReadRoom: (count: number) => Promise<number>;
      releaseReadRoom: () => void;
      runReads: { answered: number; refused: number };
    };
  }
}

function bridge(setup: Setup) {
  localStorage.setItem("ade.ui.language.v1", setup.locale);
  const epoch = "01a254bc-f780-7000-8000-820000000000";
  const core = {
    version: setup.build,
    build: setup.build,
    instance_id: epoch,
    boot: "fixture",
    state: "ready",
    started_at: setup.project.added_at,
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
    limits,
    store: {
      state: "ok",
      schema_version: 24,
      path: "/state/ade.sqlite3",
      last_backup: null,
      last_backup_missing: false,
    },
    environment: {
      source: "inherited",
      warning: null,
      read_at: setup.project.added_at,
    },
    git: { available: true, version: null },
    projects_root: "/home/user/project",
  };
  const encoder = new TextEncoder();
  const decoder = new TextDecoder();
  const callbacks = new Map<number, (message: unknown) => void>();
  const subscriptions = new Set<number>();
  const snapshot: Snapshot = { binding: null, run: null };
  const pressureProjects =
    setup.roomCase === "pressure"
      ? [1, 2].map((number) => ({
          ...setup.project,
          id: `01a254bc-f780-7009-8001-00000000000${number}`,
          key: `pressure-${number}`,
          name: `Pressure ${number}`,
          path: `/home/user/project/pressure-${number}`,
          canonical_path: `/home/user/project/pressure-${number}`,
          common_dir: `/home/user/project/pressure-${number}/.git`,
        }))
      : [];
  const projects = [setup.project, ...pressureProjects];
  const held: (() => void)[] = [];
  let pressureRead: (() => void) | undefined;
  let refuseRead = false;
  const ended: Common_Terminal[] = setup.terminalIds.map((id, position) => ({
    id,
    project_id: setup.project.id,
    worktree_id: null,
    cwd: setup.project.path,
    shell: { program: "/bin/bash", args: [] },
    title: setup.binding.label,
    title_user: setup.binding.label,
    title_program: null,
    size: { cols: 80, rows: 24 },
    state: "exited",
    generation: 1,
    process: null,
    exit: {
      reason: "exited",
      status: { kind: "unix_code", code: position ? 0 : 1 },
      forced: false,
      at: setup.project.added_at,
    },
    survivors: "none",
    output_epoch: epoch,
    seq_head: 0,
    attached: 0,
    position,
    created_at: setup.project.added_at,
  }));
  const terminals = setup.agentTerminal ? [setup.agentTerminal] : ended;
  let stream = 0;
  let nextCallback = 0;
  let channel: ((message: unknown) => void) | undefined;
  let index = 0;
  let ev = 1;
  let runSequence = 0;
  const send = (frame: object) => {
    const body = encoder.encode(JSON.stringify(frame));
    const message = new Uint8Array(body.length + 1);
    message.set(body, 1);
    channel?.({ message, index: index++ });
  };
  const update = (notify = true) => {
    if (!notify) return;
    ++ev;
    for (const sub of subscriptions) {
      send({
        t: "evt",
        sub,
        ev,
        name: "project.updated",
        data: { project: setup.project },
      });
    }
  };
  function openProject(id?: string) {
    history.pushState(null, "", id ? `/?project=${id}` : "/");
    window.dispatchEvent(new PopStateEvent("popstate"));
  }
  window.adeRunFixture = {
    display(delivery, active = false) {
      const success = delivery === "success";
      if (active || !snapshot.run) runSequence += 1;
      snapshot.binding = {
        ...setup.binding,
        confirmed: Boolean(delivery) || active,
      };
      snapshot.run =
        delivery || active
          ? {
              id: `01a254bc-f780-7002-8001-${String(runSequence).padStart(12, "0")}`,
              terminal_id:
                success || active
                  ? setup.terminalIds[1]
                  : delivery === "delivered"
                    ? setup.terminalIds[0]
                    : null,
              state: active ? "active" : success ? "succeeded" : "failed",
              exit_code: active ? null : success ? 0 : 1,
              signal: null,
              start_error: null,
              finished_at: active ? null : setup.binding.bound_at + 12000,
              ...(success ? { duration_ms: 12000 } : {}),
              delivery: success ? "none" : (delivery ?? "none"),
              recipient: setup.binding.bound_by,
            }
          : null;
      update(!setup.roomCase || !delivery || success);
    },
    save(changed) {
      snapshot.binding = { ...setup.binding, ...changed };
      update();
    },
    runWithoutBinding() {
      snapshot.binding = null;
      snapshot.run = {
        id: "01a254bc-f780-7002-8001-000000000901",
        terminal_id: setup.terminalIds[1],
        state: "succeeded",
        exit_code: 0,
        signal: null,
        start_error: null,
        finished_at: setup.binding.bound_at + 12000,
        delivery: "none",
        recipient: setup.binding.bound_by,
      };
      update();
    },
    starts: [],
    stops: [],
    mail: [],
    attachments: [],
    openProject,
    async fillReadRoom(count) {
      // These are actual requests from two other project views. Leaving a
      // view does not give the core's place back until its answer arrives.
      const [first, second] = pressureProjects;
      if (!first || !second) throw new Error("Missing pressure projects");
      for (let i = 0; i < count; i++) {
        await new Promise<void>((arrived) => {
          pressureRead = arrived;
          openProject(i % 2 ? second.id : first.id);
        });
      }
      return held.length;
    },
    releaseReadRoom() {
      for (const reply of held.splice(0)) reply();
    },
    runReads: { answered: 0, refused: 0 },
  };
  if (setup.initiallyFinished) window.adeRunFixture.display("success");
  Object.assign(window, {
    isTauri: true,
    ...(setup.agentTerminal ? { ADE_RENDERER: "dom" } : {}),
    __TAURI_INTERNALS__: {
      transformCallback(callback: (message: unknown) => void) {
        const id = ++nextCallback;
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
            return setup.desktop;
          case "list_repositories":
            return [];
          case "core_send":
            break;
          default:
            return null;
        }
        const data = JSON.parse(
          decoder.decode((args as Uint8Array).subarray(1)),
        ) as {
          t: string;
          op: string;
          id: number;
          args: Record<string, unknown>;
        };
        if (data.t === "hello") {
          send({
            t: "welcome",
            protocol: 1,
            core,
            features: ["project_run"],
            limits,
            principal: { kind: "owner", via: "peer" },
            grants: [{ ops: ["*"], scope: { kind: "all" } }],
          });
          return null;
        }
        if (data.t !== "req") return null;
        const reply = (result: object) =>
          send({ t: "res", id: data.id, ev, ok: true, result });
        switch (data.op) {
          case "core.status":
            reply(status);
            break;
          case "events.subscribe": {
            const sub = data.id;
            subscriptions.add(sub);
            reply({
              sub,
              cursor: { epoch, ev },
              snapshot: {
                core: status,
                projects,
                terminals,
                operations: [],
                worktrees: [],
              },
            });
            break;
          }
          case "events.unsubscribe":
            subscriptions.delete(Number(data.args.sub));
            reply({});
            break;
          case "project.list":
            reply({ projects });
            break;
          case "terminal.list":
            reply({ terminals });
            break;
          case "role.list":
            reply({ roles: setup.roles });
            break;
          case "mail.send":
            window.adeRunFixture.mail.push(data.args as Args<"mail.send">);
            reply({ message: {} });
            break;
          case "terminal.attach": {
            const terminal = terminals.find(
              (terminal) => terminal.id === data.args.terminal_id,
            )!;
            window.adeRunFixture.attachments.push(terminal.id);
            reply({
              stream: ++stream,
              mode: data.args.mode ?? "control",
              mode_used: "snapshot",
              generation: terminal.generation,
              state: terminal.state,
              size: terminal.size,
              output_epoch: epoch,
              seq_head: 0,
            });
            if (terminal.state === "running")
              send({
                t: "evt",
                stream,
                name: "stream.snapshot",
                data: {
                  snap: 1,
                  seq: 0,
                  generation: terminal.generation,
                  ...terminal.size,
                  encoding: "vt-replay-1",
                  bytes: 0,
                } satisfies Events_stream_snapshot["data"],
              });
            break;
          }
          case "terminal.resize": {
            // As the core does: the program's grid takes the window's size.
            const { cols, rows } = data.args as Args<"terminal.resize">;
            reply({ size: { cols, rows } });
            send({
              t: "evt",
              stream: data.args.stream,
              name: "stream.resized",
              data: {
                seq: 0,
                cols,
                rows,
              } satisfies Events_stream_resized["data"],
            });
            break;
          }
          case "terminal.detach":
            reply({});
            break;
          case "worktree.list":
            reply({ worktrees: [] });
            break;
          case "project.run.show":
            if (
              pressureProjects.some(({ id }) => id === data.args.project_id)
            ) {
              held.push(() => reply({ binding: null, run: null }));
              pressureRead?.();
              pressureRead = undefined;
              break;
            }
            if (refuseRead) {
              refuseRead = false;
              window.adeRunFixture.runReads.refused++;
              send({
                t: "res",
                id: data.id,
                ev,
                ok: false,
                error: {
                  code: "too_many_requests",
                  message: "Too many requests in flight",
                  admitted: false,
                  retryable: true,
                  details: { limit: limits.max_inflight },
                },
              });
              break;
            }
            window.adeRunFixture.runReads.answered++;
            reply(snapshot);
            break;
          case "project.run.start":
            window.adeRunFixture.starts.push(data.args);
            refuseRead = setup.roomCase === "retry";
            snapshot.run = null;
            window.adeRunFixture.display("offline");
            send({
              t: "res",
              id: data.id,
              ev,
              ok: false,
              error: {
                code: "unavailable",
                message: "Fixture launch failed",
                retryable: false,
                admitted: true,
                details: {},
              },
            });
            break;
          case "project.run.stop":
            window.adeRunFixture.stops.push(data.args);
            if (snapshot.run) snapshot.run.state = "stopped";
            update();
            reply({});
            break;
          default:
            send({
              t: "res",
              id: data.id,
              ev,
              ok: false,
              error: {
                code: "unsupported",
                message: data.op,
                retryable: false,
                admitted: false,
                details: {},
              },
            });
        }
        return null;
      },
    },
  });
}

async function expectWindow(page: Page, width: number) {
  if (width === 390) return;
  await expectColumns(page);
  await expect(page.locator(".rail .project-list")).toBeVisible();
}

async function splitWords(page: Page) {
  return page
    .locator(
      ".run-summary, .run-tooltip, .project-tabs, .project-run-dialog .team-dialog-actions",
    )
    .evaluateAll((regions) => {
      const split: string[] = [];
      for (const region of regions) {
        if (!region.getClientRects().length) continue;
        const walker = document.createTreeWalker(region, NodeFilter.SHOW_TEXT);
        const range = document.createRange();
        for (let node = walker.nextNode(); node; node = walker.nextNode()) {
          for (const match of (node.textContent ?? "").matchAll(
            /\p{L}{2,}/gu,
          )) {
            range.setStart(node, match.index);
            range.setEnd(node, match.index + match[0].length);
            if (range.getClientRects().length > 1) split.push(match[0]);
          }
        }
      }
      return split;
    });
}

for (const locale of ["ru", "en"] as const) {
  const ru = locale === "ru";
  const label = ru ? "Сборка" : "Build";
  const run = ru ? "Запустить" : "Run";
  const ask = ru ? "Попросить агента" : "Ask an agent";
  const outputName = ru
    ? "Открыть вывод последнего запуска"
    : "Open last run output";
  const unboundHint = ru
    ? "Команду для этой кнопки ещё не выбрали"
    : "No command has been chosen for this button yet";
  const singleGuidance = ru
    ? "Напишите агенту в терминале, какую команду запускать"
    : "Tell the agent in the terminal which command to run";
  const binding: Projects_run_binding = {
    revision: "01a254bc-f780-7003-8001-82000000001a",
    label,
    command: "bun run build",
    worktree_id: null,
    bound_by: {
      role_id: "01a254bc-f780-7004-8001-82000000001a",
      client: "codex",
      title: ru ? "Разработка" : "Development",
    },
    bound_at: Date.parse(project.added_at),
    terms: { cwd: project.path, shell: "/bin/bash" },
    confirmed: false,
  };
  const role = (key: string, id: string): Common_AdapterRole => ({
    key,
    id,
    title: key,
    project_id: projectId,
    client: "codex",
    model: null,
    effort: null,
    worktree_id: null,
    terminal_id: null,
    session: null,
    history: [],
    state: "never_started",
    created_at: project.added_at,
    updated_at: project.added_at,
    removed_at: null,
  });
  const roles = [role("lead", leadId), ...(ru ? [role("pm", pmId)] : [])];

  if (!ru) {
    async function openRun(
      page: Page,
      roomCase: NonNullable<Setup["roomCase"]>,
      fill = 56,
    ) {
      await addCoreBridge(page, bridge, {
        project,
        binding,
        locale,
        roles,
        terminalIds,
        initiallyFinished: true,
        roomCase,
      });
      await page.clock.install();
      if (roomCase === "pressure") {
        await page.goto("/");
        await expect(
          page
            .locator(".project-list")
            .getByText(project.name, { exact: true }),
        ).toBeVisible();
        const held = await page.evaluate(
          (count) => window.adeRunFixture.fillReadRoom(count),
          fill,
        );
        expect(held).toBe(fill);
        await page.evaluate(
          (id) => window.adeRunFixture.openProject(id),
          projectId,
        );
      } else {
        await page.goto(`/?project=${projectId}`);
      }
      await page.clock.pauseAt(await page.evaluate(() => Date.now() + 1000));
      return page.locator(".run-control").getByRole("button", { name: label });
    }

    function runReads(page: Page) {
      return page.evaluate(() => window.adeRunFixture.runReads);
    }

    test("Run retries its read after a refusal before admission", async ({
      page,
    }) => {
      const button = await openRun(page, "retry");
      await button.click();
      await expect
        .poll(() => runReads(page))
        .toEqual({ answered: 1, refused: 1 });
      await page.clock.runFor(250);
      await expect
        .poll(() => runReads(page))
        .toEqual({ answered: 2, refused: 1 });
      await expect(page.locator(".run-summary")).toContainText("when started");
      await expect(button).toBeEnabled();
    });

    test("Run reads on opening while 56 requests are held", async ({
      page,
    }) => {
      const button = await openRun(page, "pressure");
      await expect(button).toBeEnabled();
      expect(await runReads(page)).toEqual({ answered: 1, refused: 0 });
    });

    test("Run refreshes after a press while 56 requests are held", async ({
      page,
    }) => {
      const button = await openRun(page, "pressure");
      await expect(button).toBeEnabled();
      await page.evaluate(() => window.adeRunFixture.save({}));
      await page.clock.runFor(250);
      expect(await runReads(page)).toEqual({ answered: 1, refused: 0 });
      await button.click();
      await expect
        .poll(() => runReads(page))
        .toEqual({ answered: 2, refused: 0 });
      await expect(page.locator(".run-summary")).toContainText("when started");
      await expect(button).toBeEnabled();
    });

    test("Run cancels its unsent read when leaving the project", async ({
      page,
    }) => {
      await openRun(page, "pressure", 64);
      const view = page.locator(`[data-project-page="${projectId}"]`);
      await expect(view).toBeVisible();
      expect(await runReads(page)).toEqual({ answered: 0, refused: 0 });
      await page.evaluate(() => window.adeRunFixture.openProject());
      await expect(view).toHaveCount(0);
      await page.evaluate(() => window.adeRunFixture.releaseReadRoom());
      await page.clock.runFor(1000);
      expect(await runReads(page)).toEqual({ answered: 0, refused: 0 });
    });
  }

  for (const width of [390, 1024, 1200, 1440]) {
    test(`project Run in ${locale} at ${width}px`, async ({ page }, info) => {
      await page.setViewportSize({ width, height: width === 390 ? 844 : 900 });
      await addCoreBridge(page, bridge, {
        project,
        binding,
        locale,
        roles,
        terminalIds,
      });
      await page.clock.install();
      await page.goto(`/?project=${projectId}`);
      await expectWindow(page, width);
      const control = page.locator(".run-control");
      const status = page.locator(".run-summary");
      const tooltip = page.locator(".project-head-main .run-tooltip");
      const lastOutput = control.getByRole("link", { name: outputName });
      const overview = page.getByRole("tab", {
        name: ru ? "Обзор" : "Overview",
        exact: true,
      });
      const terminalPanel = page.locator(".project-terminals .terminal-panel");
      const tabs = page.getByRole("tablist", {
        name: ru ? "Разделы проекта" : "Project tabs",
      });
      const tabTop = () =>
        tabs.evaluate((row) => row.getBoundingClientRect().top);
      await expect(control.getByRole("button", { name: run })).toBeDisabled();
      await control.hover();
      await expect(tooltip).toBeVisible();
      await expect(
        tooltip.getByText(unboundHint, { exact: true }),
      ).toBeVisible();
      if (width === 390) {
        const dimensions = await tabs.evaluate((row) => ({
          width: row.clientWidth,
          scroll: row.scrollWidth,
          rows: new Set(
            Array.from(
              row.querySelectorAll("[role=tab]"),
              (tab) => tab.getBoundingClientRect().top,
            ),
          ).size,
        }));
        expect(dimensions.scroll).toBeGreaterThan(dimensions.width);
        expect(dimensions.rows).toBe(1);
      }

      const capture = async (state: string) => {
        await expectColumns(page);
        await shot(page, {
          path: info.outputPath(`run-${state}-${locale}-${width}.png`),
        });
      };
      await expect(tooltip.getByRole("button", { name: ask })).toBeVisible();
      await expect.poll(() => splitWords(page)).toEqual([]);
      await capture("unbound");
      await tooltip.getByRole("button", { name: ask }).click();
      await expect(tooltip.getByRole("status")).toHaveText(
        ru ? "Запрос отправлен." : "Request sent.",
      );
      await expect
        .poll(() => page.evaluate(() => window.adeRunFixture.mail))
        .toMatchObject([
          {
            project_id: projectId,
            to: { kind: "role", role_id: ru ? pmId : leadId },
            kind: "note",
            text: expect.stringContaining("ade project run set"),
          },
        ]);
      await page.evaluate(() => window.adeRunFixture.display());
      const bound = control.getByRole("button", { name: label });
      await bound.hover();
      await expect(tooltip).toBeVisible();
      await expect(tooltip).toHaveText(binding.command);
      await bound.click();
      const dialog = page.getByRole("dialog");
      const padded = await dialog
        .locator(".team-dialog-body")
        .evaluate((body) => {
          const style = getComputedStyle(body);
          return [
            style.paddingBlockStart,
            style.paddingBlockEnd,
            style.paddingInlineStart,
            style.paddingInlineEnd,
          ].every((padding) => Number.parseFloat(padding) > 0);
        });
      expect(padded).toBe(true);
      await expect(dialog).toContainText(binding.command);
      await expect(dialog).toContainText(binding.terms.cwd);
      await expect(dialog).toContainText(
        ru ? "Привязал Codex" : "Bound by Codex",
      );
      await expect(
        dialog.getByRole("button", { name: ru ? "Изменить" : "Edit" }),
      ).toBeVisible();
      const confirmRun = dialog.getByRole("button", { name: run });
      await expect(confirmRun).toHaveCSS("background-image", /gradient\(/);
      await page.mouse.move(0, 0);
      await expect(tooltip).toBeHidden();
      await expect(status).toBeHidden();
      await page.clock.pauseAt(await page.evaluate(() => Date.now() + 30_000));
      const beforeRun = await tabTop();
      await expect.poll(() => splitWords(page)).toEqual([]);
      await capture("confirm");

      await confirmRun.click();
      await page.mouse.move(0, 0);
      await expect(status).toContainText(
        ru ? "агент не запущен" : "when started",
      );
      await expect(tooltip).toBeHidden();
      await expect.poll(tabTop).toBe(beforeRun);
      await expect(
        status.getByRole("button", {
          name: ru ? "Запустить агента" : "Start agent",
        }),
      ).toBeVisible();
      await expect
        .poll(() => page.evaluate(() => window.adeRunFixture.starts))
        .toMatchObject([
          { revision: binding.revision, confirm: binding.terms },
        ]);
      await expect.poll(() => splitWords(page)).toEqual([]);
      await capture("offline");

      await bound.click();
      await expect
        .poll(() => page.evaluate(() => window.adeRunFixture.starts.length))
        .toBe(2);
      expect(
        await page.evaluate(() => window.adeRunFixture.starts[1]),
      ).not.toHaveProperty("confirm");
      await expect(status).toContainText(
        ru ? "агент не запущен" : "when started",
      );
      // The next two project updates report delivery of the same failed run.
      // They can change the message, but must leave the original deadline.
      await page.clock.fastForward(5_000);
      await page.evaluate(() => window.adeRunFixture.display("queued"));
      await expect(status).toContainText(ru ? /в очереди/i : "queued");
      await capture("queued");
      await page.evaluate(() => window.adeRunFixture.display("delivered"));
      await expect(status).toContainText(
        ru ? "передана Codex (Разработка)" : "sent to Codex (Development)",
      );
      await expect(status).toContainText(ru ? "код выхода 1" : "exit code 1");
      await bound.hover();
      await expect(tooltip).toBeVisible();
      await expect
        .poll(async () => {
          const [hint, summary] = await Promise.all([
            tooltip.boundingBox(),
            status.boundingBox(),
          ]);
          return hint && summary && hint.y + hint.height <= summary.y;
        })
        .toBe(true);
      await page.mouse.move(0, 0);
      await expect(tooltip).toBeHidden();
      await expect.poll(() => splitWords(page)).toEqual([]);
      await capture("failure");
      const openOutput = async (link: Locator, id: string) => {
        await expect(link).toHaveAttribute(
          "href",
          new RegExp(`terminal=${id}$`),
        );
        await link.click();
        await expect(
          page.locator(`[role="tab"][data-terminal="${id}"]`),
        ).toHaveAttribute("aria-selected", "true");
        await expect
          .poll(() => page.evaluate(() => window.adeRunFixture.attachments))
          .toContain(id);
        await page.clock.runFor(32);
        await expect(terminalPanel).toBeVisible();
        await expect(status).toBeHidden();
      };
      await openOutput(
        status.getByRole("link", {
          name: ru
            ? "Ошибка · передана Codex (Разработка) · код выхода 1"
            : "Failed · sent to Codex (Development) · exit code 1",
          exact: true,
        }),
        failureTerminalId,
      );
      await overview.click();
      await expect(status).toBeVisible();
      await page.clock.fastForward(5_000);
      await expect(status).toBeHidden();
      await expect(lastOutput).toBeVisible();
      await page.evaluate(() => window.adeRunFixture.display());
      await expect(status).toBeHidden();
      await expect(lastOutput).toBeHidden();
      const beforeSuccess = await tabTop();
      await page.evaluate(() => window.adeRunFixture.display("success"));
      const success = ru ? "Успешно · 12 с" : "Succeeded · 12 s";
      const successOutput = status.getByRole("link", {
        name: success,
        exact: true,
      });
      await expect(successOutput).toBeVisible();
      await expect.poll(tabTop).toBe(beforeSuccess);
      await expect.poll(() => splitWords(page)).toEqual([]);
      await capture("success");
      await openOutput(successOutput, successTerminalId);
      await overview.click();
      await expect(successOutput).toBeVisible();
      await page.clock.fastForward(10_000);
      await expect(status).toBeHidden();
      await expect(lastOutput).toBeVisible();
      await page.clock.resume();

      await page.locator("#project-title").focus();
      await page.keyboard.press("Tab");
      await expect(bound).toBeFocused();
      await expect(tooltip).toBeVisible();
      await expect(tooltip).toHaveText(binding.command);
      await expect.poll(() => splitWords(page)).toEqual([]);
      await capture("keyboard");
      await page.keyboard.press("Tab");
      await expect(tooltip).toBeHidden();

      await openOutput(lastOutput, successTerminalId);
      await page.evaluate(() => window.adeRunFixture.display(undefined, true));
      const stop = control.getByRole("button", {
        name: ru ? "Остановить" : "Stop",
      });
      await expect(stop).toBeVisible();
      await expect(terminalPanel).toBeVisible();
      await expect(status).toBeHidden();
      await capture("terminal-active");
      await stop.click();
      await page.mouse.move(0, 0);
      await expect(bound).toBeVisible();
      await expect(lastOutput).toBeVisible();
      await expect(terminalPanel).toBeVisible();
      await expect(status).toBeHidden();
      await capture("terminal-finished");
      await expect
        .poll(() => page.evaluate(() => window.adeRunFixture.stops.length))
        .toBe(1);
      await overview.click();
      await expect(status).toContainText(ru ? "Остановлено" : "Stopped");
      await status
        .getByRole("button", {
          name: ru ? "Скрыть результат запуска" : "Dismiss run status",
        })
        .click();
      await expect(status).toBeHidden();
      await expect(bound).toBeFocused();
    });
  }

  // What no language changes runs in one.
  if (ru)
    test(
      `stored run output in ${locale} opens without a toast`,
      { tag: "@nightly-webkit" },
      async ({ page }) => {
        await addCoreBridge(page, bridge, {
          project,
          binding,
          locale,
          roles,
          terminalIds,
          initiallyFinished: true,
        });
        await page.goto(`/?project=${projectId}`);
        const output = page
          .locator(".run-control")
          .getByRole("link", { name: outputName });
        await expect(output).toHaveAttribute(
          "href",
          new RegExp(`terminal=${successTerminalId}$`),
        );
        await expect(page.locator(".run-summary")).toBeHidden();
        await output.click();
        await expect(
          page.locator(`[role="tab"][data-terminal="${successTerminalId}"]`),
        ).toHaveAttribute("aria-selected", "true");
        await expect(page.locator(".run-summary")).toBeHidden();
      },
    );

  // Neither the words nor the width decide where the hint stands.
  if (ru)
    test(
      "the hint of an unbound Run moves nothing on the page (ADE-720)",
      { tag: "@webkit" },
      async ({ page }) => {
        const [agent] = agentTerminals;
        await page.setViewportSize({ width: 1440, height: 900 });
        await addCoreBridge<Setup>(page, bridge, {
          project,
          binding,
          locale,
          roles: roles.map((each) =>
            each.id === leadId
              ? {
                  ...each,
                  client: "claude_code",
                  terminal_id: agent!.id,
                  state: "waiting_input",
                }
              : each,
          ),
          terminalIds,
          agentTerminal: {
            ...agent!,
            project_id: projectId,
            accounts: undefined,
            size: { cols: 40, rows: 12 },
            agent: {
              ...agent!.agent!,
              role_id: leadId,
              state: "waiting_input",
            },
          },
        });
        await page.goto(`/?project=${projectId}&tab=terminals`);
        const unbound = page
          .locator(".run-control")
          .getByRole("button", { name: run });
        const tooltip = page.locator(".project-head-main .run-tooltip");
        const askAgent = tooltip.getByRole("button", { name: ask });
        const screen = page.locator(".project-terminals .terminal-screen");
        await expect(screen).toHaveAttribute("data-attachment", "attached");
        // The agent's window has taken the size of the page's terminal.
        await expect(screen).not.toHaveAttribute("data-cols", "40");
        await page.evaluate(() => document.fonts.ready.then(() => undefined));
        const layout = () =>
          page.evaluate(async () => {
            // The terminal takes a new height a frame after its box.
            for (let frame = 0; frame < 3; frame += 1)
              await new Promise(requestAnimationFrame);
            const box = (selector: string) => {
              const { x, y, width, height } = document
                .querySelector(selector)!
                .getBoundingClientRect();
              return { x, y, width, height };
            };
            const terminal = ".project-terminals .terminal-screen";
            const { cols, rows } =
              document.querySelector<HTMLElement>(terminal)!.dataset;
            return {
              tabs: box(".project-tabs"),
              role: box(".project-terminals .role-tab-header"),
              terminal: box(terminal),
              cols,
              rows,
            };
          });
        const before = await layout();
        await expect(tooltip).toBeHidden();

        await unbound.hover();
        await expect(tooltip).toBeVisible();
        expect(await layout()).toEqual(before);
        // It lies over the tabs and the terminal, not under them.
        expect(
          await tooltip.evaluate((hint) => {
            const { left, right, bottom } = hint.getBoundingClientRect();
            return [left + 16, right - 16].map((x) =>
              hint.contains(document.elementFromPoint(x, bottom - 4)),
            );
          }),
        ).toEqual([true, true]);

        // A pixel at a time: the hint stays open between the two buttons.
        const from = (await unbound.boundingBox())!;
        const hint = (await tooltip.boundingBox())!;
        const to = (await askAgent.boundingBox())!;
        await page.mouse.move(from.x + from.width / 2, hint.y + 8, {
          steps: 40,
        });
        await page.mouse.move(to.x + to.width / 2, to.y + to.height / 2, {
          steps: 10,
        });
        await expect(tooltip).toBeVisible();
        await askAgent.click();
        await expect(tooltip.getByRole("status")).toHaveText(
          "Запрос отправлен.",
        );
        expect(await layout()).toEqual(before);

        await page.locator("#project-title").click();
        await expect(tooltip).toBeHidden();
        expect(await layout()).toEqual(before);
      },
    );

  // At 1440 the hint covers the tabs; when it closes is behaviour, not looks.
  if (ru)
    test(
      "the hint of an unbound Run closes as the mouse leaves it (ADE-720)",
      { tag: "@chromium" },
      async ({ page }) => {
        await page.setViewportSize({ width: 1440, height: 900 });
        await addCoreBridge<Setup>(page, bridge, {
          project,
          binding,
          locale,
          roles,
          terminalIds,
        });
        await page.goto(`/?project=${projectId}`);
        const unbound = page
          .locator(".run-control")
          .getByRole("button", { name: run });
        const tooltip = page.locator(".project-head-main .run-tooltip");
        const words = tooltip.getByText(unboundHint, { exact: true });
        const askAgent = tooltip.getByRole("button", { name: ask });
        const code = page.getByRole("tab", { name: "Код", exact: true });
        const textLeft = (part: Locator) =>
          part.evaluate((element) => {
            const range = document.createRange();
            range.selectNodeContents(element);
            return range.getBoundingClientRect().left;
          });
        const covered = async () => {
          const { x, y, width, height } = (await code.boundingBox())!;
          return tooltip.evaluate(
            (hint, [left, top]) =>
              hint.contains(document.elementFromPoint(left!, top!)),
            [x + width / 2, y + height / 2],
          );
        };

        await unbound.hover();
        await expect(tooltip).toBeVisible();
        expect(await textLeft(askAgent)).toBeCloseTo(await textLeft(words), 1);

        // A press opens it for longer than the mouse stays; over the strip to
        // the hint, a pixel at a time, it holds.
        await page.mouse.down();
        await page.mouse.up();
        const from = (await unbound.boundingBox())!;
        const hint = (await tooltip.boundingBox())!;
        await page.mouse.move(from.x + from.width / 2, hint.y + 8, {
          steps: 40,
        });
        await expect(tooltip).toBeVisible();
        expect(await covered()).toBe(true);

        // Read once, without waiting: it closes at once.
        await page.locator("#project-title").hover();
        expect(await tooltip.isVisible()).toBe(false);
        await code.click();
        await expect(code).toHaveAttribute("aria-selected", "true");

        await unbound.hover();
        await expect(tooltip).toBeVisible();
        await page.keyboard.press("Escape");
        await expect(tooltip).toBeHidden();
        expect(
          await unbound.evaluate((button) => button.matches(":hover")),
        ).toBe(true);
      },
    );

  // ADE-823. Every event of the project reads the run again, and the answer is
  // a new object each time: what did not change in it must not act.
  if (ru)
    test(
      "typed run settings stay through an event of the project (ADE-823)",
      { tag: "@chromium" },
      async ({ page }) => {
        await addCoreBridge(page, bridge, {
          project,
          binding,
          locale,
          roles,
          terminalIds,
        });
        await page.goto(`/?project=${projectId}&tab=settings`);
        await page.evaluate(() => window.adeRunFixture.display());
        const settings = page.locator(".project-run-settings");
        const name = settings.locator("input");
        const command = settings.locator("textarea");
        await expect(name).toHaveValue(label);
        await expect(command).toHaveValue(binding.command);
        await name.fill("Мой набор");
        await command.fill("bun run half");

        // The same saved revision, with a finished run beside it: its output
        // link shows that the page has drawn the new read.
        await page.evaluate(() => window.adeRunFixture.display("success"));
        await expect(
          page.locator(".run-control").getByRole("link", { name: outputName }),
        ).toBeVisible();
        await expect(name).toHaveValue("Мой набор");
        await expect(command).toHaveValue("bun run half");

        await page.evaluate(() =>
          window.adeRunFixture.save({
            revision: "01a254bc-f780-7009-8001-82000000001a",
            label: "Тесты",
            command: "bun test",
          }),
        );
        await expect(name).toHaveValue("Тесты");
        await expect(command).toHaveValue("bun test");
      },
    );

  if (ru)
    test(
      "a sent request stays sent through an event of the project (ADE-823)",
      { tag: "@chromium" },
      async ({ page }) => {
        await addCoreBridge(page, bridge, {
          project,
          binding,
          locale,
          roles,
          terminalIds,
        });
        await page.goto(`/?project=${projectId}`);
        const control = page.locator(".run-control");
        const unbound = control.getByRole("button", { name: run });
        const tooltip = page.locator(".project-head-main .run-tooltip");
        const askAgent = tooltip.getByRole("button", { name: ask });
        const answer = tooltip.locator('[role="status"]');
        const sent = () =>
          page.evaluate(() => window.adeRunFixture.mail.length);
        await unbound.hover();
        await askAgent.click();
        await expect(answer).toHaveText("Запрос отправлен.");
        await expect.poll(sent).toBe(1);

        await page.evaluate(() => window.adeRunFixture.runWithoutBinding());
        await expect(
          control.getByRole("link", { name: outputName }),
        ).toBeVisible();
        await expect(answer).toHaveText("Запрос отправлен.");
        await unbound.hover();
        await expect(askAgent).toBeDisabled();
        await askAgent.click({ force: true });
        expect(await sent()).toBe(1);
      },
    );

  if (ru)
    test.describe("a phone's run hint", () => {
      test.use({
        viewport: { width: 390, height: 844 },
        isMobile: true,
        hasTouch: true,
      });

      test(
        "a tapped hint stays open through an event of the project (ADE-823)",
        { tag: "@webkit" },
        async ({ page }) => {
          await addCoreBridge(page, bridge, {
            project,
            binding,
            locale,
            roles,
            terminalIds,
          });
          await page.goto(`/?project=${projectId}`);
          const control = page.locator(".run-control");
          const tooltip = page.locator(".project-head-main .run-tooltip");
          await control.getByRole("button", { name: run }).tap({ force: true });
          await expect(tooltip).toHaveAttribute("data-open", "true");

          await page.evaluate(() => window.adeRunFixture.runWithoutBinding());
          await expect(
            control.getByRole("link", { name: outputName }),
          ).toBeVisible();
          await expect(tooltip).toHaveAttribute("data-open", "true");
        },
      );
    });

  test.describe(`project Run touch in ${locale}`, () => {
    test.use({
      viewport: { width: 390, height: 844 },
      isMobile: true,
      hasTouch: true,
    });

    test("tapping unbound Run shows the hint", async ({ page }, info) => {
      await addCoreBridge(page, bridge, {
        project,
        binding,
        locale,
        roles,
        terminalIds,
      });
      await page.goto(`/?project=${projectId}`);
      const unbound = page
        .locator(".run-control")
        .getByRole("button", { name: run });
      const tooltip = page.locator(".project-head-main .run-tooltip");
      await expect(unbound).toBeDisabled();
      expect(
        await page.evaluate(() => matchMedia("(hover: none)").matches),
      ).toBe(true);
      await expect(tooltip).toBeHidden();

      // The aria-disabled button still accepts a tap to explain why it is disabled.
      await unbound.tap({ force: true });
      await expect(tooltip).toBeVisible();
      await expect(
        tooltip.getByText(unboundHint, { exact: true }),
      ).toBeVisible();
      await expect(tooltip.getByRole("button", { name: ask })).toBeVisible();
      await expect.poll(() => splitWords(page)).toEqual([]);
      await shot(page, {
        path: info.outputPath(`run-unbound-tap-${locale}-390.png`),
      });

      await unbound.tap({ force: true });
      await expect(tooltip).toBeHidden();
    });
  });

  for (const width of [390, 1024, 1200, 1440]) {
    test.describe(`single-agent Run in ${locale} at ${width}px`, () => {
      test.use({
        viewport: { width, height: width === 390 ? 844 : 900 },
        isMobile: width === 390,
        hasTouch: width === 390,
      });
      test("shows terminal guidance for unbound Run", async ({
        page,
      }, info) => {
        await addCoreBridge(page, bridge, {
          project: { ...project, agent_mode: "single" },
          binding,
          locale,
          roles: [role("agent", leadId)],
          terminalIds,
        });
        await page.goto(`/?project=${projectId}`);
        await expectWindow(page, width);
        const unbound = page
          .locator(".run-control")
          .getByRole("button", { name: run });
        const hint = page.locator(".run-tooltip");
        await expect(unbound).toBeDisabled();
        if (width === 390) await unbound.tap({ force: true });
        else await unbound.hover();
        await expect(hint.getByRole("tooltip")).toHaveText(unboundHint);
        await expect(
          hint.getByText(singleGuidance, { exact: true }),
        ).toBeVisible();
        await expect(hint.getByRole("button")).toHaveCount(0);
        await expect.poll(() => splitWords(page)).toEqual([]);
        await expectColumns(page);
        await shot(page, {
          path: info.outputPath(`run-unbound-single-${locale}-${width}.png`),
        });
      });
    });
  }
}
