import { expect, test } from "vitest";
import type { Common_Account } from "../ipc/wire.generated";
import {
  askedAccounts,
  changedAnswers,
  chargedAccounts,
  labelsOf,
  leftAccounts,
  leftReason,
  leftToPerson,
  leftWithStart,
  moveChargeCheck,
  someFull,
} from "./extra-charges";
import { strings } from "../strings";

const account = (
  id: string,
  overage: Common_Account["overage"],
  more: Partial<Common_Account> = {},
) =>
  ({
    id,
    label: id,
    overage,
    kind: "subscription",
    client: "claude_code",
    sign_in: { state: "signed_in", method: "claude.ai" },
    ...more,
  }) as Common_Account;
const passed = (...ids: string[]) =>
  ids.map((account_id) => ({ account_id, reason: "metered" }));

test("shows the account named by the core alone and clears it when the answer is known", () => {
  const amber = account("Amber", "unknown");
  const other = account("Cedar", "unknown");
  const proof = {
    charge_check: { account_id: amber.id, remaining_percent: 90 },
  };
  expect(
    moveChargeCheck({ skipped: passed(amber.id) }, [amber]),
  ).toBeUndefined();
  expect(moveChargeCheck(proof, [other, amber])).toEqual({
    accountId: amber.id,
    line: strings.core.launchAccount.moveChecksProgram(
      amber.label,
      strings.percentOf(90),
    ),
  });
  expect(
    moveChargeCheck(proof, [other, { ...amber, overage: "none" }]),
  ).toBeUndefined();
  expect(
    moveChargeCheck(proof, [
      account(amber.id, "possible", {
        extra_charges: {
          source: "person",
          last_known: {
            overage: "possible",
            source: "claude_usage",
            checked_at: "2026-12-27T08:00:00.000Z",
          },
        },
      }),
    ]),
  ).toBeUndefined();
  expect(
    moveChargeCheck(proof, [other, { ...amber, kind: "api_key" }]),
  ).toBeUndefined();
  expect(moveChargeCheck(proof, [other])).toBeUndefined();
});

test("a known clear program answer needs a button only after a failed recheck", () => {
  const last = {
    overage: "none",
    source: "claude_usage",
    checked_at: "2026-12-27T08:00:00.000Z",
  } as const;
  const dated = account("Amber", "unknown", {
    extra_charges: { last_known: last },
  });
  const proof = {
    charge_check: { account_id: dated.id, remaining_percent: 90 },
  };
  expect(moveChargeCheck(proof, [dated])).toBeUndefined();
  expect(
    moveChargeCheck(proof, [
      {
        ...dated,
        extra_charges: { last_known: { ...last, check_failed: true } },
      },
    ])?.accountId,
  ).toBe(dated.id);
});

test("only a subscription marked as able to charge is left to the person", () => {
  const paid = account("paid", "possible");
  const accounts = [
    paid,
    account("open", "unknown"),
    account("free", "none"),
    account("key", "possible", { kind: "api_key" }),
    account("other", "possible", { client: "codex" }),
    account("qwen", "possible", { client: "qwen_code" }),
    account("outside", "possible"),
  ];
  const all = passed("paid", "open", "free", "key", "other", "qwen");
  expect(chargedAccounts(all, "claude_code", accounts)).toEqual([paid]);
  // adehq reads no answer about extra charges for this program.
  expect(chargedAccounts(all, "qwen_code", accounts)).toEqual([]);
  // Passed over for its limit, it only waits.
  expect(
    chargedAccounts(
      [{ account_id: "paid", reason: "vendor_limit_reached" }],
      "claude_code",
      accounts,
    ),
  ).toEqual([]);
});

// adehq cannot tell whose subscription a token is, and an answer on extra charges does not change it.
test("an account on a token is left to the person for the token, whatever they answered", () => {
  const signedIn = (method: string, state = "signed_in") =>
    ({ sign_in: { state, method } }) as Partial<Common_Account>;
  const token = signedIn("oauth_token");
  const words = strings.accounts.extraCharges;
  const refused = [
    ["unknown", "metered"],
    ["none", "billing_unverified"],
  ] as const;
  for (const [overage, reason] of refused) {
    const own = account("own", overage, token);
    const rows = [{ account_id: "own", reason }];
    const left = leftToPerson(rows, "claude_code", [own]);
    expect(left).toEqual({ charged: [], token: [own] });
    expect(leftReason(labelsOf(left!))).toBe(words.leftByToken(["own"]));
    expect(leftWithStart(labelsOf(left!))).toBe(words.byToken(["own"]));
    expect(leftToPerson(rows, "codex", [own])).toBeUndefined();
  }

  // One that the person said can charge has both reasons, and is still one account.
  const paid = account("own", "possible", token);
  const twice = leftToPerson(passed("own"), undefined, [paid])!;
  expect(twice).toEqual({ charged: [paid], token: [paid] });
  expect(leftAccounts(twice)).toEqual([paid]);

  // Each sort has its own sentence.
  const mixed = [account("paid", "possible"), account("own", "none", token)];
  const both = leftToPerson(passed("paid", "own"), undefined, mixed)!;
  expect(leftReason(labelsOf(both))).toBe(
    `${words.leftToPerson(["paid"])}. ${words.leftByToken(["own"])}`,
  );
  expect(leftWithStart(labelsOf(both))).toBe(
    `${words.charged(["paid"])} ${words.byToken(["own"])}`,
  );

  // Nothing of it is said of the plan's sign-in, a key, a token that is signed out, or a limit.
  const others = [
    account("open", "unknown"),
    account("key", "unknown", signedIn("api_key")),
    account("out", "unknown", signedIn("oauth_token", "signed_out")),
    account("other", "unknown", { ...token, client: "codex" }),
  ];
  const all = passed("open", "key", "out", "other");
  expect(leftToPerson(all, undefined, others)).toBeUndefined();
  const full = [{ account_id: "own", reason: "vendor_limit_reached" }];
  const own = account("own", "unknown", token);
  expect(leftToPerson(full, undefined, [own])).toBeUndefined();
});

test("a limit beside an account that can charge is said too", () => {
  expect(someFull(passed("paid"))).toBe(false);
  expect(
    someFull([
      ...passed("paid"),
      { account_id: "full", reason: "vendor_limit_reached" },
    ]),
  ).toBe(true);
});

test("the check asks about subscriptions only and saves what the person changed", () => {
  const accounts = [
    account("a", "unknown"),
    account("b", "possible"),
    account("key", "unknown", { kind: "api_key" }),
    account("by-key", "unknown", {
      sign_in: { state: "signed_in", method: "api_key" },
    } as Partial<Common_Account>),
  ];
  expect(askedAccounts(accounts).map(({ id }) => id)).toEqual(["a", "b"]);
  expect(
    changedAnswers({ a: "none", b: "possible", gone: "none" }, accounts),
  ).toEqual([{ account_id: "a", overage: "none" }]);
});
