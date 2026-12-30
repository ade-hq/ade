import { expect, test, type Page } from "@playwright/test";
import type { Result } from "../src/ipc/wire";
import type {
  Common_AdapterRole,
  Common_Project,
  Common_TaskMail,
  Common_Terminal,
} from "../src/ipc/wire.generated";
import {
  epoch,
  leadRole,
  project,
  roles,
  teamId,
  terminals,
  workerTerminal,
} from "./support/control-core";
import { addCoreBridge, type FixtureBuild } from "./support/core-build";

const pmTerminal = "01a254bc-f780-7002-8002-5eed00000018";
const workspace = project(teamId, "request-room", "Request Room", "team");
const worker = terminals.find(({ id }) => id === workerTerminal)!;
const pm = roles.find(({ id }) => id === leadRole)!;

type Setup = FixtureBuild & {
  project: Common_Project;
  terminals: Common_Terminal[];
  roles: Common_AdapterRole[];
  epoch: string;
  slowRunReads: boolean;
  refusePmReads?: boolean;
  reader?: "decision.list" | "agent.question" | "strictness.get" | "project.ci";
  press?: "strictness" | "page-retry" | "page-more" | "status";
};

type Pending = { operation: string; ageMs: number };
type Refusal = { operation: string; pending: number; occupants: Pending[] };

declare global {
  interface Window {
    adeRequestRoom: {
      publish: () => Promise<void>;
      releasePm: () => void;
      releaseRun: () => void;
      publishReader: (count?: number) => Promise<void>;
      releaseReader: () => void;
      refuseReader: () => void;
      read: () => {
        pending: Pending[];
        limits: Refusal[];
        runReads: number;
        readerReads: number;
        refusedPm: string[];
      };
    };
  }
}

function bridge(setup: Setup) {
  const { project, terminals, roles, epoch } = setup;
  localStorage.setItem("ade.ui.language.v1", "en");
  const core = {
    version: setup.build,
    build: setup.build,
    instance_id: epoch,
    boot: "fixture",
    state: "ready",
    started_at: project.added_at,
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
    store: { state: "ok", schema_version: 24, path: "/state/ade.sqlite3" },
    environment: { source: "inherited", read_at: project.added_at },
    git: { available: true, version: null },
    projects_root: "/home/user/project",
  };
  const encoder = new TextEncoder();
  const decoder = new TextDecoder();
  const callbacks = new Map<number, (message: unknown) => void>();
  const subscriptions = new Set<number>();
  const pending = new Map<number, { operation: string; since: number }>();
  const refusals = new Map<string, Refusal>();
  const held: (() => void)[] = [];
  const heldReader: ((refused?: boolean) => void)[] = [];
  const refusedPm = new Set<string>();
  let refusePm = setup.refusePmReads;
  let runReads = 0;
  let holding = false;
  let holdEventRead = false;
  let refuseStatusCi = setup.press === "status";
  let strictness: "usual" | "draft" = "usual";
  let readerReads = 0;
  let revision = 0;
  let nextCallback = 0;
  let channel: ((message: unknown) => void) | undefined;
  let index = 0;
  let ev = 1;
  let stream = 0;

  function send(frame: object) {
    const bytes = encoder.encode(JSON.stringify(frame));
    const message = new Uint8Array(bytes.length + 1);
    message.set(bytes, 1);
    channel?.({ message, index: index++ });
  }

  function occupants(): Pending[] {
    const now = performance.now();
    return Array.from(pending.values(), ({ operation, since }) => ({
      operation,
      ageMs: Math.round(now - since),
    }));
  }

  function paint(text: string) {
    const bytes = encoder.encode(text);
    const message = new Uint8Array(17 + bytes.length);
    message[0] = 1;
    const header = new DataView(message.buffer, 1);
    header.setUint8(0, 2);
    header.setUint8(1, 1);
    header.setUint32(4, stream);
    message.set(bytes, 17);
    channel?.({ message, index: index++ });
  }

  window.adeRequestRoom = {
    async publish() {
      holding = setup.slowRunReads;
      for (let tick = 0; tick < 68; tick += 1) {
        const terminal = terminals[tick % terminals.length]!;
        ++ev;
        for (const sub of subscriptions)
          send({
            t: "evt",
            sub,
            ev,
            name: "terminal.updated",
            data: { terminal },
          });
        await new Promise<void>((resolve) =>
          requestAnimationFrame(() => resolve()),
        );
      }
    },
    releasePm() {
      refusePm = false;
    },
    releaseRun() {
      holding = false;
      for (const reply of held.splice(0)) reply();
    },
    async publishReader(count = 12) {
      if (setup.press) holdEventRead = true;
      // The Status Retry alert has appeared. Hold the read from this event.
      refuseStatusCi = false;
      for (let update = 0; update < count; update++) {
        revision++;
        ev++;
        for (const sub of subscriptions) {
          if (setup.press === "status") {
            send({
              t: "evt",
              sub,
              ev,
              name: "project.updated",
              data: { project },
            });
            continue;
          }
          const change =
            setup.reader === "decision.list"
              ? {
                  name: "owner_pages.changed",
                  data: { project_id: project.id, section: "decisions" },
                }
              : setup.reader === "agent.question"
                ? { name: "terminal.updated", data: { terminal: terminals[0] } }
                : {
                    // The card refreshes its read receipts when the core
                    // updates a role's notice. The waiting list reads the
                    // provider state on a separate strictness.updated event.
                    name: "mail.updated",
                    data: {
                      message: {
                        id: project.id,
                        project_id: project.id,
                        task_id: null,
                        origin: { installation_id: epoch },
                        from: { kind: "core" },
                        to: { kind: "role", role_id: roles[0]!.id },
                        kind: "notice",
                        notice: {
                          event: "strictness_changed",
                          n: null,
                          assignment_id: null,
                          receipt_id: null,
                        },
                        text: "The project's review step changed.",
                        reply_to: null,
                        sent_at: project.added_at,
                        delivery: {
                          state: "queued",
                          reach: "waiting",
                          deliveries: 0,
                          delivered_at: null,
                          acked_at: null,
                          nudge: null,
                          failed: null,
                        },
                      } satisfies Common_TaskMail,
                    },
                  };
          send({ t: "evt", sub, ev, ...change });
        }
        await new Promise<void>((resolve) =>
          requestAnimationFrame(() => resolve()),
        );
      }
    },
    releaseReader() {
      heldReader.shift()?.();
    },
    refuseReader() {
      heldReader.shift()?.(true);
    },
    read: () => ({
      pending: occupants(),
      limits: [...refusals.values()],
      runReads,
      readerReads,
      refusedPm: [...refusedPm],
    }),
  };

  Object.assign(window, {
    isTauri: true,
    ADE_RENDERER: "dom",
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
          case "core_request_problem": {
            const problem = args as {
              operation: string;
              pending: number;
              kind: string;
            };
            if (
              problem.kind === "request_limit" &&
              !refusals.has(problem.operation)
            )
              refusals.set(problem.operation, {
                operation: problem.operation,
                pending: problem.pending,
                occupants: occupants(),
              });
            return null;
          }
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
            features: [
              "agents",
              "project_run",
              ...(setup.reader === "decision.list" ||
              setup.reader === "project.ci"
                ? ["owner_pages"]
                : []),
              ...(setup.reader === "agent.question" ? ["agent_answer"] : []),
              ...(setup.reader === "strictness.get"
                ? ["tasks", "strictness"]
                : []),
            ],
            limits,
            principal: { kind: "owner", via: "peer" },
            grants: [{ ops: ["*"], scope: { kind: "all" } }],
          });
          return null;
        }
        if (data.t !== "req") return null;
        if (
          refusePm &&
          terminals.find(({ id }) => id === data.args.terminal_id)?.title ===
            "PM" &&
          (data.op === "terminal.attach" || data.op === "dialogue.read")
        ) {
          refusedPm.add(data.op);
          send({
            t: "res",
            id: data.id,
            ev,
            ok: false,
            error: {
              code: "too_many_requests",
              admitted: false,
              retryable: true,
              details: { limit: limits.max_inflight },
              message: "Too many requests in flight",
            },
          });
          return null;
        }
        pending.set(data.id, { operation: data.op, since: performance.now() });
        function reply(result: object) {
          pending.delete(data.id);
          send({ t: "res", id: data.id, ev, ok: true, result });
        }
        function reader(result: object) {
          if (setup.press && data.op !== setup.reader) {
            reply(result);
            return;
          }
          readerReads++;
          if (setup.press) {
            if (
              refuseStatusCi ||
              (setup.press === "page-retry" && readerReads === 1)
            ) {
              pending.delete(data.id);
              send({
                t: "res",
                id: data.id,
                ev,
                ok: false,
                error: {
                  code: "unavailable",
                  admitted: true,
                  retryable: false,
                  details: {},
                  message: "The first read failed",
                },
              });
            } else if (holdEventRead && setup.press !== "status") {
              holdEventRead = false;
              heldReader.push(() => reply(result));
            } else reply(result);
            return;
          }
          if (revision > 0)
            heldReader.push((refused = false) => {
              if (!refused) {
                reply(result);
                return;
              }
              pending.delete(data.id);
              send({
                t: "res",
                id: data.id,
                ev,
                ok: false,
                error: {
                  code: "too_many_requests",
                  admitted: false,
                  retryable: false,
                  details: { limit: limits.max_inflight },
                  message: "Too many requests in flight",
                },
              });
            });
          else reply(result);
        }
        switch (data.op) {
          case "core.status":
            reply(status);
            break;
          case "events.subscribe": {
            subscriptions.add(data.id);
            reply({
              sub: data.id,
              cursor: { epoch, ev },
              snapshot: {
                core: status,
                projects: [project],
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
            reply({ projects: [project] });
            break;
          case "role.list":
            reply({ roles });
            break;
          case "task.list":
            reply({ tasks: [], next: null });
            break;
          case "mail.list":
            reply({ messages: [], next: null });
            break;
          case "strictness.get":
            reader({
              makers: ["openai", "anthropic"],
              places: [
                null,
                ...Array.from(
                  { length: revision || 1 },
                  (_, i) => `branch-${i}`,
                ),
              ].map((branch) => ({
                branch,
                one_maker: false,
                strictness: {
                  step: strictness,
                  by: { kind: "core" },
                  at: project.added_at,
                },
              })),
            } satisfies Result<"strictness.get">);
            break;
          case "decision.list":
            reader({
              decisions: [
                {
                  id: data.args.cursor ? terminals[0]!.id : project.id,
                  project_id: project.id,
                  topics: ["product"],
                  title: data.args.cursor
                    ? "Decision from the next page"
                    : `Decision revision ${revision}`,
                  words: "Use the latest decision.",
                  date: project.added_at.slice(0, 10),
                  links: [],
                  recorded_by: null,
                  created_at: project.added_at,
                  source_reference: null,
                  legacy_id: null,
                  replaces: null,
                  replaced_by: null,
                  withdrawn: false,
                  current: true,
                },
              ],
              next_cursor:
                setup.press === "page-more" && !data.args.cursor
                  ? "next-page"
                  : null,
            } satisfies Result<"decision.list">);
            break;
          case "agent.question":
            reader({
              question: {
                id: terminals[0]!.waits!.id,
                kind: "permission",
                tool: "read",
                text: `Question revision ${revision}`,
                cut: false,
                others: 0,
                choices: [{ id: "once" }, { id: "reject" }],
              },
            } satisfies Result<"agent.question">);
            break;
          case "terminal.list":
            // The Status batch reads terminals. The project CI watch does not.
            if (
              setup.press === "status" &&
              holdEventRead &&
              data.args.project_id === project.id
            ) {
              holdEventRead = false;
              heldReader.push(() => reply({ terminals }));
            } else reply({ terminals });
            break;
          case "worktree.list":
            reply({ worktrees: [] });
            break;
          case "settings.get":
            reply({ id: data.args.id, value: null, configured: false });
            break;
          case "project.run.show": {
            runReads += 1;
            const show = () => reply({ binding: null, run: null });
            if (holding) held.push(show);
            else show();
            break;
          }
          case "terminal.attach": {
            const terminal = terminals.find(
              ({ id }) => id === data.args.terminal_id,
            )!;
            const marker = `${terminal.title} terminal ready`;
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
                bytes: encoder.encode(marker).length,
              },
            });
            paint(marker);
            break;
          }
          case "terminal.resize":
            reply({ size: { cols: data.args.cols, rows: data.args.rows } });
            break;
          case "terminal.detach":
            reply({});
            break;
          case "dialogue.read": {
            const terminal = terminals.find(
              ({ id }) => id === data.args.terminal_id,
            )!;
            reply({
              state: "available",
              client: terminal.agent!.client,
              session_id: terminal.agent!.session!.id ?? undefined,
              generation: terminal.generation,
              items:
                data.args.after === undefined
                  ? [
                      {
                        kind: "message",
                        offset: 0,
                        n: 0,
                        at: project.added_at,
                        role: "assistant",
                        text: `${terminal.title} dialogue ready`,
                        truncated: false,
                      },
                    ]
                  : [],
              start: 0,
              end: 128,
              size: 128,
              older: false,
              more: false,
            } satisfies Result<"dialogue.read">);
            break;
          }
          default:
            if (data.op === "project.ci" && setup.reader === "project.ci") {
              reader({
                state: "connect_github",
              } satisfies Result<"project.ci">);
              break;
            }
            if (data.op === "strictness.set" && setup.press === "strictness") {
              if (data.args.step === "draft") strictness = "draft";
              reply({
                strictness: {
                  step: strictness,
                  by: { kind: "owner" },
                  at: project.added_at,
                },
              } satisfies Result<"strictness.set">);
              break;
            }
            pending.delete(data.id);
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

for (const scene of ["immediate", "slow", "overload"] as const) {
  const slowRunReads = scene === "slow";
  const refusePmReads = scene === "overload";
  const name = refusePmReads
    ? "the PM tab loads by itself after the core refuses terminal and dialogue for request room"
    : `a burst of terminal updates leaves room for the PM tab with ${scene} project run replies`;
  test(name, async ({ page }, info) => {
    const workerTab = {
      ...worker,
      title: "Worker",
      title_user: "Worker",
      cwd: workspace.path,
      agent: { ...worker.agent!, state: "running" as const },
    };
    await addCoreBridge<Setup>(page, bridge, {
      project: workspace,
      epoch,
      slowRunReads,
      refusePmReads,
      terminals: [
        workerTab,
        {
          ...workerTab,
          id: pmTerminal,
          title: "PM",
          title_user: "PM",
          position: 1,
          agent: {
            ...workerTab.agent,
            role_id: leadRole,
            session: { ...workerTab.agent.session!, id: pmTerminal },
          },
        },
      ],
      roles: [
        {
          ...pm,
          title: "PM",
          terminal_id: pmTerminal,
          state: "running",
          control: { ...pm.control!, set: "pm" },
        },
        {
          ...roles.find(({ id }) => id === worker.agent!.role_id)!,
          title: "Worker",
          state: "running",
        },
      ],
    });
    await page.setViewportSize({ width: 1440, height: 900 });
    await page.goto(
      `/?project=${teamId}&tab=terminals&terminal=${workerTerminal}`,
    );
    const screen = page.locator(".project-terminals .terminal-screen");
    const output = screen.locator(".xterm-rows > div");
    await expect(screen).toHaveAttribute("data-attachment", "attached");
    await expect(
      output.filter({ hasText: "Worker terminal ready" }),
    ).toBeVisible();
    await expect(
      page.getByText("Worker dialogue ready", { exact: true }),
    ).toBeVisible();
    await expect
      .poll(() => page.evaluate(() => window.adeRequestRoom.read().runReads))
      .toBeGreaterThan(0);
    const beforeBurst = await page.evaluate(
      () => window.adeRequestRoom.read().runReads,
    );
    await page.evaluate(() => window.adeRequestRoom.publish());
    const afterBurst = await page.evaluate(() => window.adeRequestRoom.read());
    try {
      if (slowRunReads) {
        expect(
          afterBurst.pending.filter(
            ({ operation }) => operation === "project.run.show",
          ),
          "only one project.run.show may be in flight after the burst",
        ).toHaveLength(1);
        expect(afterBurst.runReads - beforeBurst).toBe(1);
        expect(afterBurst.limits).toEqual([]);
      }
      const tab = page.locator(`.terminal-tab[data-terminal="${pmTerminal}"]`);
      await tab.click();
      await expect(tab).toHaveAttribute("aria-selected", "true");
      if (refusePmReads) {
        await expect
          .poll(async () =>
            (
              await page.evaluate(() => window.adeRequestRoom.read().refusedPm)
            ).sort(),
          )
          .toEqual(["dialogue.read", "terminal.attach"]);
        await expect(screen).toHaveAttribute("data-attachment", "attaching");
        await expect(
          page.getByText("Reading the dialogue…", { exact: true }),
        ).toBeVisible();
        await page.evaluate(() => window.adeRequestRoom.releasePm());
      }
      const results = await Promise.allSettled([
        expect(output.filter({ hasText: "PM terminal ready" })).toBeVisible(),
        expect(
          page.getByText("PM dialogue ready", { exact: true }),
        ).toBeVisible(),
      ]);
      for (const result of results)
        if (result.status === "rejected") throw result.reason;
      if (slowRunReads) {
        await page.evaluate(() => window.adeRequestRoom.releaseRun());
        await expect
          .poll(() =>
            page.evaluate(() => window.adeRequestRoom.read().runReads),
          )
          .toBe(beforeBurst + 2);
      }
    } finally {
      const afterSwitch = await page.evaluate(() =>
        window.adeRequestRoom.read(),
      );
      const evidence = { afterBurst, afterSwitch };
      console.log(`ADE-1025 request room: ${JSON.stringify(evidence)}`);
      await info.attach("request-room", {
        body: JSON.stringify(evidence, null, 2),
        contentType: "application/json",
      });
      await page.evaluate(() => window.adeRequestRoom.releaseRun());
    }
  });
}

for (const scene of [
  {
    reader: "decision.list",
    link: "&tab=agents&team=decisions",
    first: "Decision revision 0",
    last: "Decision revision 12",
  },
  {
    reader: "agent.question",
    link: `&tab=terminals&terminal=${workerTerminal}`,
    first: "Question revision 0",
    last: "Question revision 12",
  },
  {
    reader: "strictness.get",
    link: "",
    first: "for all branches except 1 · every new project starts this way",
    last: "for all branches except 12 · every new project starts this way",
  },
] as const) {
  test.describe(scene.reader, () => {
    test.use({ hasTouch: scene.reader === "agent.question" });
    test("joins a burst into one read and one repeat with the latest state", async ({
      page,
    }) => {
      const question = scene.reader === "agent.question";
      const terminal: Common_Terminal = {
        ...worker,
        title: "Worker",
        title_user: "Worker",
        cwd: workspace.path,
        agent: {
          ...worker.agent!,
          state: question ? "waiting_approval" : "running",
        },
        waits: question
          ? {
              id: "permission:1:demo",
              reason: "permission",
              since: workspace.added_at,
            }
          : undefined,
      };
      await addCoreBridge<Setup>(page, bridge, {
        project: workspace,
        terminals: [terminal],
        roles: roles.filter(({ project_id }) => project_id === teamId),
        epoch,
        slowRunReads: false,
        reader: scene.reader,
      });
      await page.setViewportSize({ width: question ? 390 : 1440, height: 900 });
      await page.goto(`/?project=${teamId}${scene.link}`);
      await expect(page.getByText(scene.first, { exact: true })).toBeVisible();
      const read = () => page.evaluate(() => window.adeRequestRoom.read());
      const before = (await read()).readerReads;
      await page.evaluate(() => window.adeRequestRoom.publishReader());
      const hold = await read();
      expect(
        hold.pending.filter(({ operation }) => operation === scene.reader),
        "only one reader request may be in flight after the burst",
      ).toHaveLength(1);
      expect(hold.readerReads - before).toBe(1);
      await page.evaluate(() => window.adeRequestRoom.releaseReader());
      await expect
        .poll(async () => (await read()).readerReads)
        .toBe(before + 2);
      await page.evaluate(() => window.adeRequestRoom.releaseReader());
      await expect(page.getByText(scene.last, { exact: true })).toBeVisible();
      const settled = await read();
      expect(settled.readerReads - before).toBe(2);
      expect(
        settled.pending.filter(({ operation }) => operation === scene.reader),
      ).toEqual([]);
      expect(settled.limits).toEqual([]);
      if (question) {
        await page.evaluate(() => window.adeRequestRoom.publishReader(1));
        await expect
          .poll(async () => (await read()).readerReads)
          .toBe(before + 3);
        await page.evaluate(async () => {
          window.adeRequestRoom.refuseReader();
          await new Promise<void>((resolve) =>
            requestAnimationFrame(() => requestAnimationFrame(() => resolve())),
          );
        });
        await expect(
          page.locator(".terminal-answer"),
          "a failed repeat keeps the question and its buttons visible",
        ).toContainText(scene.last);
        await expect(
          page.locator(".terminal-answer").getByRole("button").first(),
        ).toBeVisible();
      }
    });
  });
}

test.describe("foreground refresh", { tag: "@chromium" }, () => {
  test.use({ viewport: { width: 1200, height: 900 } });

  async function open(page: Page, press: NonNullable<Setup["press"]>) {
    const reader =
      press === "strictness"
        ? "strictness.get"
        : press === "status"
          ? "project.ci"
          : "decision.list";
    const view =
      press === "strictness"
        ? ""
        : `&tab=agents&team=${press === "status" ? "status" : "decisions"}`;
    await addCoreBridge<Setup>(page, bridge, {
      project: workspace,
      terminals: [worker],
      roles: roles.filter(({ project_id }) => project_id === teamId),
      epoch,
      slowRunReads: false,
      press,
      reader,
    });
    await page.goto(`/?project=${teamId}${view}`);
  }

  async function holdEventRead(page: Page, operation: string) {
    await page.evaluate(() => window.adeRequestRoom.publishReader(1));
    const pending = () =>
      page.evaluate(
        (op) =>
          window.adeRequestRoom
            .read()
            .pending.filter(({ operation }) => operation === op).length,
        operation,
      );
    await expect.poll(pending).toBe(1);
    return pending;
  }

  test("Strictness save reads while its event reply is held", async ({
    page,
  }) => {
    await open(page, "strictness");
    const card = page.getByRole("region", { name: "Strictness" });
    const step = card.getByRole("combobox", {
      name: "Strictness for all branches",
      exact: true,
    });
    await expect(step).toHaveText("Usual");

    const pending = await holdEventRead(page, "strictness.get");
    await step.click();
    await page
      .getByRole("listbox", {
        name: "Strictness for all branches",
        exact: true,
      })
      .getByRole("option", { name: /^Draft/ })
      .click();

    await expect(step).toHaveText("Draft");
    expect(await pending()).toBe(1);
    await page.evaluate(() => window.adeRequestRoom.releaseReader());
    await expect.poll(pending).toBe(0);
    await expect(step).toHaveText("Draft");
  });

  test("Decisions Retry reads while its event reply is held", async ({
    page,
  }) => {
    await open(page, "page-retry");
    const retry = page.getByRole("button", { name: "Retry", exact: true });
    await expect(retry).toBeVisible();

    const pending = await holdEventRead(page, "decision.list");
    await retry.click();
    await expect(
      page.getByText("Decision revision 1", { exact: true }),
    ).toBeVisible();
    expect(await pending()).toBe(1);
    await expect(retry).toHaveCount(0);
  });

  test("Decisions Show more reads while its event reply is held", async ({
    page,
  }) => {
    await open(page, "page-more");
    const more = page.getByRole("button", { name: "Show more", exact: true });
    await expect(more).toBeEnabled();

    const pending = await holdEventRead(page, "decision.list");
    await more.click();
    const next = page.getByText("Decision from the next page", { exact: true });
    await expect(next).toBeVisible();
    expect(await pending()).toBe(1);
    await page.evaluate(() => window.adeRequestRoom.releaseReader());
    await expect.poll(pending).toBe(0);
    await expect(next).toBeVisible();
    await expect(
      page.getByText("Decision revision 0", { exact: true }),
    ).toBeVisible();
  });

  test("Owner Status Retry reads while its event reply is held", async ({
    page,
  }) => {
    await open(page, "status");
    const status = page.getByRole("tabpanel", { name: "Agents" });
    const retry = status
      .getByRole("alert")
      .getByRole("button", { name: "Retry" });
    // The overview also reads project.ci. Both readers get a refusal until
    // the Status batch shows its own Retry.
    await expect(retry).toBeVisible();

    // The Status event reread stays unanswered while Retry reads again.
    const pending = await holdEventRead(page, "terminal.list");
    await retry.click();
    await expect(
      page.getByText("No Run binding", { exact: true }),
    ).toBeVisible();
    expect(await pending()).toBe(1);
    await expect(retry).toHaveCount(0);
  });
});
