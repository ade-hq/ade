import { describe, expect, it } from "vitest";
import { CoreError } from "../ipc/client";
import type {
  Common_TaskBoard,
  Common_sprint_preview_result,
} from "../ipc/wire.generated";
import { changedPreview, daysLeft, outcomeOf, sprintProgress } from "./sprints";

const submitted: Common_sprint_preview_result = {
  sprint_id: "sprint",
  destination_id: null,
  preview_token: "original",
  tasks: [
    { task_id: "task", key: "APP-1", title: "Follow up", status: "todo" },
  ],
  staying: [],
};
const refusal = (preview: unknown) =>
  new CoreError({
    code: "conflict",
    message: "List changed",
    admitted: false,
    retryable: false,
    details: { reason: "sprint_preview_changed", preview },
  });

describe("sprint views", () => {
  it("counts only unarchived cards in current sprint progress", () => {
    const done: Common_TaskBoard = {
      status: "done",
      position: 0,
      assignees: [],
      labels: [],
      sprint_id: "sprint",
      archived_at: null,
    };
    const open: Common_TaskBoard = { ...done, status: "todo" };
    const archivedAt = "2026-12-15T10:00:00.000Z";
    const archivedDone = { board: { ...done, archived_at: archivedAt } };
    const archivedOpen = { board: { ...open, archived_at: archivedAt } };
    expect(
      sprintProgress([
        { board: done },
        { board: open },
        archivedDone,
        archivedOpen,
      ]),
    ).toEqual({ done: 1, total: 2 });
    expect(sprintProgress([archivedDone, archivedOpen])).toEqual({
      done: 0,
      total: 0,
    });
  });
  it("takes the core’s replacement list and token for a second confirmation", () => {
    const updated = {
      ...submitted,
      preview_token: "updated",
      tasks: [],
      staying: [{ ...submitted.tasks[0]!, reason: "archived" as const }],
    };
    expect(changedPreview(refusal(updated), submitted)).toEqual(updated);
    expect(
      changedPreview(
        refusal({ ...updated, destination_id: "other" }),
        submitted,
      ),
    ).toBeUndefined();
    expect(
      changedPreview(
        refusal({ ...updated, tasks: [{ key: "APP-1" }] }),
        submitted,
      ),
    ).toBeUndefined();
    expect(
      changedPreview(
        refusal({
          ...updated,
          staying: [{ ...updated.staying[0], reason: "moved" }],
        }),
        submitted,
      ),
    ).toBeUndefined();
  });

  it("reads saved outcomes from both snapshot formats", () => {
    const moved = submitted.tasks[0]!;
    const legacy = { destination_id: "next", tasks: [moved] };
    expect(outcomeOf(moved, legacy)).toEqual({
      kind: "moved",
      destination_id: "next",
    });
    expect(outcomeOf({ ...moved, status: "done" }, legacy)).toEqual({
      kind: "done",
    });
    expect(
      outcomeOf({ ...moved, outcome: { kind: "archived" } }, legacy),
    ).toEqual({ kind: "archived" });
  });

  it("counts inclusive calendar days through month and daylight-saving changes", () => {
    expect(daysLeft("2026-11-02", "2026-10-31")).toBe(3);
    expect(daysLeft("2026-11-02", "2026-11-02")).toBe(1);
    expect(daysLeft("2026-11-02", "2026-11-03")).toBe(0);
  });
});
