// ADE-660: under a line that says the cause in the app's words stand only the codes. The core's own
// message stays where the app has words for the whole code alone, or one reason for several causes.
import { afterEach, describe, expect, test, vi } from "vitest";

async function load() {
  vi.resetModules();
  vi.stubGlobal("localStorage", {
    getItem: (key: string) => (key === "ade.ui.language.v1" ? "en" : null),
    setItem: () => undefined,
    removeItem: () => undefined,
  });
  const [errors, accounts, roles, client] = await Promise.all([
    import("./errors"),
    import("../accounts/errors"),
    import("./CoreRoleForm"),
    import("../ipc/client"),
  ]);
  const detail = (
    code: string,
    details: Record<string, unknown>,
    texts: Texts,
  ) =>
    errors.describeError(
      new client.CoreError({
        code,
        message: "The core's words",
        retryable: false,
        admitted: false,
        details,
      }),
      false,
      texts &&
        { accounts: accounts.accountErrorText, adoption: roles.adoptionText }[
          texts
        ],
    ).detail;
  return { detail };
}

afterEach(() => vi.unstubAllGlobals());

type Texts = "accounts" | "adoption" | undefined;
type Details = Record<string, unknown>;

const route = {
  what: "billing_route",
  reason: "billing_route",
  client: "antigravity",
  min_version: "1.5.32",
};

describe("the line under a refusal", () => {
  test.each<[string, Details, Texts?]>([
    ["not_resumable", { reason: "hooks_disabled", client: "claude_code" }],
    ["not_resumable", { reason: "client_too_old", client: "antigravity" }],
    ["account_unusable", { reason: "signed_out" }],
    ["conflict", { reason: "project_paused" }],
    ["unsupported", { what: "permission_profile_blocked" }],
    ["unsupported", { ...route, routes: ["google_cloud"] }],
    ["unsupported", { what: "managed_dialogue" }],
    ["spawn_failed", { platform_code: "bubblewrap_missing" }],
    ["unavailable", { reason: "sandbox_identity", paths: ["/a/b"] }],
    // A screen's own words, by the state of a conflict or by its reason.
    ["conflict", { state: "in_use" }, "accounts"],
    ["not_resumable", { reason: "adoption_survivors" }, "adoption"],
  ])("%s %o: the codes only", async (code, details, texts) => {
    const { detail } = await load();
    const cause = String(Object.values(details)[0]);
    expect(detail(code, details, texts)).toBe(
      `Response code: ${code} · ${cause}`,
    );
  });

  test.each<[string, Details, Texts, string]>([
    // Words for the whole code, of the app and of a screen.
    ["not_resumable", { reason: "unverified" }, undefined, " · unverified"],
    ["conflict", {}, undefined, ""],
    ["not_resumable", {}, "accounts", ""],
    ["session_busy", {}, "adoption", ""],
    // No words at all.
    ["git_gone", { reason: "later" }, undefined, " · later"],
    // A client and a setting that this app does not know yet.
    [
      "not_resumable",
      { reason: "hooks_disabled", client: "later" },
      undefined,
      " · hooks_disabled",
    ],
    [
      "unsupported",
      { ...route, routes: ["later"] },
      undefined,
      " · billing_route",
    ],
    // One reason for several causes.
    [
      "spawn_failed",
      { platform_code: "sandbox_setup_failed" },
      undefined,
      " · sandbox_setup_failed",
    ],
    [
      "spawn_failed",
      { platform_code: "sandbox_linked_worktree_required" },
      undefined,
      " · sandbox_linked_worktree_required",
    ],
    // The system's own text says more than its code.
    [
      "os_error",
      { platform_code: "io", reason: "No space left on device" },
      undefined,
      " · No space left on device",
    ],
  ])("%s %o keeps the core's message", async (code, details, texts, reason) => {
    const { detail } = await load();
    expect(detail(code, details, texts)).toBe(
      `Response code: ${code} · The core's words${reason}`,
    );
  });
});
