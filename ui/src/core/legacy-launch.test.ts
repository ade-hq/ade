import { describe, expect, test } from "vitest";
import type { Common_Account } from "../ipc/wire.generated";
import { strings } from "../strings";
import { describeResolution, type AccountResolution } from "./legacy-launch";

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
    [{ overage: "possible" }, words.overageStart],
    [{ overage: "unknown" }, words.overageStart],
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
