import { describe, expect, test } from "vitest";
import type {
  Common_TaskCiReceipt,
  Common_TaskDetail,
} from "../ipc/wire.generated";
import { checksOf } from "./task-wire";

// ADE-171 review B2: «Проверки» says what the core says of the head. A
// required job without a receipt keeps the head `missing`, and is listed.

const at = "2026-12-13T00:00:00.000Z";
const head = "c90e7d2a51b4f0e3c2d1a0b9f8e7d6c5b4a39281";

function receipt(check: string, id: number): Common_TaskCiReceipt {
  return {
    id: `01a254bc-f780-7001-8001-00000000c${String(id).padStart(3, "0")}`,
    project_id: "01a254bc-f780-7001-8001-0000000000a1",
    head,
    check,
    check_id: id,
    app: "github-actions",
    status: "completed",
    conclusion: "success",
    run: {
      id: 541,
      attempt: 1,
      head,
      repository: "example/granit",
      workflow: "gate",
      event: "push",
      ref: "refs/heads/full/granit",
      url: "https://github.com/example/granit/actions/runs/541/attempts/1",
    },
    runner: null,
    accepted: true,
    refused: null,
    superseded_by: null,
    read_at: at,
  };
}

function detail(
  ci: Common_TaskDetail["ci"],
  checks: Common_TaskCiReceipt[],
): Common_TaskDetail {
  return {
    id: "01a254bc-f780-7001-8001-0000000000b1",
    project_id: "01a254bc-f780-7001-8001-0000000000a1",
    key: "F-97",
    title: "Схема v2: таблицы",
    kind: "implementation",
    state: "open",
    step: "merge",
    status: "waiting",
    holder: null,
    parent_id: null,
    worktree_id: null,
    branch: "granit/f-97",
    head,
    report_id: null,
    stacked_on: null,
    review: null,
    ci,
    outcome: null,
    created_at: at,
    updated_at: at,
    body: "",
    words: [],
    max_review_rounds: 2,
    created_by: { kind: "owner" },
    assignments: [],
    reviews: [],
    verifications: [],
    findings: [],
    same_maker: [],
    checks,
    merge: null,
    close: null,
    earlier_closes: [],
  };
}

describe("checksOf", () => {
  test("a required job without a result keeps the head missing and is listed", () => {
    const checks = checksOf(detail("missing", [receipt("gate", 1)]), [
      "gate",
      "e2e",
    ]);
    expect(checks?.status).toBe("missing");
    expect(checks?.items.map((item) => [item.name, item.status])).toEqual([
      ["gate", "passed"],
      ["e2e", "missing"],
    ]);
    // The attempts stay with their job; the missing one has none.
    expect(checks?.items[0]?.attempts).toHaveLength(1);
    expect(checks?.items[1]?.attempts).toBeUndefined();
  });

  test("with no receipt at all the required jobs still show", () => {
    const checks = checksOf(detail("missing", []), ["gate"]);
    expect(checks?.status).toBe("missing");
    expect(checks?.run).toBe("");
    expect(checks?.items.map((item) => item.status)).toEqual(["missing"]);
  });

  test("the header follows the core even when every listed job passed", () => {
    const checks = checksOf(detail("running", [receipt("gate", 1)]), null);
    expect(checks?.status).toBe("running");
  });

  test("a project that needs no checks has no checks part", () => {
    expect(checksOf(detail("none", [receipt("gate", 1)]), ["gate"])).toBe(null);
  });
});
