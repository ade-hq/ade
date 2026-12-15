import { describe, expect, it } from "vitest";
import { CoreError } from "../ipc/client";
import type { Common_sprint_preview_result } from "../ipc/wire.generated";
import { changedPreview, daysLeft, outcomeOf } from "./sprints";

const submitted: Common_sprint_preview_result = {
  sprint_id: "sprint",
  destination_id: null,
  preview_token: "original",
  tasks: [
    { task_id: "task", key: "APP-1", title: "Follow up", status: "todo" },
  ],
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
  it("takes the core’s replacement list and token for a second confirmation", () => {
    const updated = { ...submitted, preview_token: "updated", tasks: [] };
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
