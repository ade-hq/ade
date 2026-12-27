// What «Ждёт вас» reads from an approval (control.md 5.3, 5.4). A decided
// approval left in the list asks the owner twice; the second button on a card
// that is not about a subscription's overage would consent to the wrong thing.
import { describe, expect, test } from "vitest";
import type { Common_ControlApproval } from "../ipc/wire.generated";
import { strings } from "../strings";
import type { ControlAccount } from "../data/projects-source";
import {
  approvalTags,
  approvalWhat,
  approvalWho,
  approvalWhy,
  changedAccount,
  minutesSince,
  overageConsent,
  pendingApprovals,
} from "./approvals";

const project = "01a254bc-f780-7006-8006-5eed00000001";
const other = "01a254bc-f780-7006-8006-5eed00000002";
const account = "01a254bc-f780-7006-8006-5eed00000003";

const approval = (
  patch: Partial<Common_ControlApproval> = {},
): Common_ControlApproval => ({
  id: "01a254bc-f780-7006-8006-5eed00000010",
  project_id: project,
  requester: {
    kind: "role",
    role_id: "01a254bc-f780-7006-8006-5eed00000004",
    key: "lead",
    title: "Lead",
  },
  op: "agent.start",
  reasons: ["overage_account"],
  subject: {
    terms: {
      set: "worker",
      client: "claude_code",
      account_id: account,
      account_kind: "subscription",
      overage: "unknown",
      model: null,
      effort: null,
    },
    role_key: "dev-2",
    role_title: "Developer 2",
  },
  state: "pending",
  created_at: "2026-12-10T10:00:00.000Z",
  expires_at: "2026-12-10T22:00:00.000Z",
  decided_at: null,
  ...patch,
});

describe("pending approvals", () => {
  test("keep only the pending ones, of the named project, newest first", () => {
    const listed = [
      approval({ id: "a", created_at: "2026-12-10T10:00:00.000Z" }),
      approval({ id: "b", created_at: "2026-12-10T10:05:00.000Z" }),
      approval({ id: "c", state: "approved" }),
      approval({ id: "d", state: "denied" }),
      approval({ id: "e", state: "used" }),
      approval({ id: "f", state: "expired" }),
      approval({ id: "g", project_id: other }),
      approval({ id: "h", project_id: null }),
    ];
    expect(pendingApprovals(listed, project).map(({ id }) => id)).toEqual([
      "b",
      "a",
    ]);
    expect(pendingApprovals(listed).map(({ id }) => id)).toEqual([
      "b",
      "a",
      "g",
      "h",
    ]);
  });

  test("two asked at the same moment keep one order", () => {
    const at = "2026-12-10T10:00:00.000Z";
    const listed = [
      approval({ id: "y", created_at: at }),
      approval({ id: "x", created_at: at }),
    ];
    expect(pendingApprovals(listed).map(({ id }) => id)).toEqual(["x", "y"]);
  });
});

describe("the second button", () => {
  test("consents for the approval's project and resolved account", () => {
    expect(overageConsent(approval())).toEqual({
      projectId: project,
      accountId: account,
    });
  });

  test("is absent where 5.4 gives no consent", () => {
    // Paid per use: every start spends, so there is nothing to consent to once.
    expect(
      overageConsent(
        approval({
          reasons: ["api_account"],
          subject: {
            terms: { account_id: account, account_kind: "api_key" },
          },
        }),
      ),
    ).toBeNull();
    expect(overageConsent(approval({ project_id: null }))).toBeNull();
    expect(
      overageConsent(approval({ subject: { terms: { set: "worker" } } })),
    ).toBeNull();
    expect(
      overageConsent(approval({ reasons: ["standing_role", "cli_write"] })),
    ).toBeNull();
  });

  // Event: an agent starts on Antigravity without naming the account. Each such
  // start asks, whatever the project allowed.
  test("is absent where nobody knows who pays", () => {
    expect(
      overageConsent(
        approval({ reasons: ["overage_account", "payer_unknown"] }),
      ),
    ).toBeNull();
  });
});

describe("the row's words", () => {
  const text = strings.control.waiting;

  test("name who asks", () => {
    expect(approvalWho(approval())).toBe("Lead");
    expect(approvalWho(approval({ requester: { kind: "cli" } }))).toBe(
      text.cli,
    );
    expect(
      approvalWho(
        approval({ requester: { kind: "cli", session: "night-lead" } }),
      ),
    ).toBe(text.session("night-lead"));
  });

  test("name what for, with the role or without one", () => {
    expect(approvalWhat(approval())).toBe(
      text.what["agent.start"]!("Developer 2"),
    );
    expect(
      approvalWhat(
        approval({
          subject: { terms: {}, role_key: "dev-3" },
          op: "agent.stop",
        }),
      ),
    ).toBe(text.what["agent.stop"]!("dev-3"));
    expect(
      approvalWhat(
        approval({ op: "control.session.open", subject: { terms: {} } }),
      ),
    ).toBe(text.what["control.session.open"]!(text.agent));
    // An operation the window has no words for keeps its own name.
    expect(approvalWhat(approval({ op: "project.future" }))).toBe(
      "project.future",
    );
  });

  test("give every reason, in the core's order", () => {
    const why = approvalWhy(
      approval({ reasons: ["cli_write", "external_worktree"] }),
    );
    const first = text.reasons.cli_write;
    expect(why.toLocaleLowerCase()).toBe(
      `${first}, ${text.reasons.external_worktree}`.toLocaleLowerCase(),
    );
    expect(why.charAt(0)).toBe(first.charAt(0).toLocaleUpperCase());
  });

  test("name every reason short in the closed row", () => {
    expect(
      approvalTags(approval({ reasons: ["cli_write", "external_worktree"] })),
    ).toEqual([text.tags.cli_write, text.tags.external_worktree]);
  });
});

// 5.4: «Разрешать в этом проекте» consents to the terms the card shows; an
// account whose spending past the plan or billing changed since gets none.
describe("terms the window heard change", () => {
  const known = (patch: Partial<ControlAccount> = {}): ControlAccount => ({
    label: "Claude",
    client: "claude_code",
    kind: "subscription",
    overage: "unknown",
    ...patch,
  });

  test("hold while the account reads as the card does", () => {
    expect(changedAccount(approval(), known())).toBeNull();
    expect(changedAccount(approval(), undefined)).toBeNull();
  });

  test("change with the spending past the plan or the billing", () => {
    const possible = known({ overage: "possible" });
    expect(changedAccount(approval(), possible)).toBe(possible);
    const prepaid = known({ kind: "prepaid" });
    expect(changedAccount(approval(), prepaid)).toBe(prepaid);
  });
});

test("minutes since never run below zero", () => {
  const at = Date.parse("2026-12-10T10:00:00.000Z");
  expect(minutesSince("2026-12-10T09:54:30.000Z", at)).toBe(5);
  expect(minutesSince("2026-12-10T10:01:00.000Z", at)).toBe(0);
});
