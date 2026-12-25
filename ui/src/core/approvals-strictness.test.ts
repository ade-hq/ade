// The card of a proposed step (strictness.md 4). One press on it lets agents
// touch money and data in a branch without a question, so it has to name the
// branch and say where that is.
import { describe, expect, test } from "vitest";
import type {
  Common_ControlApproval,
  Common_StrictnessStep,
} from "../ipc/wire.generated";
import { CoreError } from "../ipc/client";
import { strings } from "../strings";
import {
  approvalWhat,
  approvalWhy,
  decisionText,
  proposalWithdrawn,
  proposedStep,
} from "./approvals";
import { describeError } from "./errors";

const text = strings.control.waiting;
type Step = Common_StrictnessStep | null;

const proposal = (
  from: Step,
  step: Step,
  project: Step = null,
): Common_ControlApproval => ({
  id: "01a254bc-f780-7006-8006-5eed00000010",
  project_id: "01a254bc-f780-7006-8006-5eed00000001",
  requester: {
    kind: "role",
    role_id: "01a254bc-f780-7006-8006-5eed00000004",
    key: "pm",
    title: "PM",
  },
  op: "strictness.set",
  reasons: ["strictness"],
  subject: {
    terms: {
      strictness: {
        branch: "try",
        from,
        before: from ?? project,
        step,
        after: step ?? project,
      },
    },
    branch: "try",
    text: "On the test server just do it.",
    text_truncated: false,
  },
  state: "pending",
  created_at: "2026-12-12T08:25:00.000Z",
  expires_at: "2026-12-12T20:25:00.000Z",
  decided_at: null,
});

describe("a proposed step", () => {
  test("the row names the branch and the step", () => {
    const said = approvalWhat(proposal("usual", "draft"));
    expect(said).toBe(text.strictness.what("try", text.strictness.steps.draft));
    expect(said).toContain("try");
    expect(approvalWhy(proposal("usual", "draft")).toLocaleLowerCase()).toBe(
      text.reasons.strictness.toLocaleLowerCase(),
    );
  });

  test("a place without a step and a step taken away have words", () => {
    const { steps, none, asProject } = text.strictness;
    expect(proposedStep(proposal(null, "careful"))).toMatchObject({
      now: none,
      next: steps.careful,
    });
    expect(proposedStep(proposal(null, "draft", "usual"))).toMatchObject({
      now: asProject(steps.usual),
      next: steps.draft,
    });
    expect(proposedStep(proposal("fast", null))).toMatchObject({
      now: steps.fast,
      next: asProject(none),
    });
    expect(proposedStep(proposal("fast", null, "usual"))).toMatchObject({
      now: steps.fast,
      next: asProject(steps.usual),
    });
  });

  test("only a loose step warns about money and data", () => {
    const loose = (["draft", "fast", "usual", "careful", null] as const).filter(
      (step) => proposedStep(proposal("usual", step))?.loose,
    );
    expect(loose).toEqual(["draft", "fast"]);
    // A step taken away: the project's is the one that counts then.
    const left = (["draft", "fast", "usual", "careful", null] as const).filter(
      (project) => proposedStep(proposal("maximum", null, project))?.loose,
    );
    expect(left).toEqual(["draft", "fast"]);
  });

  test("a review by the same maker names the task and why it is asked", () => {
    const start = proposal("usual", "draft");
    const asked: Common_ControlApproval = {
      ...start,
      op: "task.dispatch",
      subject: {
        terms: {},
        role_title: "Reviewer",
        same_maker: {
          task_id: "01a254bc-f780-7006-8006-5eed00000006",
          key: "SHOP-12",
          title: "Refund a payment",
          vendors: ["anthropic"],
          why: "The other account is at its limit until tomorrow.",
        },
      },
    };
    expect(proposedStep(asked)).toBeNull();
    expect(approvalWhat(asked)).toBe(text.sameMaker.what("SHOP-12"));
    expect(approvalWhy(asked).toLocaleLowerCase()).toBe(
      text.sameMaker.why.toLocaleLowerCase(),
    );
    // The press on a start starts an agent, and its row says so.
    const both = approvalWhat({ ...asked, op: "agent.start" });
    expect(both).toBe(text.what["agent.start"]!("Reviewer"));
  });

  // Event: the second account is removed while the request waits, and the press
  // was answered "already decided", though the request still stood there.
  test("a press without a second maker says what is missing", () => {
    const refused = (details: Record<string, unknown>) =>
      new CoreError({
        code: "conflict",
        message: "The core's words",
        retryable: false,
        admitted: false,
        details,
      });
    const one = refused({ reason: "one_maker", makers: ["anthropic"] });
    const { refused: missing } = strings.core.oneMaker;
    expect(describeError(one, false, decisionText).text).toBe(missing);
    // The merge rules are refused with the same reason.
    expect(describeError(one).text).toBe(missing);
    const decided = refused({ state: "denied" });
    expect(describeError(decided, false, decisionText).text).toBe(text.gone);
  });

  // Event: the person sets the branch's step on the page while the PM's
  // proposal still waits; the press withdraws it, and its row leaves.
  test("a proposal that the branch has outrun is said to be withdrawn", () => {
    const refused = (reason: string) =>
      new CoreError({
        code: "approval_invalid",
        message: "The core's words",
        retryable: false,
        admitted: false,
        details: { approval_id: "a", reason, changed: ["strictness"] },
      });
    const asked = proposal(null, "draft", "usual");
    expect(proposalWithdrawn(asked, refused("terms_changed"))).toBe(
      text.strictness.withdrawn("try"),
    );
    expect(proposalWithdrawn(asked, refused("expired"))).toBeNull();
    const start = { ...asked, op: "agent.start", subject: { terms: {} } };
    expect(proposalWithdrawn(start, refused("terms_changed"))).toBeNull();
  });

  test("another request proposes no step", () => {
    const other = proposal("usual", "draft");
    expect(proposedStep({ ...other, subject: { terms: {} } })).toBeNull();
  });
});
