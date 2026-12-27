import { describe, expect, test } from "vitest";
import { flush } from "solid-js";
import { CoreError } from "../ipc/client";
import type { Common_Account } from "../ipc/wire.generated";
import { strings } from "../strings";
import {
  createResolutionRetry,
  describeResolution,
  type AccountResolution,
  type ShownResolution,
} from "./legacy-launch";

const words = strings.core.launchAccount;
const account: Common_Account = {
  id: "account",
  label: "Project account",
  client: "codex",
  kind: "subscription",
  overage: "none",
  home: {
    path: "/accounts/project",
    canonical_path: "/accounts/project",
    location: "ade",
    origin: "created",
    state: "ok",
  },
  is_default: false,
  sign_in: {
    state: "signed_in",
    source: "vendor_status",
    method: "chatgpt",
    checked_at: null,
    identity: null,
    plan: null,
    expires_at: null,
  },
  limits: null,
  projection: "none",
  created_at: "2026-01-01T00:00:00Z",
  updated_at: "2026-01-01T00:00:00Z",
};
const resolution = (
  resolved_by: AccountResolution["binding"]["resolved_by"],
  fields: Partial<Common_Account> = {},
): AccountResolution => ({
  account: { ...account, ...fields },
  binding: { client: account.client, account_id: account.id, resolved_by },
});

test("ADE-913 refreshing a second role keeps the first role's refusal and account", async () => {
  const first = resolution("client_default", { label: "First account" });
  const newAccount = resolution("client_default", {
    id: "new-account",
    label: "New account",
  });
  newAccount.binding.account_id = newAccount.account.id;
  const conflict = () =>
    new CoreError({
      code: "conflict",
      message: "account changed",
      retryable: false,
      admitted: false,
      details: { reason: "account_changed", account_id: newAccount.account.id },
    });
  const previous = (role_id: string): ShownResolution => ({
    request: { role_id, client: first.account.client },
    session: "new",
    resolution: first,
  });
  const accounts = { resolve: async () => newAccount };
  const { refresh, retry } = createResolutionRetry(() => accounts);
  const firstError = conflict();
  const secondError = conflict();
  refresh(firstError, previous("first-role"));
  refresh(secondError, previous("second-role"));
  flush();
  expect(retry(firstError)?.previous.request.role_id).toBe("first-role");
  expect(retry(secondError)?.previous.request.role_id).toBe("second-role");
  await Promise.resolve();
  flush();
  expect(retry(firstError)?.next).toEqual(newAccount);
  expect(retry(secondError)?.next).toEqual(newAccount);
});

describe("ADE-913 a launch outside the plan describes the resolved binding", () => {
  test.each([
    ["role", words.roleAccount],
    ["project", words.projectAccount],
    ["client_default", words.defaultAccount],
  ] as const)(
    "names the %s source for new and resumed sessions",
    (source, label) => {
      expect(describeResolution(resolution(source), "new")?.line).toBe(
        words.startsOn(account.label, label),
      );
      expect(describeResolution(resolution(source), "resume")?.line).toBe(
        words.continuesOn(account.label, label),
      );
    },
  );

  test("uses the shared chosen-account and paid words for an explicit key", () => {
    expect(
      describeResolution(resolution("explicit", { kind: "api_key" }), "new"),
    ).toEqual({
      line: words.newChosen(account.label),
      cost: words.paidStart,
    });
  });

  test.each([
    [{ kind: "prepaid" }, words.paidStart],
    [{ overage: "possible" }, words.overagePossible(account.label)],
    [{ overage: "unknown" }, words.overageUnknown(account.label)],
    [
      { sign_in: { ...account.sign_in, state: "unknown", method: null } },
      words.maybePaidStart,
    ],
    [{}, undefined],
  ] satisfies [Partial<Common_Account>, string | undefined][])(
    "names the cost of the account the core returned (%j)",
    (fields, cost) => {
      expect(
        describeResolution(resolution("project", fields), "new")?.cost,
      ).toBe(cost);
    },
  );
});
