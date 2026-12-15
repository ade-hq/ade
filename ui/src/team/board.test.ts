import { expect, test } from "vitest";
import {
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
