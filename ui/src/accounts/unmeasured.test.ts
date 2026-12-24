// What the page says about a subscription whose use is never measured (ADE-730,
// accounts.md 4.4): a ceiling there is a ban that nothing can check, a share
// does not count, and a running agent is not stopped.
import { describe, expect, test } from "vitest";
import { choiceReason, launchErrorText } from "../core/launch-account";
import { CoreError } from "../ipc/client";
import { en } from "../i18n/en";
import { ru } from "../i18n/ru";
import type {
  Common_Account,
  Common_AccountClient,
  Common_AccountPlanGate,
} from "../ipc/wire.generated";
import { strings } from "../strings";
import { shareText } from "../usage/texts";
import type { LimitsAccount } from "../usage/usage-source";
import { failureText, problemText } from "../wizard/creation";
import { accountErrorText } from "./errors";
import { ceilingText, gateLine } from "./gates";
import { startLine } from "./StartAccounts";
import {
  leftOutNote,
  notCounted,
  refusedCeiling,
  rowNote,
  standingCeiling,
  unmeasured,
  unmeasuredName,
  zeroLimitNote,
} from "./unmeasured";

const words = strings.accounts.unmeasured;
const unknown = {
  state: "unknown",
  percent: null,
  window: null,
  resets_at: null,
} as const;
const none = { ...unknown, state: "none" } as const;

const account = (
  client: Common_AccountClient,
  more: Partial<Common_Account> = {},
) =>
  ({
    id: `id-${client}`,
    client,
    label: client,
    kind: "subscription",
    overage: "none",
    home: { state: "ok" },
    sign_in: { state: "signed_in" },
    ...more,
  }) as Common_Account;

const banned = account("qwen_code", {
  limit_ceiling_percent: 50,
  ceiling: unknown,
});
const refusal = {
  account_id: banned.id,
  reason: "ceiling_unknown",
  limit_percent: 50,
};

describe("which accounts are never measured", () => {
  test("Qwen Code and OpenCode subscriptions only", () => {
    expect(unmeasured(account("qwen_code"))).toBe(true);
    expect(unmeasured(account("open_code2"))).toBe(true);
    expect(unmeasured(account("qwen_code", { kind: "api_key" }))).toBe(false);
    for (const client of ["claude_code", "codex", "antigravity"] as const)
      expect(unmeasured(account(client))).toBe(false);
  });

  test("only a ceiling above 0 refuses every start", () => {
    expect(standingCeiling(banned)).toBe(50);
    expect(
      standingCeiling(account("qwen_code", { limit_ceiling_percent: 0 })),
    ).toBeNull();
    expect(standingCeiling(account("qwen_code"))).toBeNull();
    expect(
      standingCeiling(account("claude_code", { limit_ceiling_percent: 50 })),
    ).toBeNull();
  });
});

describe("a limit that does not count an account", () => {
  const qwen = account("qwen_code");
  const listed = [account("claude_code"), qwen];

  test("is not said of a limit of 0 or of no limit", () => {
    for (const limit of [0, null, undefined]) {
      expect(leftOutNote(listed, limit)).toBeNull();
      expect(rowNote(qwen, [limit, null])).toBeNull();
    }
    expect(rowNote(qwen, [30, 0])).toBeNull();
  });

  test("is said of a limit above 0", () => {
    expect(leftOutNote(listed, 50)).toBe(words.leftOut("qwen_code"));
    expect(rowNote(qwen, [50, null])).toBe(words.row);
    expect(rowNote(account("claude_code"), [50, null])).toBeNull();
  });
});

describe("the words", () => {
  test("a limit of 0 names the agents that adehq does not stop", () => {
    const three = ["Qwen Code", "OpenCode", "Antigravity"];
    expect(en.accounts.unmeasured.zero(three)).toBe(
      "A 0% limit does not stop a running Qwen Code, OpenCode or Antigravity agent. Stop it yourself.",
    );
    expect(ru.accounts.unmeasured.zero(three)).toBe(
      "Предел 0\u00a0% не остановит работающего агента Qwen Code, OpenCode или Antigravity. Остановите его сами.",
    );
    expect(en.accounts.unmeasured.zero(["Qwen Code"])).toContain(
      "running Qwen Code agent",
    );
    expect(
      zeroLimitNote([
        account("claude_code"),
        account("open_code2"),
        account("antigravity"),
        account("open_code2"),
      ]),
    ).toBe(words.zero(["OpenCode", "Antigravity"]));
    expect(
      zeroLimitNote([account("claude_code"), account("codex")]),
    ).toBeNull();
  });

  test("OpenCode is named without its version", () => {
    expect(unmeasuredName("open_code2")).toBe("OpenCode");
    expect(unmeasuredName("qwen_code")).toBe("Qwen Code");
  });

  test("a standing ceiling says that no session starts", () => {
    expect(ceilingText(banned)).toBe(words.ceiling(50));
    expect(gateLine("ceiling", 50, unknown, true)).toBe(words.ceiling(50));
    const measured = account("claude_code", {
      limit_ceiling_percent: 50,
      ceiling: unknown,
    });
    expect(ceilingText(measured)).not.toBe(words.ceiling(50));
  });

  test("a share with no state is said not to count", () => {
    const share: Common_AccountPlanGate = {
      kind: "project_share",
      limit_percent: 40,
      vendor_percent: null,
      gate: none,
    };
    expect(notCounted(share)).toBe(true);
    expect(notCounted({ ...share, limit_percent: null })).toBe(false);
    expect(notCounted({ ...share, kind: "ceiling" })).toBe(false);
    const counted = { basis: "unknown", inferred_end: false } as const;
    const line = shareText(
      "share",
      { limit_percent: 40, gate: none, ...counted },
      { client: "qwen_code", reading: {} } as LimitsAccount,
    );
    expect(line).toContain(words.notCounted);
  });
});

describe("a start that such a ceiling refuses", () => {
  test("says the true reason instead of unknown limits", () => {
    const line = words.refused(50, "Qwen Code");
    expect(refusedCeiling("account_unusable", refusal, [banned])).toBe(line);
    expect(
      problemText(
        { code: "account_unusable", details: refusal, pointer: "/roles/0" },
        [banned],
      ),
    ).toBe(line);
    expect(
      failureText(
        {
          code: "account_unusable",
          message: "",
          retryable: false,
          admitted: false,
          details: refusal,
        },
        [banned],
      ),
    ).toBe(line);
  });

  test("keeps other refusals and measured accounts as they were", () => {
    expect(
      refusedCeiling(
        "account_unusable",
        { ...refusal, reason: "share_reached" },
        [banned],
      ),
    ).toBeUndefined();
    expect(
      refusedCeiling("account_unusable", refusal, [
        { ...banned, client: "claude_code" },
      ]),
    ).toBeUndefined();
  });

  test("says it of the account the person chose", () => {
    const why = words.reason("Qwen Code");
    expect(choiceReason("ceiling_unknown", undefined, "qwen_code")).toBe(why);
    expect(choiceReason("ceiling_unknown", undefined, "codex")).toBe(
      strings.core.launchAccount.reasons.unread,
    );
    const error = new CoreError({
      code: "account_unusable",
      message: "",
      retryable: false,
      admitted: false,
      details: { ...refusal, chosen_by: "person" },
    });
    expect(
      launchErrorText(
        error,
        () => "A",
        false,
        false,
        () => "qwen_code",
      ),
    ).toBe(strings.core.launchAccount.refused("A", why));
  });

  test("the line about a new tab has words, not the code", () => {
    const skipped = (reason: string) =>
      startLine("qwen_code", { kind: "unusable", label: "A", reason });
    expect(skipped("ceiling_unknown")).toContain(words.startReason);
    expect(skipped("share_reached")).toContain(
      strings.core.launchAccount.reasons.share,
    );
  });

  test("a new ceiling is refused in words", () => {
    expect(
      accountErrorText("invalid_argument", { reason: "not_measured" }),
    ).toBe(words.notSet);
  });
});
