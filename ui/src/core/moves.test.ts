// What the role tab keeps of an account move (accounts.md 5). A stale reply
// that replaces a newer one shows a finished move at a step it has passed; a
// refusal without its reason leaves the owner guessing why the account failed.
import { flush } from "solid-js";
import { describe, expect, test } from "vitest";
import { CoreError } from "../ipc/client";
import type {
  Common_Account,
  Common_AccountMove,
  Common_AccountMoveSkip,
} from "../ipc/wire.generated";
import { language, setLanguage, strings } from "../strings";
import {
  displayedMoveSkipText,
  keepsFollowing,
  moveErrorText,
  moveKey,
  moveSkipText,
  moveStepText,
  moveTargets,
  noTargetText,
  originBars,
  ownMoveSpeaks,
  plainHome,
  refusedForBilling,
  returnedForBilling,
  settled,
  signInBars,
  withMove,
} from "./moves";

const move = (patch: Partial<Common_AccountMove> = {}): Common_AccountMove => ({
  move_id: "01a254bc-f780-7006-8006-5eed00000006",
  terminal_id: "01a254bc-f780-7006-8006-5eed00000002",
  role_id: "01a254bc-f780-7006-8006-5eed00000003",
  client: "claude_code",
  from_account_id: "01a254bc-f780-7006-8006-5eed00000004",
  to_account_id: "01a254bc-f780-7006-8006-5eed00000005",
  trigger: "manual",
  evidence: null,
  vendor_session_id: "session",
  state: "verifying",
  outcome: null,
  lost: [],
  failure: null,
  created_at: "2026-12-10T10:00:00.000Z",
  updated_at: "2026-12-10T10:00:05.000Z",
  ...patch,
});

describe("the moves of the roles", () => {
  test("a role's moves are kept apart from another role's", () => {
    const other = move({
      role_id: "01a254bc-f780-7006-8006-5eed00000099",
      state: "starting",
    });
    const moves = withMove(withMove({}, move()), other);
    expect(moves[moveKey(move())]?.state).toBe("verifying");
    expect(moves[moveKey(other)]?.state).toBe("starting");
  });

  test("a reply read before the one held does not replace it", () => {
    const done = move({
      state: "done",
      outcome: "moved",
      updated_at: "2026-12-10T10:00:09.000Z",
    });
    const slow = move({ updated_at: "2026-12-10T10:00:05.000Z" });
    expect(withMove(withMove({}, done), slow)[moveKey(done)]).toBe(done);
  });

  test("a newer reply replaces the one held, and a move without a role is told by its tab", () => {
    const tabOnly = move({ role_id: null });
    expect(moveKey(tabOnly)).toBe(tabOnly.terminal_id);
    const later = move({
      state: "done",
      outcome: "moved",
      updated_at: "2026-12-10T10:00:09.000Z",
    });
    expect(withMove(withMove({}, move()), later)[moveKey(later)]).toBe(later);
  });

  test("only done and failed moves are settled", () => {
    expect(settled(move({ state: "done" }))).toBe(true);
    expect(settled(move({ state: "failed" }))).toBe(true);
    expect(settled(move({ state: "waiting_turn_end" }))).toBe(false);
    expect(settled(move({ state: "rolling_back" }))).toBe(false);
  });
});

describe("following a move", () => {
  test("one failed read is tried again, two in a row end the following", () => {
    expect(keepsFollowing(move(), 0)).toBe(true);
    expect(keepsFollowing(move(), 1)).toBe(true);
    expect(keepsFollowing(move(), 2)).toBe(false);
  });

  test("a settled move is not read again", () => {
    expect(keepsFollowing(move({ state: "done", outcome: "moved" }), 0)).toBe(
      false,
    );
    expect(keepsFollowing(move({ state: "failed" }), 0)).toBe(false);
  });
});

// ADE-591: the subscription was shown as paying, and that ended.
describe("a move whose billing changed", () => {
  const account = "01a254bc-f780-7006-8006-5eed00000005";
  const details = {
    reason: "billing_changed",
    account_id: account,
    billing_route_verified: false,
  };
  const refusal = (code: "conflict" | "no_move_target", details: object) =>
    new CoreError({
      code,
      message: "refused",
      retryable: true,
      admitted: false,
      details: { ...details },
    });
  const returned = move({
    state: "failed",
    outcome: "rolled_back",
    failure: {
      code: "conflict",
      message: "refused",
      retryable: true,
      admitted: true,
      details,
    },
  });

  // A millisecond before and after the move's own id, with tails that order the other way.
  const earlier = { id: "01a254bc-f77f-7fff-bfff-5eedffffffff" };
  const later = { id: "01a254bc-f781-7000-8000-5eed00000000" };

  test("is refused in its own words, for its account", () => {
    expect(moveErrorText("conflict", details)).toBe(
      strings.terminal.role.moveBillingChanged,
    );
    expect(refusedForBilling(refusal("conflict", details))).toBe(account);
    expect(
      refusedForBilling(refusal("conflict", { state: "handing_over" })),
    ).toBe(undefined);
    expect(refusedForBilling(new Error("lost"))).toBe(undefined);
    expect(refusedForBilling(undefined)).toBe(undefined);
  });

  test("says why it went back, also over the plan's word of the same move", () => {
    expect(returnedForBilling(returned)).toBe(true);
    expect(ownMoveSpeaks(returned, null)).toBe(true);
    expect(ownMoveSpeaks(returned, { id: returned.move_id })).toBe(true);
  });

  test("gives way only to a later switch in the plan's word", () => {
    // The plan can still name the switch before this one.
    expect(ownMoveSpeaks(returned, earlier)).toBe(true);
    expect(ownMoveSpeaks(returned, later)).toBe(false);
  });

  test("leaves every other ended move to the plan's word", () => {
    const failed = move({ state: "failed", outcome: "rolled_back" });
    expect(returnedForBilling(failed)).toBe(false);
    expect(ownMoveSpeaks(failed, null)).toBe(false);
    expect(ownMoveSpeaks(move({ state: "done", outcome: "moved" }), null)).toBe(
      false,
    );
    // One that still runs has the line whatever the plan names.
    expect(ownMoveSpeaks(move(), later)).toBe(true);
  });
});

describe("the refusal of a target", () => {
  const text = strings.terminal.role.moveSkipped;

  test("names the reason the core gave for the account", () => {
    for (const reason of Object.keys(text))
      expect(
        moveErrorText("no_move_target", {
          skipped: { account_id: "any", reason },
        }),
      ).toBe(text[reason]);
  });

  test("says for a move by hand that the account was asked, and what came of it", () => {
    const until = "2030-01-01T10:00:00Z";
    const said = (asked: string, more: object = {}) =>
      moveErrorText("no_move_target", {
        skipped: {
          account_id: "any",
          reason: "left_on_limit",
          asked,
          ...more,
        },
      });
    const { moveLeftNoRoom, moveLeftNoAnswer } = strings.terminal.role;
    expect(said("no_room", { until })).toBe(moveLeftNoRoom(until));
    expect(said("no_answer", { until })).toBe(moveLeftNoAnswer(until));
    expect(said("no_room")).toBe(moveLeftNoRoom());
    expect(said("no_answer")).toBe(moveLeftNoAnswer());
  });

  test("has a line for every reason the core can give", () => {
    expect(Object.keys(text).sort()).toEqual([
      "home",
      "left_on_limit",
      "metered",
      "reading_full",
      "reading_unknown",
      "signed_out",
    ]);
  });

  test("an automatic move says that Codex has not approved the hooks", () => {
    expect(moveSkipText("codex_trust_pending")).toBe(
      strings.terminal.role.autoMoveSkipped.codex_trust_pending,
    );
    expect(moveSkipText("codex_trust_pending")).toContain("Codex");
    // Its next step stands once: a move by hand has its own, longer text.
    expect(moveSkipText("codex_trust_pending")).toMatch(
      /Запустите в нём агента|Start an agent in it/,
    );
    expect(strings.terminal.role.moveCodexTrustPending).not.toContain(
      moveSkipText("codex_trust_pending"),
    );
  });

  test("a slowed account says until when, and only when that is known", () => {
    const text = strings.terminal.role;
    const until = "2026-12-10T10:00:00.000Z";
    expect(moveSkipText("slowed", until)).toBe(text.moveSkippedSlowed(until));
    expect(moveSkipText("slowed", until)).toMatch(
      /остаток сохранён до |the rest is kept until /,
    );
    expect(moveSkipText("slowed")).toMatch(
      /^(Лимит этого аккаунта на исходе, остаток сохранён\.|This account is close to its limit, and the rest is kept\.)$/,
    );
  });

  test("a move by hand to an account without the approval says what to do", () => {
    const said = moveErrorText("move_not_supported", {
      reason: "codex_trust_pending",
    });
    expect(said).toBe(strings.terminal.role.moveCodexTrustPending);
    expect(said).toContain("0.178");
    expect(said).toContain("/hooks");
  });

  test("an account with its sessions in its own folder has its own line", () => {
    const said = moveErrorText("move_not_supported", { reason: "plain_home" });
    expect(said).toBe(strings.terminal.role.movePlainHome);
    // The way that is left, in words that also fit the handover's own panel.
    expect(said).toMatch(/замените агента|replace the agent/);
    expect(moveErrorText("conflict", { reason: "plain_home" })).toBe(undefined);
    expect(moveErrorText("move_not_supported", { reason: "no_resume" })).toBe(
      undefined,
    );
  });

  test("leaves other refusals and unknown reasons to the general line", () => {
    expect(moveErrorText("conflict", { skipped: { reason: "home" } })).toBe(
      undefined,
    );
    expect(moveErrorText("no_move_target", {})).toBe(undefined);
    expect(
      moveErrorText("no_move_target", { skipped: { reason: "other" } }),
    ).toBe(undefined);
  });

  test("a Qwen Code move copies nothing, and says it checks the shared history", () => {
    const qwen = move({ client: "qwen_code", state: "preparing" });
    expect(moveStepText(qwen)).toBe(strings.terminal.role.movePreparingShared);
    // The Claude Code move still copies its transcript, and a Qwen move's other steps read as any.
    expect(moveStepText(move({ state: "preparing" }))).toBe(
      strings.terminal.role.moveStep.preparing,
    );
    expect(moveStepText({ ...qwen, state: "verifying" })).toBe(
      strings.terminal.role.moveStep.verifying,
    );
  });
});

describe("the accounts a move offers", () => {
  const account = (
    id: string,
    client: Common_Account["client"],
    origin: Common_Account["home"]["origin"],
    patch: Partial<Common_Account> = {},
  ): Common_Account => ({
    id,
    client,
    label: id,
    kind: "subscription",
    overage: "none",
    home: {
      path: `/accounts/${id}`,
      canonical_path: `/accounts/${id}`,
      location: origin === "created" ? "ade" : "elsewhere",
      origin,
      state: "ok",
    },
    is_default: false,
    sign_in: {
      state: "signed_in",
      source: "vendor_status",
      method: null,
      checked_at: "2026-12-10T10:00:00.000Z",
      identity: null,
      plan: null,
      expires_at: null,
    },
    limits: null,
    projection: "none",
    created_at: "2026-12-10T10:00:00.000Z",
    updated_at: "2026-12-10T10:00:00.000Z",
    ...patch,
  });
  const offered = (accounts: Common_Account[], current: string) =>
    moveTargets(accounts, current).map(({ id }) => id);

  for (const client of ["codex", "qwen_code"] as const) {
    test(`${client}: an account the app did not create is not a target`, () => {
      const accounts = [
        account("current", client, "created"),
        account("created", client, "created"),
        account("adopted", client, "adopted"),
      ];
      expect(offered(accounts, "current")).toEqual(["created"]);
      expect(accounts.map(plainHome)).toEqual([false, false, true]);
    });

    test(`${client}: a session on such an account has no target`, () => {
      const accounts = [
        account("adopted", client, "adopted"),
        account("created", client, "created"),
      ];
      expect(offered(accounts, "adopted")).toEqual([]);
    });
  }

  test("the origin is the reason when nothing else bars the account", () => {
    const accounts = [
      account("current", "codex", "created"),
      account("overage", "codex", "created", { overage: "possible" }),
      account("adopted", "codex", "adopted"),
    ];
    expect(offered(accounts, "current")).toEqual([]);
    expect(originBars(accounts, "current")).toBe(true);
  });

  test("the origin is not the reason when each account has charges", () => {
    const accounts = [
      account("current", "codex", "created"),
      account("created", "codex", "created", { overage: "possible" }),
      account("adopted", "codex", "adopted", { overage: "possible" }),
      account("key", "codex", "adopted", { kind: "api_key" }),
    ];
    expect(offered(accounts, "current")).toEqual([]);
    expect(originBars(accounts, "current")).toBe(false);
  });

  test("a sign-in is named only where it would make a target", () => {
    const signIn = account("any", "codex", "adopted").sign_in;
    const current = account("current", "codex", "created");
    const adopted = account("adopted", "codex", "adopted");
    for (const state of ["signed_out", "expired"] as const) {
      const sign_in = { ...signIn, state };
      const out = account("out", "codex", "adopted", { sign_in });
      expect(offered([current, out], "current")).toEqual([]);
      expect(signInBars([current, out], "current")).toBe(false);
      expect(originBars([current, out], "current")).toBe(true);

      // Both reasons hold; the tab names the sign-in, which can be repaired.
      const created = account("created", "codex", "created", { sign_in });
      const all = [current, adopted, out, created];
      expect(offered(all, "current")).toEqual([]);
      expect(signInBars(all, "current")).toBe(true);
    }
  });

  test("the sign-in is the reason when an account without charges is signed out", () => {
    const signIn = account("any", "claude_code", "created").sign_in;
    const current = account("current", "claude_code", "created");
    const charged = account("overage", "claude_code", "created", {
      overage: "possible",
    });
    for (const state of ["signed_out", "expired"] as const) {
      const out = account("out", "claude_code", "created", {
        sign_in: { ...signIn, state },
      });
      expect(offered([current, out], "current")).toEqual([]);
      expect(signInBars([current, out], "current")).toBe(true);
      expect(signInBars([current, charged, out], "current")).toBe(true);
    }
    // Neither the session's own account nor one with charges makes it so.
    const own = {
      ...current,
      sign_in: { ...signIn, state: "expired" },
    } as const;
    const both = { ...charged, sign_in: own.sign_in };
    expect(signInBars([own, charged, both], "current")).toBe(false);
  });

  // ADE-665: a refused list said that there is no other account.
  test("only a list that was read says that there is no account to move to", () => {
    const text = strings.terminal.role;
    const current = account("current", "claude_code", "created");
    const said = (value?: Common_Account[]) =>
      noTargetText({ value }, "current");
    expect(said()).toBe(strings.wizard.agents.loadFailed);
    expect(said([])).toBe(text.moveNoTarget);
    expect(said([current])).toBe(text.moveNoTarget);
    expect(
      said([current, account("other", "claude_code", "created")]),
    ).toBeUndefined();
  });

  test("Claude Code moves from and to an account the app did not create", () => {
    const accounts = [
      account("current", "claude_code", "adopted"),
      account("other", "claude_code", "adopted"),
    ];
    expect(offered(accounts, "current")).toEqual(["other"]);
  });

  test("an account the core would refuse for its plan or sign-in is left out", () => {
    const signIn = account("any", "codex", "created").sign_in;
    const accounts = [
      account("current", "codex", "created"),
      account("key", "codex", "created", { kind: "api_key" }),
      account("overage", "codex", "created", { overage: "possible" }),
      account("out", "codex", "created", {
        sign_in: { ...signIn, state: "signed_out" },
      }),
      account("expired", "codex", "created", {
        sign_in: { ...signIn, state: "expired" },
      }),
    ];
    expect(offered(accounts, "current")).toEqual([]);
  });
});

test.each([
  {
    locale: "en",
    metered: "Work on this account can cost money.",
    unverified: "Subscription billing could not be verified.",
  },
  {
    locale: "ru",
    metered: "Работа на этом аккаунте может стоить денег.",
    unverified: "Не удалось подтвердить оплату по подписке.",
  },
] as const)(
  "$locale keeps the wording of stored skips without an explanation",
  ({ locale, metered, unverified }) => {
    const previous = language();
    setLanguage(locale);
    flush();
    try {
      const account_id = "01a254bc-f780-7006-8006-5eed00000008";
      expect(displayedMoveSkipText({ account_id, reason: "metered" })).toBe(
        metered,
      );
      expect(
        displayedMoveSkipText({ account_id, reason: "billing_route_unknown" }),
      ).toBe(unverified);
    } finally {
      setLanguage(previous);
      flush();
    }
  },
);

test.each(["en", "ru"] as const)(
  "%s names the Antigravity candidate's billing refusal on the tab",
  (locale) => {
    const cases = [
      {
        explanation: { reason: "paid_key", client: "antigravity" },
        en: "Antigravity runs on an API key here, and the key would pay.",
        ru: "Antigravity работает здесь через API-ключ. Оплата пойдёт с ключа.",
      },
      {
        explanation: { reason: "antigravity_adc" },
        en: "Google Cloud sign-in is enabled. Work may be billed there instead of to the subscription.",
        ru: "Включён вход через Google Cloud: работа может списываться там, а не с подписки.",
      },
      {
        explanation: { reason: "antigravity_settings" },
        en: "Could not read the Antigravity settings.",
        ru: "Не удалось прочитать настройки Antigravity.",
      },
      {
        explanation: { reason: "billing_route_unknown" },
        en: "Subscription billing could not be verified.",
        ru: "Не удалось подтвердить оплату по подписке.",
      },
      {
        explanation: { reason: "antigravity_version" },
        en: "Update Antigravity to version 1.5.32 or later to verify subscription billing.",
        ru: "Чтобы проверить оплату по подписке, обновите Antigravity до версии 1.5.32 или новее.",
      },
    ] satisfies {
      explanation: Common_AccountMoveSkip["explanation"];
      en: string;
      ru: string;
    }[];
    const previous = language();
    setLanguage(locale);
    flush();
    try {
      for (const { explanation, ...words } of cases) {
        const shown = displayedMoveSkipText({
          account_id: "01a254bc-f780-7006-8006-5eed00000008",
          reason: "unavailable",
          explanation,
        });
        expect(shown, explanation.reason).toBe(words[locale]);
      }
    } finally {
      setLanguage(previous);
      flush();
    }
  },
);
