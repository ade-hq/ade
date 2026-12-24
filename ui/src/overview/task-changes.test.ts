import { describe, expect, it } from "vitest";
import { fixtureWelcome } from "../ipc/fake/core";
import { CoreHarness } from "../ipc/fake/harness";
import type {
  Common_TaskDetail,
  Common_TaskMergeCheck,
} from "../ipc/wire.generated";
import {
  WentOnError,
  access,
  anchorFor,
  commentText,
  compare,
  complete,
  fitsMail,
  issueOf,
  lineLimit,
  lineNumber,
  pagesOf,
  recipient,
  sendComment,
  type ChangeFile,
  type ChangeLine,
  type TaskDiff,
} from "./task-changes";
import { changesClient, watchChanges } from "./task-changes-client";

const project = "project-a";
const id = "task-a";
const base = "a".repeat(40);
const head = "b".repeat(40);
const revision = { project_id: project, task_id: id, base, head };
const role = { kind: "role", role_id: "worker" } as const;
const at = "2026-01-01T00:00:00Z";
const task: Common_TaskDetail = {
  id,
  project_id: project,
  key: "WEB-1",
  title: "Update layout",
  state: "open",
  kind: "implementation",
  status: "working",
  step: "worker",
  holder: { assignment_id: "active", holder: role, purpose: "work" },
  assignments: [
    {
      id: "active",
      task_id: id,
      parent_id: null,
      holder: role,
      purpose: "work",
      state: "open",
      attempt: 1,
      by: { kind: "owner" },
      note: null,
      subject: null,
      continues: null,
      same_maker_id: null,
      end: null,
      worker_ended: null,
      generations: [],
      started_at: at,
    },
  ],
  branch: "feature/layout",
  head,
  worktree_id: "tree",
  parent_id: null,
  report_id: null,
  stacked_on: null,
  review: null,
  ci: "none",
  outcome: null,
  created_at: at,
  updated_at: at,
  body: "",
  max_review_rounds: 2,
  created_by: { kind: "owner" },
  words: [],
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
  project_id: project,
  target: "main",
  target_head: "c".repeat(40),
  integration_head: head,
  ready: false,
  items: [],
  members: [
    {
      task_id: id,
      subject: { kind: "commit", base, head },
      items: [
        { name: "head_is_tip", state: "pass", reason: null, evidence: {} },
      ],
      covered_by: [],
      commits: [head],
    },
  ],
  at,
};

const line: ChangeLine = {
  kind: "context",
  old_line: 9,
  new_line: 12,
  text: "<b>repository content</b>",
};
const file: ChangeFile = {
  status: "renamed",
  old_path: "before.txt",
  new_path: "after\nfile.txt",
  lines: [line],
  binary: false,
  truncated: false,
};
const diff: TaskDiff = { ...revision, files: [file], truncated: false };
const current = () => true;
const view = { diff, branch: "feature/layout", target: recipient(task) };

function location(side: "old" | "new") {
  const anchor = anchorFor(view, file, line, side);
  if (!anchor) throw new Error("Expected a comment location");
  return anchor;
}

// Exercise the real adapter, op_id and envelope, substituting only the core.
async function setup() {
  const core = new CoreHarness();
  const client = await core.connect({
    ...fixtureWelcome,
    features: ["tasks", "task_diff"],
  });
  const state = {
    task: structuredClone(task),
    diff: structuredClone(diff),
    check: structuredClone(check),
    delivery: "queued",
  };
  core.onRequest = (request) => {
    const operation: string = request.op;
    switch (operation) {
      case "task.get":
        return core.reply(request, { task: state.task });
      case "merge.check":
        return core.reply(request, { check: state.check });
      case "task.diff":
        return core.reply(request, state.diff);
      case "mail.send":
        if (state.delivery === "lost") return core.disconnect();
        if (state.delivery === "denied" || state.delivery === "handoff")
          return core.refuse(request, {
            code:
              state.delivery === "denied" ? "permission_denied" : "conflict",
            retryable: false,
            admitted: false,
            details: {},
            message: "Refused",
          });
        if (!request.args || typeof request.args !== "object")
          throw new Error("Missing mail arguments");
        return core.reply(request, {
          message: {
            ...request.args,
            delivery: { state: state.delivery },
          },
        });
      default:
        throw new Error("Unexpected operation");
    }
  };
  return { core, api: changesClient(client), state };
}

describe("task comparison", () => {
  it("invalidates only the matching task, a gap or a lost connection", async () => {
    const core = new CoreHarness();
    const client = await core.connect();
    const reasons: string[] = [];
    const stop = watchChanges(
      client,
      project,
      () => id,
      (reason) => {
        reasons.push(reason);
      },
    );
    const update = (row: Common_TaskDetail, ev: number) =>
      core.frame({
        t: "evt",
        sub: 1,
        ev,
        name: "task.updated",
        data: { task: row, event: null },
      });
    update({ ...task, project_id: "other" }, 1);
    update({ ...task, id: "other" }, 2);
    expect(reasons).toEqual([]);
    update(task, 3);
    core.frame({
      t: "evt",
      sub: 1,
      name: "events.lagged",
      data: { cursor: { epoch: fixtureWelcome.core.instance_id, ev: 6 } },
    });
    core.disconnect();
    expect(reasons).toEqual(["stale", "stale", "offline"]);
    stop();
  });

  it("uses the member base even when the target differs and merge is blocked", async () => {
    const { api, core } = await setup();
    await expect(compare(api, project, task, current)).resolves.toEqual(view);
    expect(core.requests[1]).toMatchObject({ op: "task.diff", args: revision });
  });

  it("requires a matching inspection and never displays a superseded read", async () => {
    const { api, core } = await setup();
    await expect(
      compare(api, project, task, current, { ...revision, base: head }),
    ).rejects.toThrow("stale");
    expect(core.requests.map((r) => r.op)).toEqual(["merge.check"]);
    let active = true;
    const read = api.diff;
    api.diff = async (args) => {
      const result = await read(args);
      active = false;
      return result;
    };
    await expect(compare(api, project, task, () => active)).rejects.toThrow(
      "stale",
    );
    expect(core.requests.some((r) => r.op === "task.get")).toBe(false);
  });

  it("rejects moved tips, absent branches and a diff for another project", async () => {
    const { api, state } = await setup();
    await expect(
      compare(api, project, { ...task, branch: null }, current),
    ).rejects.toThrow("noRevision");
    state.diff.project_id = "other";
    await expect(compare(api, project, task, current)).rejects.toThrow("stale");
    state.diff.project_id = project;
    const tip = state.check.members[0]?.items[0];
    if (!tip) throw new Error("Missing tip check");
    tip.state = "fail";
    await expect(compare(api, project, task, current)).rejects.toThrow("stale");
  });

  it("tells an agent that goes on after its hand-in from every other moved tip", async () => {
    const moved = async (
      reason: string | null,
      change: Partial<Common_TaskDetail> = {},
    ) => {
      const { api, core, state } = await setup();
      const tip = state.check.members[0]?.items[0];
      if (!tip) throw new Error("Missing tip check");
      Object.assign(tip, { state: "fail", reason });
      const error: unknown = await compare(
        api,
        project,
        { ...task, ...change },
        current,
      ).catch((error: unknown) => error);
      // Everywhere else it reads as before, and the core is asked no more.
      expect(issueOf(error)).toBe("stale");
      expect(core.requests.map((r) => r.op)).toEqual(["merge.check"]);
      return error instanceof WentOnError;
    };
    expect(await moved("moved")).toBe(true);
    expect(await moved("no_branch")).toBe(false);
    expect(await moved(null)).toBe(false);
    expect(await moved("moved", { state: "closed" })).toBe(false);
    expect(await moved("moved", { holder: null })).toBe(false);
    for (const purpose of ["plan", "lead", "review"] as const)
      expect(
        await moved("moved", {
          holder: { assignment_id: "other", holder: role, purpose },
        }),
      ).toBe(false);
  });

  it("hears one event once, however many subscriptions bring it", async () => {
    const core = new CoreHarness();
    const client = await core.connect();
    const heads: (string | null | undefined)[] = [];
    const stop = watchChanges(
      client,
      project,
      () => id,
      (_, update) => {
        heads.push(update?.task.head);
      },
    );
    for (const [ev, now] of [
      [1, head],
      [2, base],
    ] as const)
      for (const sub of [1, 2])
        core.frame({
          t: "evt",
          sub,
          ev,
          name: "task.updated",
          data: { task: { ...task, head: now }, event: null },
        });
    expect(heads).toEqual([head, base]);
    stop();
  });

  it("requires negotiation and project grants even for a phone", async () => {
    expect(access(undefined, project)).toBe("offline");
    const core = new CoreHarness();
    const old = await core.connect();
    expect(access(changesClient(old), project)).toBe("unsupported");
    const phone = await new CoreHarness().connect({
      ...fixtureWelcome,
      features: ["tasks", "task_diff"],
      principal: { kind: "phone", via: "phone-session" },
      grants: [
        {
          ops: ["task.list", "task.get", "merge.check", "task.diff"],
          scope: { kind: "project", project_id: project },
        },
      ],
    });
    const api = changesClient(phone);
    expect(access(api, project)).toBeUndefined();
    expect(access(api, "other")).toBe("denied");
    await expect(
      sendComment(api, location("old"), "Note", current),
    ).rejects.toThrow("denied");
  });

  it("bounds long pages without dropping lines and blocks incomplete proof", () => {
    const lines = Array.from({ length: 500 }, (_, i) => ({
      ...line,
      text: String(i),
    }));
    const pages = pagesOf({ ...diff, files: [{ ...file, lines }] });
    expect(pages.length).toBeGreaterThan(1);
    expect(pages.flat().flatMap((part) => part.lines)).toEqual(lines);
    expect(complete(diff)).toBe(true);
    expect(complete({ ...diff, truncated: true })).toBe(false);
    for (const change of [
      { truncated: true },
      { binary: true },
      { old_path: null },
      { lines: [{ ...line, text: "x".repeat(lineLimit + 1) }] },
    ]) {
      const partial = { ...diff, files: [{ ...file, ...change }] };
      expect(complete(partial)).toBe(false);
    }
  });
});

describe("anchored task mail", () => {
  it.each(["old", "new"] as const)("guards %s lines", async (side) => {
    const { api, core, state } = await setup();
    const anchor = location(side);
    const old = side === "old";
    expect(anchor).toMatchObject({
      path: old ? file.old_path : file.new_path,
      side,
      line: old ? 9 : 12,
    });
    state.delivery = old ? "queued" : "delivered";
    const text = commentText(anchor, "Review this");
    expect(text).not.toContain(line.text);
    expect(text).toContain(JSON.stringify(anchor));
    await expect(
      sendComment(api, anchor, "Review this", current),
    ).resolves.toBe(old ? "queued" : "accepted");
    expect(core.requests.map((r) => r.op)).toEqual([
      "task.diff",
      "task.get",
      "mail.send",
    ]);
    expect(core.requests[2]).toMatchObject({
      op_id: expect.stringMatching(/^[0-9a-f-]{36}$/),
      args: {
        project_id: project,
        task_id: id,
        to: role,
        kind: "note",
        text,
        expected_task: { assignment_id: "active", base, head },
      },
    });
  });

  it("never invents a missing side, binary location or ambiguous file", () => {
    expect(
      lineNumber({ ...file, status: "added" }, line, "old"),
    ).toBeUndefined();
    expect(
      lineNumber({ ...file, status: "deleted" }, line, "new"),
    ).toBeUndefined();
    expect(lineNumber({ ...file, binary: true }, line, "new")).toBeUndefined();
    expect(lineNumber(file, { ...line, kind: "hunk" }, "old")).toBeUndefined();
    const duplicate = { ...view, diff: { ...diff, files: [file, file] } };
    expect(anchorFor(duplicate, file, line, "old")).toBeUndefined();
  });

  it("refuses absent, CLI and ambiguous active holders", () => {
    expect(recipient({ ...task, holder: null })).toBeUndefined();
    expect(
      recipient({
        ...task,
        holder: {
          holder: { kind: "cli", session: "planner" },
          purpose: "plan",
          assignment_id: "active",
        },
      }),
    ).toBeUndefined();
    const assignments = [...task.assignments, ...task.assignments];
    expect(recipient({ ...task, assignments })).toBeUndefined();
  });

  it("blocks a new assignment to the same role and a changed comparison", async () => {
    const { api, core, state } = await setup();
    const anchor = location("old");
    const holder = state.task.holder;
    const active = state.task.assignments[0];
    if (!holder || !active) throw new Error("Missing assignment");
    holder.assignment_id = "replacement";
    active.id = "replacement";
    await expect(sendComment(api, anchor, "Note", current)).rejects.toThrow(
      "stale",
    );
    state.task = task;
    state.diff.head = base;
    await expect(sendComment(api, anchor, "Note", current)).rejects.toThrow(
      "stale",
    );
    expect(core.requests.filter((r) => r.op === "mail.send")).toHaveLength(0);
  });

  it.each([
    ["denied", "denied"],
    ["handoff", "stale"],
    ["lost", "unknown"],
    ["failed", "failed"],
  ])("does not resend after %s", async (delivery, issue) => {
    const { api, core, state } = await setup();
    state.delivery = delivery;
    await expect(
      sendComment(api, location("new"), "Note", current),
    ).rejects.toThrow(issue);
    expect(core.requests.filter((r) => r.op === "mail.send")).toHaveLength(1);
  });

  it("includes the anchor header in the UTF-8 byte limit", () => {
    const anchor = location("new");
    const header = new TextEncoder().encode(commentText(anchor, ""));
    const remaining = 16_384 - header.length;
    const body =
      "я".repeat(Math.floor(remaining / 2)) + "x".repeat(remaining % 2);
    expect(fitsMail(anchor, body)).toBe(true);
    expect(fitsMail(anchor, body + "x")).toBe(false);
  });
});
