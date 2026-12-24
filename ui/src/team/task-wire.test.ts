import { describe, expect, test } from "vitest";
import type {
  Common_TaskCiReceipt,
  Common_TaskCiRequirement,
  Common_TaskClose,
  Common_TaskDetail,
  Common_TaskMail,
  Common_TaskMergeReceipt,
} from "../ipc/wire.generated";
import { checksOf, detailTask, summaryTask, threadOf } from "./task-wire";

// ADE-171 review B2 (rounds 1 and 2): «Проверки» says what the core says of
// the head. Each required job is listed by the receipt the core decides by,
// so a pull-request run never fills a push requirement, and a job without
// one is `missing`. Every receipt stays in the history apart from that.

const at = "2026-12-13T00:00:00.000Z";
const head = "c90e7d2a51b4f0e3c2d1a0b9f8e7d6c5b4a39281";

function receipt(
  check: string,
  id: number,
  event = "push",
): Common_TaskCiReceipt {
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
      event,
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

const rules = (
  ...items: (string | Common_TaskCiRequirement)[]
): Common_TaskCiRequirement[] =>
  items.map((item) => (typeof item === "string" ? { check: item } : item));

describe("checksOf", () => {
  test("a required job without a result keeps the head missing and is listed", () => {
    const checks = checksOf(
      detail("missing", [receipt("gate", 1)]),
      rules("gate", "e2e"),
    );
    expect(checks?.status).toBe("missing");
    expect(checks?.required?.map((item) => [item.name, item.status])).toEqual([
      ["gate", "passed"],
      ["e2e", "missing"],
    ]);
    // With no run of e2e at all, the row gives no pull-request reason.
    expect(checks?.required?.[1]?.pullRequestOnly).toBeUndefined();
    // The history has the job that ran, with its attempt.
    expect(checks?.items.map((item) => item.name)).toEqual(["gate"]);
    expect(checks?.items[0]?.attempts).toHaveLength(1);
  });

  test("a pull-request run does not fill a required job", () => {
    const checks = checksOf(
      detail("missing", [
        receipt("gate", 1),
        receipt("e2e", 2, "pull_request"),
      ]),
      rules("gate", "e2e"),
    );
    expect(checks?.required?.map((item) => [item.name, item.status])).toEqual([
      ["gate", "passed"],
      ["e2e", "missing"],
    ]);
    // The missing row says only a pull-request run is there.
    expect(checks?.required?.[1]?.pullRequestOnly).toBe(true);
    // The run is in the history, marked as one the rules do not count.
    const e2e = checks?.items.find((item) => item.name === "e2e");
    expect(e2e?.attempts?.[0]?.pullRequest).toBe(true);
    expect(checks?.run).toBe("#541");
  });

  test("a push-only requirement is not filled by a newer pull-request run", () => {
    const checks = checksOf(
      detail("failed", [
        receipt("e2e", 1, "push"),
        { ...receipt("e2e", 2, "pull_request"), accepted: false },
      ]),
      rules({ check: "e2e", events: ["push"] }),
    );
    // The core decides by the push run, not by the newer pull-request one.
    expect(checks?.required?.[0]?.status).toBe("passed");
    expect(checks?.items[0]?.attempts?.map((item) => item.pullRequest)).toEqual(
      [true, undefined],
    );
  });

  test("a requirement that lists pull_request counts that run", () => {
    const checks = checksOf(
      detail("passed", [receipt("e2e", 2, "pull_request")]),
      rules({ check: "e2e", events: ["push", "pull_request"] }),
    );
    expect(checks?.required?.[0]?.status).toBe("passed");
    expect(checks?.items[0]?.attempts?.[0]?.pullRequest).toBeUndefined();
  });

  test("a job the policy no longer names keeps its history", () => {
    const checks = checksOf(
      detail("passed", [receipt("gate", 2), receipt("lint", 1)]),
      rules("gate"),
    );
    expect(checks?.required?.map((item) => item.name)).toEqual(["gate"]);
    expect(checks?.items.map((item) => item.name)).toEqual(["gate", "lint"]);
    expect(checks?.items[1]?.attempts).toHaveLength(1);
  });

  test("with no receipt at all the required jobs still show", () => {
    const checks = checksOf(detail("missing", []), rules("gate"));
    expect(checks?.status).toBe("missing");
    expect(checks?.run).toBe("");
    expect(checks?.required?.map((item) => item.status)).toEqual(["missing"]);
    expect(checks?.items).toEqual([]);
  });

  test("policy all lists every job that ran, with no required list", () => {
    const checks = checksOf(
      detail("running", [
        receipt("gate", 1),
        receipt("e2e", 2, "pull_request"),
      ]),
      null,
    );
    // The header follows the core even when every listed job passed.
    expect(checks?.status).toBe("running");
    expect(checks?.required).toBeUndefined();
    expect(checks?.items.map((item) => item.name)).toEqual(["e2e", "gate"]);
  });

  test("a check that stands still is kept on the row beside the CI state", () => {
    const keys = { key: () => null };
    const standing = {
      state: "not_started",
      check: "gate",
      since: at,
      url: "https://github.com/example/shop/actions/runs/1",
    } as const;
    const summary = detail("running", []);
    const task = summaryTask({ ...summary, ci_standing: standing }, keys);
    expect([task.ci, task.ciStanding]).toEqual(["running", standing]);
    expect(summaryTask(summary, keys).ciStanding).toBeNull();
  });

  test("what the returns left out stays on the row of the task", () => {
    const keys = { key: () => null };
    const summary = detail("passed", []);
    const not_done = {
      items: ["Export: no access to the storage"],
      assignment_id: "01a254bc-f780-7006-8006-5eed00000009",
      at,
    };
    expect(summaryTask({ ...summary, not_done }, keys).notDone).toEqual(
      not_done,
    );
    expect(summaryTask(summary, keys).notDone).toBeUndefined();
  });

  test("a project that needs no checks has no checks part", () => {
    expect(checksOf(detail("none", [receipt("gate", 1)]), rules("gate"))).toBe(
      null,
    );
  });
});

test("only an answer closes a question in the thread, and one that went up says so (ADE-523)", () => {
  const mail = (id: string, more: Partial<Common_TaskMail>) =>
    ({
      id,
      from: { kind: "role", role_id: "worker" },
      to: { kind: "role", role_id: "lead" },
      kind: "question",
      text: "Which one?",
      reply_to: null,
      sent_at: at,
      delivery: { state: "acked", reach: "on_read", failed: null },
      ...more,
    }) as Common_TaskMail;
  const question = mail("m1", { raised: { to: "owner", at } });
  const reply = (kind: "note" | "answer") =>
    mail("m2", { kind, reply_to: "m1", sent_at: "2026-12-13T00:05:00.000Z" });

  // «I am on it» leaves the question open (tasks.md 3.6).
  expect(threadOf([reply("note"), question])[0]).toMatchObject({
    answered: false,
    raisedToOwner: true,
  });
  expect(threadOf([reply("answer"), question])[0]?.answered).toBe(true);
  // With the PM it is not yet the owner's.
  const withPm = mail("m1", { raised: { to: "pm", at, pm: "pm" } });
  expect(threadOf([withPm])[0]?.raisedToOwner).toBeUndefined();
});

test("a repository without checks is named on the open task and on the merged one", () => {
  const keys = { key: () => null };
  const parts = { events: [], mail: [], check: null };
  const open = detail("none", []);
  const shown = detailTask({ ...open, ci_reason: "no_checks" }, parts, keys);
  expect(shown.ciReason).toBe("no_checks");
  expect(detailTask(open, parts, keys).ciReason).toBeNull();

  // The core reads a closed task's commit no more: its receipt says it.
  const merged = (reason: string | null) => {
    const ci = { name: "ci_passed", state: "not_required", reason } as const;
    const items = [{ ...ci, evidence: {} }];
    return detailTask(
      {
        ...open,
        state: "closed",
        merge: {
          state: "merged",
          items,
          members: [],
        } as Partial<Common_TaskMergeReceipt> as Common_TaskMergeReceipt,
        close: {
          outcome: "merged",
          at,
          by: { kind: "owner" },
          gate: { result: "none", head: null, receipt_ids: [] },
          typed: [],
          missing: [],
        } as Partial<Common_TaskClose> as Common_TaskClose,
      },
      parts,
      keys,
    );
  };
  const without = merged("no_checks");
  expect([without.ciReason, without.close?.noChecks]).toEqual([
    "no_checks",
    true,
  ]);
  const byRule = merged(null);
  expect([byRule.ciReason, byRule.close?.noChecks]).toEqual([null, false]);
});
