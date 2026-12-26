import { expect, test, type Page } from "@playwright/test";
import type {
  Common_TaskDetail,
  Common_TaskMergeCheck,
} from "../src/ipc/wire.generated";
import { addCoreBridge, shot, type FixtureBuild } from "./support/core-build";
import {
  epoch,
  leadRole,
  roles,
  singleProject,
  teamId,
  teamProject,
  terminals,
  workerRole,
  workerTerminal,
} from "./support/control-core";

const at = "2026-01-01T00:00:00.000Z";
const uuid = (n: number) =>
  `01a254bc-f780-7034-8034-${String(n).padStart(12, "0")}`;
const base = "a".repeat(40);
const head = "b".repeat(40);
const task: Common_TaskDetail = {
  id: uuid(1),
  project_id: teamId,
  key: "TASK-1",
  title: "Example change",
  kind: "implementation",
  state: "open",
  step: "lead",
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
    holder: { kind: "role", role_id: leadRole },
    purpose: "lead",
    assignment_id: uuid(2),
  },
  parent_id: null,
  worktree_id: null,
  branch: "example-change",
  head,
  report_id: null,
  stacked_on: null,
  review: null,
  ci: "failed",
  outcome: null,
  created_at: at,
  updated_at: at,
  body: "Add the example label.",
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

const check: Common_TaskMergeCheck = {
  project_id: teamId,
  target: "main",
  target_head: base,
  integration_head: head,
  ready: false,
  items: [
    { name: "ci_passed", state: "fail", reason: "missing", evidence: {} },
  ],
  members: [
    {
      task_id: task.id,
      subject: { kind: "commit", base, head },
      items: [
        { name: "head_is_tip", state: "pass", reason: null, evidence: {} },
        { name: "review_approved", state: "pass", reason: null, evidence: {} },
      ],
      covered_by: [],
      commits: [],
    },
  ],
  at,
};

type Setup = FixtureBuild & {
  task: Common_TaskDetail;
  check: Common_TaskMergeCheck;
  epoch: string;
  roles: typeof roles;
  terminals: typeof terminals;
  projects: (typeof teamProject)[];
  phone: boolean;
  denyDispatch: boolean;
  idleRefusal: boolean;
  unreadDispatch: boolean;
  supportsDiff: boolean;
  truncated: boolean;
  assignment: string;
};

type ApprovalTrace = {
  captures: {
    trusted: boolean;
    enabled: boolean;
    previousHead: string | null;
  }[];
  reads: { op: string; args: unknown; head?: string | null }[];
};

type ApprovalFixture = {
  approvalTrace: ApprovalTrace;
  moveHeadOnApproval(button: Element, head: string): void;
  passMergeCheckOnRefresh(button: Element): void;
};

function bridge(setup: Setup) {
  const core = {
    version: "0.1.0",
    instance_id: setup.epoch,
    boot: "fixture",
    state: "ready",
    started_at: setup.task.created_at,
    build: setup.build,
  };
  const limits = {
    max_frame_bytes: 4_194_304,
    max_inflight: 64,
    max_input_bytes: 65_536,
    input_queue_bytes: 1_048_576,
    max_snapshot_bytes: 2_097_152,
    journal_events: 10_000,
    journal_ms: 600_000,
    max_sub_pending: 2_000,
    max_outbound_bytes: 16_777_216,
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
    environment: {
      source: "inherited",
      warning: null,
      read_at: setup.task.created_at,
    },
    git: { available: true, version: null },
    projects_root: "/projects",
  };
  const callbacks = new Map<number, (message: unknown) => void>();
  const requests: { op: string; args: unknown; opId?: string }[] = [];
  const approvalTrace: ApprovalTrace = { captures: [], reads: [] };
  const encoder = new TextEncoder();
  const decoder = new TextDecoder();
  let channel: ((message: unknown) => void) | undefined;
  let index = 0;
  let sub = 0;
  let ev = 1;
  let passMergeCheck = false;
  const projectSubscriptions = new Set<number>();

  function send(frame: object) {
    const payload = encoder.encode(JSON.stringify(frame));
    const message = new Uint8Array(payload.length + 1);
    message.set(payload, 1);
    channel?.({ index: index++, message });
  }

  function answer(
    id: number,
    op: string,
    args: Record<string, unknown>,
    opId?: string,
  ) {
    requests.push({ op, args, opId });
    if (approvalTrace.captures.length) {
      if (op === "task.get")
        approvalTrace.reads.push({ op, args, head: setup.task.head });
      else if (op === "merge.check")
        approvalTrace.reads.push({
          op,
          args,
          head: setup.check.integration_head,
        });
      else if (op === "task.events" || op === "mail.list")
        approvalTrace.reads.push({ op, args });
    }
    const reply = (result: object) =>
      send({ t: "res", id, ev, ok: true, result });
    const refuse = (code: string) =>
      send({
        t: "res",
        id,
        ev,
        ok: false,
        error: {
          code,
          message: "Fixture refusal",
          retryable: false,
          admitted: false,
          details: {},
        },
      });
    const forProject = <T extends { project_id: string | null }>(rows: T[]) =>
      rows.filter(
        (row) => !args.project_id || row.project_id === args.project_id,
      );
    switch (op) {
      case "core.status":
        return reply({ ...status, limits });
      case "events.subscribe": {
        const subscription = ++sub;
        if (Array.isArray(args.topics) && args.topics.includes("projects"))
          projectSubscriptions.add(subscription);
        return reply({
          sub: subscription,
          cursor: { epoch: setup.epoch, ev },
          snapshot: {
            core: status,
            projects: setup.projects,
            roles: forProject(setup.roles),
            terminals: forProject(setup.terminals),
            operations: [],
            worktrees: [],
            accounts: [],
          },
        });
      }
      case "events.unsubscribe":
        if (typeof args.sub === "number") projectSubscriptions.delete(args.sub);
        return reply({});
      case "project.list":
        return reply({ projects: setup.projects });
      case "role.list":
        return reply({ roles: forProject(setup.roles) });
      case "terminal.list":
        return reply({ terminals: forProject(setup.terminals) });
      case "worktree.list":
        return reply({ worktrees: [] });
      case "account.list":
        return reply({ accounts: [] });
      case "task.list":
        return reply({ tasks: forProject([setup.task]), next: null });
      case "task.get":
        return reply({ task: setup.task });
      case "task.events":
        return reply({ events: [], next: null });
      case "mail.list":
        return reply({ messages: [], next: null });
      case "merge.check":
        if (
          passMergeCheck &&
          args.project_id === setup.task.project_id &&
          Array.isArray(args.task_ids) &&
          args.task_ids.length === 1 &&
          args.task_ids[0] === setup.task.id &&
          // The background detail read queues events, mail and merge check in
          // one batch. A refresh from the approval control reads without them.
          !(
            requests.at(-3)?.op === "task.events" &&
            requests.at(-2)?.op === "mail.list"
          )
        ) {
          passMergeCheck = false;
          return reply({
            check: {
              ...setup.check,
              ready: true,
              items: setup.check.items.map((item) =>
                item.name === "ci_passed"
                  ? { ...item, state: "pass", reason: null }
                  : item,
              ),
            },
          });
        }
        return reply({ check: setup.check });
      case "task.diff":
        return reply({
          project_id: setup.task.project_id,
          task_id: setup.task.id,
          base: setup.check.target_head,
          head: setup.task.head,
          truncated: setup.truncated,
          files: [
            {
              status: "modified",
              old_path: "example.txt",
              new_path: "example.txt",
              binary: false,
              truncated: false,
              lines: [
                {
                  kind: "add",
                  old_line: null,
                  new_line: 1,
                  text: "example label",
                },
              ],
            },
          ],
        });
      case "merge.approve": {
        if (setup.task.merge || args.integration_head !== setup.task.head)
          return refuse("stale_head");
        setup.task.merge = {
          id: setup.assignment,
          project_id: setup.task.project_id,
          state: "approved",
          target: setup.check.target,
          target_before: setup.check.target_head,
          integration_head: setup.check.integration_head,
          approved_at: setup.task.updated_at,
          approved_by: { kind: "owner" },
          items: setup.check.items,
          members: setup.check.members,
          method: null,
          commit: null,
          recorded_by: null,
          merged_at: null,
        };
        return reply({ receipt: setup.task.merge, tasks: [setup.task] });
      }
      case "task.dispatch":
        if (setup.unreadDispatch) {
          const role = setup.roles.find((row) => row.control?.set === "worker");
          if (!role) throw new Error("Missing worker");
          return reply({
            task: {
              ...setup.task,
              holder: {
                holder: { kind: "role", role_id: role.id },
                assignment_id: setup.assignment,
                purpose: "work",
              },
            },
            assignment_id: setup.assignment,
            unread_dispatch: {
              role: role.key,
              title: role.title,
              resume: true,
              resume_by_owner: false,
            },
          });
        }
        if (setup.idleRefusal)
          return send({
            t: "res",
            id,
            ev,
            ok: false,
            error: {
              code: "not_idle",
              message: "The agent did not confirm idle",
              retryable: true,
              admitted: false,
              details: { reason: "a_future_idle_reason" },
            },
          });
        return setup.denyDispatch
          ? refuse("role_busy")
          : reply({ task: setup.task, assignment_id: setup.assignment });
      default:
        return refuse("unsupported");
    }
  }

  Object.assign(window, {
    taskActionRequests: requests,
    changeTaskProjectMode(mode: "single" | "team") {
      const project = setup.projects.find(
        (project) => project.id === setup.task.project_id,
      );
      if (!project) throw new Error("Missing task project");
      project.agent_mode = mode;
      ev++;
      for (const sub of projectSubscriptions)
        send({ t: "evt", sub, ev, name: "project.updated", data: { project } });
    },
    approvalTrace,
    moveHeadOnApproval(button: Element, head: string) {
      if (!(button instanceof HTMLButtonElement) || button.disabled)
        throw new Error("Expected an enabled approval button");
      button.addEventListener(
        "click",
        (event) => {
          approvalTrace.captures.push({
            trusted: event.isTrusted,
            enabled: !button.disabled,
            previousHead: setup.task.head,
          });
          if (!event.isTrusted || button.disabled) return;
          // Update future read replies without notifying the UI.
          setup.task.head = head;
          setup.check.integration_head = head;
          for (const member of setup.check.members)
            if (member.subject.kind === "commit") member.subject.head = head;
        },
        { capture: true },
      );
    },
    passMergeCheckOnRefresh(button: Element) {
      if (!(button instanceof HTMLButtonElement) || button.disabled)
        throw new Error("Expected an enabled merge check button");
      button.addEventListener(
        "click",
        (event) => {
          if (event.isTrusted && !button.disabled) passMergeCheck = true;
        },
        { capture: true, once: true },
      );
    },
    isTauri: true,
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
          case "core_open":
            channel = callbacks.get(
              (args as { channel: { id: number } }).channel.id,
            );
            index = 0;
            return { conn: 1 };
          case "list_repositories":
            return [];
          case "core_send": {
            const frame = JSON.parse(
              decoder.decode((args as Uint8Array).subarray(1)),
            ) as {
              t: string;
              id: number;
              op: string;
              args: Record<string, unknown>;
              op_id?: string;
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
                  "tasks",
                  ...(setup.supportsDiff ? ["task_diff"] : []),
                ],
                principal: setup.phone
                  ? { kind: "phone", via: "phone-session" }
                  : { kind: "owner", via: "peer" },
                grants: [
                  {
                    ops: setup.phone
                      ? ["task.get", "task.list", "merge.check"]
                      : ["*"],
                    scope: { kind: "all" },
                  },
                ],
              });
            if (frame.t === "req")
              answer(frame.id, frame.op, frame.args, frame.op_id);
            return null;
          }
          default:
            return null;
        }
      },
    },
  });
}

const labels = {
  en: {
    dispatch: "Dispatch an agent",
    choose: "Find eligible agents",
    agent: "Agent",
    send: "Dispatch",
    check: "Refresh merge check",
    approve: "Approve this revision",
    blockers: "The merge check has blockers.",
    approvalReason: "the check has no result on this commit",
    view: "View changes",
    reviewed: "I reviewed these changes",
  },
  ru: {
    dispatch: "Передать задачу агенту",
    choose: "Найти подходящих агентов",
    agent: "Агент",
    send: "Передать задачу",
    check: "Обновить проверку слияния",
    approve: "Одобрить эту ревизию",
    blockers: "Проверка выявила препятствия для слияния.",
    approvalReason: "у проверки нет результата на этом коммите",
    view: "Посмотреть изменения",
    reviewed: "Я проверил изменения",
  },
};

type OpenOptions = {
  phone?: boolean;
  denyDispatch?: boolean;
  idleRefusal?: boolean;
  unreadDispatch?: boolean;
  supportsDiff?: boolean;
  ready?: boolean;
  truncated?: boolean;
  /** A task that waits for no checks, and why. */
  withoutChecks?: "repository" | "rules";
};

async function openBoard(
  page: Page,
  locale: keyof typeof labels,
  options: OpenOptions = {},
) {
  const noChecks = options.withoutChecks === "repository";
  await addCoreBridge<Setup>(page, bridge, {
    phone: options.phone ?? false,
    denyDispatch: options.denyDispatch ?? false,
    idleRefusal: options.idleRefusal ?? false,
    unreadDispatch: options.unreadDispatch ?? false,
    supportsDiff: options.supportsDiff ?? true,
    truncated: options.truncated ?? false,
    epoch,
    task: options.withoutChecks
      ? { ...task, ci: "none", ...(noChecks && { ci_reason: "no_checks" }) }
      : task,
    roles,
    terminals,
    check:
      options.ready || options.withoutChecks
        ? {
            ...check,
            ready: true,
            items: [
              {
                name: "ci_passed",
                state: options.withoutChecks ? "not_required" : "pass",
                reason: noChecks ? "no_checks" : null,
                evidence: {},
              },
            ],
          }
        : check,
    projects: [teamProject, singleProject],
    assignment: uuid(3),
  });
  await page.addInitScript(
    (value) => localStorage.setItem("ade.ui.language.v1", value),
    locale,
  );
  await page.goto(`/?project=${teamId}&tab=tasks`);
  await expect(page.locator("[data-ui-ready]")).toBeVisible();
  return page.getByRole("button", {
    name: `${task.key} ${task.title}`,
    exact: true,
  });
}

async function open(
  page: Page,
  locale: keyof typeof labels,
  options?: OpenOptions,
) {
  const card = await openBoard(page, locale, options);
  await card.click();
  await expect(
    page.getByRole("heading", { name: task.title, exact: true }),
  ).toBeFocused();
}

async function actionRequests(page: Page) {
  return page.evaluate(() => {
    const requests = (
      window as typeof window & {
        taskActionRequests: { op: string; args: unknown; opId?: string }[];
      }
    ).taskActionRequests;
    return requests.filter(({ op }) =>
      [
        "task.dispatch",
        "merge.approve",
        "merge.record",
        "worktree.merge",
        "agent.start",
      ].includes(op),
    );
  });
}

async function openMerge(page: Page) {
  const merge = page.locator(".task-part.task-merge");
  if (page.viewportSize()?.width === 390) {
    const toggle = merge.locator(".task-part-toggle");
    await expect(toggle).toBeVisible();
    if ((await toggle.getAttribute("aria-expanded")) === "false")
      await toggle.click();
    await expect(toggle).toHaveAttribute("aria-expanded", "true");
  }
  await expect(merge.locator(".task-part-body")).toBeVisible();
  return merge;
}

test("retains task history when the project switches to single-agent mode", async ({
  page,
}) => {
  await open(page, "en");
  const merge = await openMerge(page);
  const approval = merge.locator("section.task-journal-action");
  const dispatch = page.locator("details.task-journal-action");
  const history = merge.getByRole("list", { name: "Merge conditions" });
  const changeMode = (mode: "single" | "team") =>
    page.evaluate((mode) => {
      const fixture = window as typeof window & {
        changeTaskProjectMode(mode: "single" | "team"): void;
      };
      fixture.changeTaskProjectMode(mode);
    }, mode);

  await expect(dispatch).toBeVisible();
  await expect(
    approval.getByRole("button", { name: labels.en.check }),
  ).toBeVisible();
  await expect(history).toBeVisible();
  await changeMode("single");
  await expect(dispatch).toHaveCount(0);
  await expect(approval).toHaveCount(0);
  await expect(history).toBeVisible();
  await expect(page.getByText("example-change", { exact: true })).toBeVisible();
  await changeMode("team");
  await expect(dispatch).toBeVisible();
  await expect(
    approval.getByRole("button", { name: labels.en.check }),
  ).toBeVisible();
  expect(await actionRequests(page)).toEqual([]);
});

for (const width of [390, 1024, 1200, 1440]) {
  for (const locale of ["en", "ru"] as const) {
    test(`task actions at ${width}px in ${locale}`, async ({ page }, info) => {
      const text = labels[locale];
      await page.setViewportSize({ width, height: width === 390 ? 844 : 900 });
      await open(page, locale);
      if (width === 1024) {
        await page.locator(".topbar-menu").click();
        const drawer = page.locator("dialog.drawer[open]");
        await expect(drawer.locator(".sections-nav")).toBeVisible();
        await page.keyboard.press("Escape");
        await expect(drawer).toHaveCount(0);
      } else if (width > 1024) {
        await expect(
          page.locator(".workspace > .sections .sections-nav"),
        ).toBeVisible();
      }
      if (width !== 390) {
        await expect(page.locator("#projects")).toBeVisible();
      }
      const dispatch = page.locator("details.task-journal-action");
      const summary = dispatch.getByText(text.dispatch, { exact: true });
      await summary.focus();
      await summary.press("Enter");
      await dispatch.getByRole("button", { name: text.choose }).click();
      const select = dispatch.getByRole("combobox", {
        name: text.agent,
        exact: true,
      });
      await expect(select.locator("option")).toHaveCount(2);
      await select.selectOption(workerRole);
      const send = dispatch.getByRole("button", {
        name: text.send,
        exact: true,
      });
      await expect(send).toBeEnabled();
      await send.scrollIntoViewIfNeeded();
      await shot(page, {
        path: info.outputPath(`task-dispatch-${locale}-${width}.png`),
        animations: "disabled",
      });

      const merge = await openMerge(page);
      await merge.getByRole("button", { name: text.check }).click();
      await expect(
        merge.getByText(text.blockers, { exact: true }),
      ).toBeVisible();
      await merge.getByRole("button", { name: text.view, exact: true }).click();
      await expect(
        merge.getByText("+ example label", { exact: true }),
      ).toBeVisible();
      await merge
        .getByRole("button", { name: text.reviewed, exact: true })
        .click();
      await expect(
        merge.getByText(head, { exact: true }).first(),
      ).toBeVisible();
      const approve = merge.getByRole("button", { name: text.approve });
      await expect(approve).toBeDisabled();
      await expect
        .poll(() =>
          page.evaluate(
            () => document.documentElement.scrollWidth <= window.innerWidth,
          ),
        )
        .toBe(true);
      await merge.scrollIntoViewIfNeeded();
      await shot(page, {
        path: info.outputPath(`task-approval-${locale}-${width}.png`),
        animations: "disabled",
      });
      await approve.evaluate((button) =>
        button.scrollIntoView({ block: "center", behavior: "instant" }),
      );
      await expect(approve).toBeInViewport({ ratio: 1 });
      const coveringChrome = await approve.evaluate((button) => {
        const control = button.getBoundingClientRect();
        return Array.from(
          document.querySelectorAll(".app-header.topbar, .project-head-main"),
        )
          .filter((header) => {
            const style = getComputedStyle(header);
            const bounds = header.getBoundingClientRect();
            return (
              style.position === "sticky" &&
              style.visibility === "visible" &&
              bounds.left < control.right &&
              bounds.right > control.left &&
              bounds.top < control.bottom &&
              bounds.bottom > control.top
            );
          })
          .map((header) => header.className);
      });
      expect(coveringChrome, "sticky chrome over the approval button").toEqual(
        [],
      );
      const reason = merge.locator(".task-journal-approval-reason");
      await expect(reason).toHaveText(text.approvalReason);
      await expect(approve).toHaveAccessibleDescription(text.approvalReason);
      await expect(reason).toBeInViewport({ ratio: 1 });
      const reasonCoveringChrome = await reason.evaluate((element) => {
        const reason = element.getBoundingClientRect();
        return Array.from(
          document.querySelectorAll(".app-header.topbar, .project-head-main"),
        )
          .filter((header) => {
            const style = getComputedStyle(header);
            const bounds = header.getBoundingClientRect();
            return (
              style.position === "sticky" &&
              style.visibility === "visible" &&
              bounds.left < reason.right &&
              bounds.right > reason.left &&
              bounds.top < reason.bottom &&
              bounds.bottom > reason.top
            );
          })
          .map((header) => header.className);
      });
      expect(
        reasonCoveringChrome,
        "sticky chrome over the approval reason",
      ).toEqual([]);
      await expect(approve).toBeDisabled();
      await shot(page, {
        path: info.outputPath(`task-approval-control-${locale}-${width}.png`),
        animations: "disabled",
      });
      expect(await actionRequests(page)).toEqual([]);
    });
  }
}

for (const denyDispatch of [false, true]) {
  test(
    denyDispatch
      ? "shows a dispatch refusal"
      : "shows the actual assignment receipt",
    async ({ page }) => {
      await open(page, "en", { phone: false, denyDispatch });
      const text = labels.en;
      const dispatch = page.locator("details.task-journal-action");
      await dispatch.getByText(text.dispatch, { exact: true }).click();
      await dispatch.getByRole("button", { name: text.choose }).click();
      await dispatch
        .getByRole("combobox", { name: text.agent, exact: true })
        .selectOption(workerRole);
      await dispatch
        .getByRole("button", { name: text.send, exact: true })
        .click();
      if (denyDispatch)
        await expect(
          dispatch.getByText(/Refused by the core \(role_busy\)/),
        ).toBeVisible();
      else
        await expect(
          dispatch.getByText(uuid(3), { exact: true }),
        ).toBeVisible();
      expect(await actionRequests(page)).toEqual([
        expect.objectContaining({
          op: "task.dispatch",
          args: {
            task_id: task.id,
            purpose: "work",
            to: { kind: "role", role_id: workerRole },
          },
          opId: expect.any(String),
        }),
      ]);
    },
  );
}

test("a restricted phone grant surfaces each unsupported action without writes", async ({
  page,
}) => {
  await page.setViewportSize({ width: 390, height: 844 });
  await open(page, "en", { phone: true, denyDispatch: false });
  await page.getByText(labels.en.dispatch, { exact: true }).click();
  await expect(
    page.getByText(
      "This phone cannot dispatch agents. Open this task on the desktop.",
    ),
  ).toBeVisible();
  const merge = await openMerge(page);
  await expect(
    merge.getByText(
      "This phone cannot approve a merge. Open this task on the desktop.",
    ),
  ).toBeVisible();
  expect(await actionRequests(page)).toEqual([]);
});

test("publishing task detail does not trigger another detail read", async ({
  page,
}) => {
  await page.clock.install();
  const card = await openBoard(page, "en", { ready: true });
  await expect(card).toBeVisible();
  await page.clock.pauseAt(await page.evaluate(() => Date.now() + 30_000));

  const detailReads = () =>
    page.evaluate((taskId) => {
      const requests = (
        window as typeof window & {
          taskActionRequests: { op: string; args: { task_id?: string } }[];
        }
      ).taskActionRequests;
      return requests.filter(
        ({ op, args }) =>
          op === "task.get" ||
          op === "task.events" ||
          op === "merge.check" ||
          (op === "mail.list" && args.task_id === taskId),
      );
    }, task.id);

  expect(await detailReads()).toEqual([]);
  await card.click();
  // The team source coalesces detail refreshes for one 250 ms window.
  const settleMs = 250;
  await page.clock.runFor(settleMs);
  const merge = await openMerge(page);
  await expect(
    merge.getByRole("list", { name: "Merge conditions", exact: true }),
  ).toBeVisible();
  const initialReads = await detailReads();
  expect(initialReads).toEqual([
    { op: "task.get", args: { task: { task_id: task.id } } },
    { op: "task.events", args: { task_id: task.id, limit: 500 } },
    {
      op: "mail.list",
      args: { project_id: task.project_id, task_id: task.id, limit: 200 },
    },
    {
      op: "merge.check",
      args: { project_id: task.project_id, task_ids: [task.id] },
    },
  ]);

  await page.clock.runFor(2 * settleMs);
  expect(await detailReads()).toEqual(initialReads);
});

for (const moved of [false, true]) {
  test(
    moved
      ? "a new head invalidates the displayed proof before approval"
      : "approval requires the real acknowledged comparison and displays its receipt",
    async ({ page }) => {
      await open(page, "en", { ready: true });
      const text = labels.en;
      const merge = await openMerge(page);
      const checkButton = merge.getByRole("button", { name: text.check });
      const approve = merge.getByRole("button", { name: text.approve });
      // The detail read publishes this list after updating the action stamp.
      await expect(
        merge.getByRole("list", { name: "Merge conditions", exact: true }),
      ).toBeVisible();
      await checkButton.click();
      await expect(approve).toBeDisabled();
      await merge.getByRole("button", { name: text.view, exact: true }).click();
      await expect(
        merge.getByText("+ example label", { exact: true }),
      ).toBeVisible();
      await expect(approve).toBeDisabled();
      await merge
        .getByRole("button", { name: text.reviewed, exact: true })
        .click();
      await expect(approve).toBeEnabled();

      if (moved) {
        const nextHead = "c".repeat(40);
        const staleWarning = merge.getByText(
          "The task or its evidence changed. Refresh and review the current state.",
          { exact: true },
        );
        await expect(staleWarning).toBeHidden();
        await expect(approve).toBeVisible();
        await approve.evaluate((button, head) => {
          const fixture = window as typeof window & ApprovalFixture;
          fixture.moveHeadOnApproval(button, head);
        }, nextHead);
        await approve.click();
        await expect(staleWarning).toBeVisible();
        const trace = await page.evaluate(
          () => (window as typeof window & ApprovalFixture).approvalTrace,
        );
        expect(trace.captures).toEqual([
          { trusted: true, enabled: true, previousHead: head },
        ]);
        expect(trace.reads).toEqual([
          {
            op: "task.get",
            args: { task: { task_id: task.id } },
            head: nextHead,
          },
          {
            op: "merge.check",
            args: { project_id: task.project_id, task_ids: [task.id] },
            head: nextHead,
          },
        ]);
        expect(await actionRequests(page)).toEqual([]);
        await checkButton.click();
        await expect(
          merge.getByText(nextHead, { exact: true }).first(),
        ).toBeVisible();
        await expect(approve).toBeDisabled();
        await expect(staleWarning).toBeHidden();
        await expect(
          merge.locator(".task-journal-approval-reason"),
        ).toHaveCount(0);
        expect(await actionRequests(page)).toEqual([]);
      } else {
        await approve.click();
        await expect(
          merge.getByText("Merge approved", { exact: true }),
        ).toBeVisible();
        await expect(merge.getByText(uuid(3), { exact: true })).toBeVisible();
        await checkButton.click();
        await expect(merge.locator(".task-journal-member")).toBeVisible();
        await expect(
          merge.getByRole("button", { name: text.view }),
        ).toHaveCount(0);
        await expect(approve).toHaveCount(0);
        await expect(
          merge.locator(".task-journal-approval-reason"),
        ).toHaveCount(0);
        expect(await actionRequests(page)).toEqual([
          expect.objectContaining({
            op: "merge.approve",
            args: {
              project_id: task.project_id,
              integration_head: head,
              members: [{ task_id: task.id, head }],
            },
            opId: expect.any(String),
          }),
        ]);
      }
    },
  );
}

test("a passing refresh clears the approval reason and requires a new comparison", async ({
  page,
}) => {
  await open(page, "en");
  const text = labels.en;
  const merge = await openMerge(page);
  const history = merge.getByRole("list", {
    name: "Merge conditions",
    exact: true,
  });
  const historyCi = history.locator('[data-item="ci_passed"]');
  await expect(historyCi).toHaveAttribute("data-state", "fail");
  const approval = merge.getByRole("region", {
    name: "Merge approval",
    exact: true,
  });
  const refresh = approval.getByRole("button", {
    name: text.check,
    exact: true,
  });
  const approve = approval.getByRole("button", {
    name: text.approve,
    exact: true,
  });
  const ci = approval
    .getByRole("list", { name: "Merge approval", exact: true })
    .locator('[data-item="ci_passed"]');
  const reason = approval.locator(".task-journal-approval-reason");
  const member = approval.getByRole("region", { name: task.key, exact: true });
  const view = member.getByRole("button", { name: text.view, exact: true });
  const reviewed = member.getByRole("button", {
    name: text.reviewed,
    exact: true,
  });
  const diff = member.getByText("+ example label", { exact: true });

  await refresh.click();
  await expect(ci).toHaveAttribute("data-state", "fail");
  await expect(member.getByText(head, { exact: true })).toBeVisible();
  await view.click();
  await expect(diff).toBeVisible();
  await reviewed.click();
  await expect(
    member.getByRole("button", { name: "Review confirmed", exact: true }),
  ).toBeDisabled();
  await expect(approve).toBeVisible();
  await expect(approve).toBeDisabled();
  await expect(reason).toBeVisible();
  await expect(reason).toHaveText(text.approvalReason);
  await expect(approve).toHaveAccessibleDescription(text.approvalReason);

  await refresh.evaluate((button) => {
    const fixture = window as typeof window & ApprovalFixture;
    fixture.passMergeCheckOnRefresh(button);
  });
  await refresh.click();
  await expect(ci).toHaveAttribute("data-state", "pass");
  await expect(ci.getByText("yes", { exact: true })).toBeVisible();
  await expect(member.getByText(head, { exact: true })).toBeVisible();
  await expect(historyCi).toHaveAttribute("data-state", "fail");
  await expect(approve).toBeVisible();
  await expect(approve).toBeDisabled();
  await expect(reason).toHaveCount(0);
  expect(await approve.getAttribute("aria-describedby")).toBeNull();
  await expect(approve).toHaveAccessibleDescription("");

  await view.click();
  await expect(diff).toBeVisible();
  await expect(approve).toBeDisabled();
  await reviewed.click();
  await expect(approve).toBeEnabled();
  expect(await actionRequests(page)).toEqual([]);
});

test("missing comparison capability leaves a ready check ineligible for approval", async ({
  page,
}) => {
  await open(page, "en", { ready: true, supportsDiff: false });
  const merge = await openMerge(page);
  await merge.getByRole("button", { name: labels.en.check }).click();
  await expect(
    merge.getByText("This connection does not support task comparisons."),
  ).toBeVisible();
  await expect(
    merge.getByRole("button", { name: labels.en.approve }),
  ).toBeDisabled();
  expect(await actionRequests(page)).toEqual([]);
});

test("a truncated change view cannot acknowledge a ready comparison", async ({
  page,
}) => {
  await open(page, "en", { ready: true, truncated: true });
  const merge = await openMerge(page);
  await merge.getByRole("button", { name: labels.en.check }).click();
  await merge
    .getByRole("button", { name: labels.en.view, exact: true })
    .click();
  await expect(
    merge.getByText(
      "The full change is unavailable. Review cannot be confirmed.",
    ),
  ).toBeVisible();
  await expect(
    merge.getByRole("button", { name: labels.en.reviewed }),
  ).toHaveCount(0);
  await expect(
    merge.getByRole("button", { name: labels.en.approve }),
  ).toBeDisabled();
  expect(await actionRequests(page)).toEqual([]);
});

for (const why of ["repository", "rules"] as const) {
  test(
    why === "repository"
      ? "a repository without checks is named in the task and its merge"
      : "rules that need no checks keep their own words",
    async ({ page }) => {
      const sentence = "This repository has no checks";
      const [short, whole] =
        why === "repository"
          ? [sentence, sentence]
          : ["not needed", "The project's rules need no checks."];
      await page.setViewportSize({ width: 390, height: 844 });
      await open(page, "en", { withoutChecks: why });
      const checks = page.locator(".task-part.task-checks");
      await expect(checks.locator(".task-part-summary")).toHaveText(short);
      await checks.locator(".task-part-toggle").click();
      await expect(
        checks.locator(".task-part-body").getByText(whole, { exact: true }),
      ).toBeVisible();

      const merge = await openMerge(page);
      const item = merge
        .getByRole("list", { name: "Merge conditions", exact: true })
        .locator('[data-item="ci_passed"]');
      if (why === "repository") {
        await expect(item).toHaveText(sentence);
      } else {
        for (const words of ["checks passed", "not needed"])
          await expect(item.getByText(words, { exact: true })).toBeVisible();
        await expect(page.getByText(sentence)).toHaveCount(0);
      }
    },
  );
}

// The phone and a small desktop window wrap the same refusal at different widths.
test("dispatch refusal frames @webkit", async ({ page }, info) => {
  const text = labels.en;
  const sentence =
    "The agent could not take the task. Check its tab and dispatch the task again.";
  for (const width of [390, 800]) {
    await page.setViewportSize({ width, height: width === 390 ? 844 : 600 });
    await open(page, "en", { idleRefusal: true });
    const dispatch = page.locator("details.task-journal-action");
    await dispatch.getByText(text.dispatch, { exact: true }).click();
    await dispatch.getByRole("button", { name: text.choose }).click();
    await dispatch
      .getByRole("combobox", { name: text.agent })
      .selectOption(workerRole);
    await dispatch
      .getByRole("button", { name: text.send, exact: true })
      .click();
    const refusal = dispatch.getByText(sentence, { exact: true });
    await expect(refusal).toBeVisible();
    await refusal.scrollIntoViewIfNeeded();
    await expect(refusal).toBeInViewport();
    await shot(page, {
      path: info.outputPath(`dispatch-refusal-${width}.png`),
      animations: "disabled",
    });
  }
});

test("an unread dispatch receipt links to its existing agent tab @webkit", async ({
  page,
}, info) => {
  await page.setViewportSize({ width: 800, height: 600 });
  await open(page, "en", { unreadDispatch: true });
  const text = labels.en;
  const dispatch = page.locator("details.task-journal-action");
  await dispatch.getByText(text.dispatch, { exact: true }).click();
  await dispatch.getByRole("button", { name: text.choose }).click();
  await dispatch
    .getByRole("combobox", { name: text.agent })
    .selectOption(workerRole);
  await dispatch.getByRole("button", { name: text.send, exact: true }).click();
  const receipt = dispatch.getByRole("status");
  await expect(receipt).toContainText(
    "Task assigned, but Разработчик 2 will not read it on its own.",
  );
  await expect(receipt).toContainText(
    "In the agent’s tab, press ‘Restart the same session’ to start the task.",
  );
  const tab = receipt.getByRole("button", { name: "Open agent’s tab" });
  await tab.scrollIntoViewIfNeeded();
  await expect(tab).toBeInViewport();
  await expect
    .poll(() =>
      tab.evaluate((element) => {
        const box = element.getBoundingClientRect();
        return (
          document.elementFromPoint(
            box.x + box.width / 2,
            box.y + box.height / 2,
          ) === element
        );
      }),
    )
    .toBe(true);
  await shot(page, {
    path: info.outputPath("dispatch-unread-800.png"),
    animations: "disabled",
  });
  await tab.click();
  const opened = page.locator(`[role="tab"][data-terminal="${workerTerminal}"]`);
  await expect(opened).toBeVisible();
  await expect(opened).toHaveAttribute("aria-selected", "true");
  await expect(opened).toBeFocused();
  await shot(page, {
    path: info.outputPath("dispatch-open-agent-800.png"),
    animations: "disabled",
  });
  expect(await actionRequests(page)).toHaveLength(1);
});
