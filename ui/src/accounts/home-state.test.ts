// A folder no start and no reading can use (ADE-667, accounts.md 1.3): the
// pages name it instead of the last sign-in, and nothing asks for its limits.
import { describe, expect, test } from "vitest";
import type { Common_Account } from "../ipc/wire.generated";
import { readBar, readsOnOpen } from "../usage/refresh";
import type { LimitsAccount } from "../usage/usage-source";
import { refusedHome } from "./home-state";

const home = (fields: Partial<Common_Account["home"]>) =>
  refusedHome({
    home: {
      path: "/fixture/.claude",
      canonical_path: "/fixture/.claude",
      location: "client_default",
      origin: "adopted",
      state: "ok",
      ...fields,
    },
  });

describe("why a folder is refused", () => {
  test("a usable one is not, also from a core that knows no replaced folder", () => {
    expect(home({})).toBeNull();
    expect(home({ changed: false })).toBeNull();
  });

  test("a replaced, a missing and a wrong one are told apart", () => {
    expect(home({ changed: true })).toBe("changed");
    expect(home({ state: "missing" })).toBe("missing");
    expect(home({ state: "not_a_directory" })).toBe("not_a_directory");
  });
});

describe("the limits of an account whose folder is refused", () => {
  const read_at = "2026-12-12T05:00:00.000Z";
  const account = (
    client: LimitsAccount["client"],
    refused?: LimitsAccount["home"],
  ): LimitsAccount => ({
    account_id: "one",
    client,
    label: "one",
    kind: "subscription",
    is_default: false,
    sign_in: "signed_in",
    reading: { state: "empty", source: "codex_app_server", read_at },
    projects: [],
    ...(refused && { home: refused }),
  });

  test("are not asked for, and the refresh button names the folder", () => {
    for (const refused of ["changed", "missing", "not_a_directory"] as const)
      for (const client of ["codex", "qwen_code"] as const) {
        expect(readsOnOpen(account(client, refused))).toBe(false);
        expect(readBar(account(client, refused))).toBe("home");
      }
    expect(readsOnOpen(account("codex"))).toBe(true);
    expect(readBar(account("codex"))).toBeNull();
  });
});
