import { expect, test } from "vitest";
import type {
  Common_Account,
  Common_PaymentTerms,
} from "../ipc/wire.generated";
import { shownPayment } from "./payment-terms";

test("ADE-1083 only free terms can be sent without a visible cost line", () => {
  const connection = { welcome: { features: ["payment_terms"] } };
  const free = {
    account_id: "account",
    payer: "subscription",
    extra_charges: "none",
    google_cloud: "off",
  } satisfies Common_PaymentTerms;
  const paid = {
    ...free,
    extra_charges: "possible",
  } satisfies Common_PaymentTerms;
  const unreadable = {
    ...free,
    google_cloud: "unreadable",
  } satisfies Common_PaymentTerms;
  const account = {
    id: "account",
    label: "Work account",
    client: "antigravity",
    kind: "subscription",
    overage: "none",
    home: {
      path: "/accounts/work",
      canonical_path: "/accounts/work",
      location: "ade",
      origin: "created",
      state: "ok",
    },
    is_default: false,
    sign_in: {
      state: "signed_in",
      source: "vendor_status",
      method: null,
      checked_at: null,
      identity: null,
      plan: null,
      expires_at: null,
    },
    limits: null,
    projection: "none",
    created_at: "2026-01-01T00:00:00Z",
    updated_at: "2026-01-01T00:00:00Z",
  } satisfies Common_Account;

  expect(
    shownPayment(connection, { ...account, payment_terms: free }, false),
  ).toEqual({ payment_terms: free });
  for (const payment_terms of [paid, unreadable]) {
    expect(
      shownPayment(connection, { ...account, payment_terms }, false),
    ).toEqual({});
    expect(
      shownPayment(connection, { ...account, payment_terms }, true),
    ).toEqual({ payment_terms });
  }
  expect(shownPayment(connection, undefined, false)).toEqual({});
  expect(shownPayment(connection, undefined, true)).toEqual({
    payment_terms: { payer: "unverified", extra_charges: "unreadable" },
  });
});
