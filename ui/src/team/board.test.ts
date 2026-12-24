import { expect, test } from "vitest";
import type { Common_TaskEvent } from "../ipc/wire.generated";
import {
  boardActivityText,
  boardDraft,
  boardEditPatch,
  pullRequestLabel,
  safePullRequest,
} from "./board";
import type { Task } from "./team-source";

test("a title edit preserves fields changed by another device", () => {
  const task = {
    id: "ALPHA-1",
    title: "Original title",
    step: "worker",
    status: "working",
    holder: null,
    branch: null,
    updatedMinutes: 0,
    handoffs: [],
    messages: [],
    review: null,
    checks: null,
    merge: { status: "not_ready", note: null, commit: null },
    parentId: "parent-task",
    board: {
      status: "todo",
      position: 10,
      assignees: [{ kind: "person", id: "person-1", name: "Alex" }],
      labels: ["payments"],
      sprint_id: null,
      archived_at: null,
      pull_request_url: "https://example.com/pull/1",
    },
  } satisfies Task;
  const original = boardDraft(task);
  const draft = { ...original, title: "New title" };

  task.board.labels.push("review");
  task.board.assignees[0]!.name = "Alex B";
  task.board.pull_request_url = "https://example.com/pull/2";

  expect(original.labels).toBe("payments");
  expect(original.assignees).toEqual([
    { kind: "person", id: "person-1", name: "Alex" },
  ]);
  expect(boardEditPatch(original, draft)).toEqual({ title: "New title" });
  expect(
    boardEditPatch(original, {
      ...original,
      labels: " payments\n\n",
      title: "Original title ",
    }),
  ).toEqual({});
  expect(boardEditPatch(original, { ...original, pullRequest: "" })).toEqual({
    board: { pull_request_url: null },
  });
});

test("activity keeps the execution label and shows the column on a move", () => {
  const at = "2026-12-15T10:00:00Z";
  const event = {
    n: 1,
    task_id: "task",
    project_id: "project",
    at,
    by: { kind: "core" },
  } as const;
  const board = {
    assignees: [],
    labels: [],
    sprint_id: null,
    archived_at: null,
    position: 1024,
  };
  const cases = [
    ["dispatched", "in_progress", "Assigned work · In progress"],
    ["merged", "done", "Merged · Done"],
    ["closed", "done", "Closed · Done"],
    ["reopened", "in_progress", "Reopened · In progress"],
    ["updated", "todo", "Moved task · To do"],
  ] as const;
  for (const [kind, status, label] of cases) {
    const data = {
      board: { ...board, status },
      fields: ["board.status", "board.position"],
    };
    expect(boardActivityText({ ...event, kind, data })).toBe(label);
  }

  const rankOnly = {
    board: { ...board, status: "done" },
    fields: ["board.position"],
  } satisfies Common_TaskEvent["data"];
  expect(boardActivityText({ ...event, kind: "merged", data: rankOnly })).toBe(
    "Merged",
  );
  expect(boardActivityText({ ...event, kind: "updated", data: rankOnly })).toBe(
    "Changed position",
  );
  expect(
    boardActivityText({
      ...event,
      kind: "updated",
      data: { ...rankOnly, fields: ["board.position", "title"] },
    }),
  ).toBe("Changed position · Done");
  expect(
    boardActivityText({
      ...event,
      kind: "updated",
      data: {
        board: { ...board, status: "done", archived_at: at },
        fields: ["board.archived_at"],
      },
    }),
  ).toBe("Archived task");
});

test("the journal names why the agent stopped, as it was at that time (ADE-522)", () => {
  const at = "2026-12-15T10:00:00Z";
  const row = (worker_ended?: object) =>
    boardActivityText({
      n: 1,
      task_id: "task",
      project_id: "project",
      at,
      by: { kind: "core" },
      kind: "worker_ended",
      data: { assignment_id: "work", ...(worker_ended && { worker_ended }) },
    } as Common_TaskEvent);
  expect(row({ reason: "signed_out", evidence: "turn_error", at })).toBe(
    "The account needs a new sign-in",
  );
  expect(
    row({
      reason: "turn_ended",
      evidence: "quiet",
      since: "2026-12-15T09:55:00Z",
      at,
    }),
  ).toBe("No sign of work for 5 min");
  expect(row({ reason: "from_a_newer_core", evidence: "quiet", at })).toBe(
    "Agent stopped working",
  );
  expect(row()).toBe("Agent stopped working");
});

test("the journal names a warning, as it was at that time (ADE-524)", () => {
  const at = "2026-12-15T10:00:00Z";
  const row = (kind: string, more: object = {}) =>
    boardActivityText({
      n: 1,
      task_id: "task",
      project_id: "project",
      at,
      by: { kind: "core" },
      kind: "worker_warned",
      data: {
        assignment_id: "work",
        worker_warning: { kind, since: "2026-12-15T09:30:00Z", at, ...more },
      },
    } as unknown as Common_TaskEvent);
  expect(row("silent")).toBe("No sign of work for 30 min");
  expect(row("silent", { command_since: "2026-12-15T09:15:00Z" })).toBe(
    "One command has been running for 45 min",
  );
  expect(row("repeating")).toBe("Keeps repeating the same action");
  expect(row("refusals")).toBe("Keeps asking for what it is not allowed to do");
  expect(row("from_a_newer_core")).toBe("Warning");
});

test("the journal says who was told that nobody answered (ADE-523)", () => {
  const row = (raised_to: "pm" | "owner") =>
    boardActivityText({
      n: 1,
      task_id: "task",
      project_id: "project",
      at: "2026-12-15T10:00:00Z",
      by: { kind: "core" },
      kind: "raised",
      data: { message_id: "question", raised_to },
    });
  expect(row("pm")).toBe("No response: PM told");
  expect(row("owner")).toBe("No response: you were told");
});

test("pull request links use HTTPS without credentials and have concise labels", () => {
  for (const link of [
    "http://example.com/pull/18",
    "javascript:alert(1)",
    "https://user@example.com/pull/18",
  ]) {
    expect(safePullRequest(link)).toBeNull();
  }
  const canonical = "https://example.com/pull/18";
  expect(safePullRequest("  HTTPS://EXAMPLE.COM/pull/18  ")).toBe(canonical);
  expect(pullRequestLabel(canonical)).toBe("#18");
  expect(pullRequestLabel("https://example.com/review/latest")).toBe(
    "example.com",
  );
});

test("the journal says that the person has seen what is not done", () => {
  expect(
    boardActivityText({
      n: 1,
      task_id: "task",
      project_id: "project",
      at: "2026-12-24T10:00:00Z",
      by: { kind: "owner" },
      kind: "updated",
      data: { fields: ["not_done.seen_at"] },
    }),
  ).toBe("You saw what is not done");
});
