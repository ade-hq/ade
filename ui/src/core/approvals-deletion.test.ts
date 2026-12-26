// What a deletion asks for is named (control.md 5.3): the folder of a
// worktree, the agents of a reap.
import { describe, expect, test } from "vitest";
import type { Common_ControlApproval } from "../ipc/wire.generated";
import { strings } from "../strings";
import { approvalWhat, reapNames } from "./approvals";

const text = strings.control.waiting;

const approval = (
  op: string,
  subject: Partial<Common_ControlApproval["subject"]> = {},
): Common_ControlApproval => ({
  id: "01a254bc-f780-7006-8006-5eed00000010",
  project_id: "01a254bc-f780-7006-8006-5eed00000001",
  requester: { kind: "cli" },
  op,
  reasons: ["cli_write"],
  subject: { terms: {}, ...subject },
  state: "pending",
  created_at: "2026-12-10T10:00:00.000Z",
  expires_at: "2026-12-10T22:00:00.000Z",
  decided_at: null,
});

describe("what a deletion asks for", () => {
  test("names the folder of the worktree, on any system", () => {
    for (const [path, folder] of [
      ["~/project/.worktrees/payments/f-409-email-login", "f-409-email-login"],
      ["C:\\project\\.worktrees\\site\\fix-login\\", "fix-login"],
    ] as const)
      expect(
        approvalWhat(approval("worktree.remove", { worktree_path: path })),
      ).toBe(text.removeFolder(folder));
  });

  test("keeps the old words for a core that names no folder", () => {
    expect(approvalWhat(approval("worktree.remove"))).toBe(
      text.what["worktree.remove"]!(""),
    );
  });

  test("names two agents of a reap and counts the rest", () => {
    const titles: Record<string, string> = { "dev-2": "Developer 2" };
    const named = (keys: string) =>
      approvalWhat(
        approval("role.reap", { text: keys }),
        (key) => titles[key] ?? key,
      );
    expect(named("dev-2")).toBe(text.reapNamed("Developer 2", 0));
    expect(named("dev-2, dev-3")).toBe(text.reapNamed("Developer 2, dev-3", 0));
    expect(named("dev-2, dev-3, dev-4, dev-5")).toBe(
      text.reapNamed("Developer 2, dev-3", 2),
    );
    // The number does not break off from its word.
    expect(named("dev-2, dev-3, dev-4, dev-5")).toMatch(
      /ещё\u00a02|2\u00a0more/,
    );
    // The opened list is read by the same titles as the row.
    expect(reapNames("dev-2, dev-3", (key) => titles[key] ?? key)).toEqual([
      "Developer 2",
      "dev-3",
    ]);
  });

  test("keeps the old words for a reap that lists nobody", () => {
    expect(approvalWhat(approval("role.reap"))).toBe(
      text.what["role.reap"]!(""),
    );
  });
});
