import { expect, test } from "vitest";
import type {
  Common_AccountClient,
  Common_AdapterNote,
  Common_AdapterState,
  Common_AdapterVerification,
  Common_TerminalState,
} from "../ipc/wire.generated";
import {
  HOOK_REPORT_BOUND_MS,
  hookStatus,
  type HookStatusInput,
} from "./hook-status";

const NOW = Date.parse("2026-12-22T15:00:00.000Z");
const since = (secondsAgo: number) =>
  new Date(NOW - secondsAgo * 1000).toISOString();

interface Role {
  client?: Common_AccountClient;
  terminal?: Common_TerminalState;
  state?: Common_AdapterState;
  stateSince?: string;
  verification?: Common_AdapterVerification;
  boundAt?: string | null;
  notes?: Common_AdapterNote[];
  launchNoticeShown?: boolean;
}

/** A running role that has just been launched and has heard nothing. */
function input(role: Role = {}): HookStatusInput {
  const client = role.client ?? "claude_code";
  return {
    terminal: {
      state: role.terminal ?? "running",
      agent: {
        client,
        state: role.state ?? (client === "qwen_code" ? "starting" : "unknown"),
        state_since: role.stateSince ?? since(60),
        session: {
          client,
          id: "session-1",
          bound_by: null,
          verification: role.verification ?? "pending",
          resumable: false,
          bound_at: role.boundAt ?? null,
        },
        notes: role.notes ?? [],
      },
    },
    now: NOW,
    launchNoticeShown: role.launchNoticeShown ?? false,
  };
}

const kind = (role?: Role) => hookStatus(input(role)).kind;

test("a terminal that is not running, or has no agent, shows nothing", () => {
  for (const terminal of ["exited", "lost", "closed", "starting"] as const) {
    expect(hookStatus(input({ terminal }))).toEqual({
      kind: "none",
      place: "none",
    });
  }
  expect(
    hookStatus({
      terminal: { state: "running" },
      now: NOW,
      launchNoticeShown: false,
    }).kind,
  ).toBe("none");
});

test("an exited or lost terminal shows nothing even with hook notes", () => {
  for (const terminal of ["exited", "lost"] as const) {
    for (const note of ["hooks_disabled", "unsupported_version"] as const) {
      expect(kind({ terminal, notes: [note] })).toBe("none");
    }
    expect(kind({ terminal, verification: "verified" })).toBe("none");
    expect(kind({ terminal, stateSince: since(600) })).toBe("none");
  }
});

test("a client this rule does not cover shows nothing", () => {
  expect(kind({ client: "open_code2" })).toBe("none");
});

test("a verified binding is reported, with the time, for the tooltip only", () => {
  const boundAt = "2026-12-22T14:59:40.000Z";
  expect(
    hookStatus(input({ verification: "verified", boundAt, state: "running" })),
  ).toEqual({ kind: "reported", place: "tooltip", reportedAt: boundAt });
  expect(hookStatus(input({ verification: "verified" }))).toEqual({
    kind: "reported",
    place: "tooltip",
  });
});

test("a report for another session is reported_unmatched", () => {
  const result = hookStatus(
    input({ verification: "unverified", notes: ["session_unverified"] }),
  );
  expect(result).toEqual({ kind: "reported_unmatched", place: "problem" });
});

test("hooks off in the settings are off, however long the role has waited", () => {
  for (const client of ["claude_code", "qwen_code"] as const) {
    for (const age of [0, 29, 30, 600]) {
      expect(
        kind({ client, stateSince: since(age), notes: ["hooks_disabled"] }),
      ).toBe("off");
    }
  }
});

test("a client below the hooks version is too_old for every client that checks", () => {
  for (const client of ["claude_code", "qwen_code", "antigravity"] as const) {
    const result = hookStatus(
      input({ client, notes: ["unsupported_version"] }),
    );
    expect(result).toEqual({ kind: "too_old", place: "problem" });
  }
});

test("Codex with untrusted hooks is not_approved", () => {
  const result = hookStatus(
    input({ client: "codex", notes: ["hooks_pending", "session_pending"] }),
  );
  expect(result).toEqual({ kind: "not_approved", place: "problem" });
});

test("Codex that asks about hooks at its start is asks_about_hooks", () => {
  // A kept account has no `hooks_pending`; the open question is the same.
  for (const notes of [
    ["hooks_pending", "session_pending"],
    ["session_pending"],
    ["launch_shape", "hooks_pending"],
  ] as const) {
    expect(
      hookStatus(
        input({
          client: "codex",
          state: "waiting_approval",
          notes: [...notes],
        }),
      ),
    ).toEqual({ kind: "asks_about_hooks", place: "problem" });
  }
  // A confirmed session asks for the approval of an action.
  expect(
    kind({
      client: "codex",
      state: "waiting_approval",
      verification: "verified",
    }),
  ).toBe("reported");
  expect(kind({ client: "claude_code", state: "waiting_approval" })).toBe(
    "waiting",
  );
});

test("Codex whose process ADE does not recognise is not_recognised", () => {
  const result = hookStatus(
    input({ client: "codex", notes: ["launch_shape", "hooks_pending"] }),
  );
  expect(result).toEqual({ kind: "not_recognised", place: "problem" });
});

test("a verified Codex session with untrusted hooks is still not_approved", () => {
  expect(
    kind({
      client: "codex",
      verification: "verified",
      notes: ["hooks_pending"],
    }),
  ).toBe("not_approved");
});

test("Codex and Antigravity CLI wait for the first message and show nothing", () => {
  for (const client of ["codex", "antigravity"] as const) {
    for (const age of [0, 29, 30, 3600]) {
      expect(
        hookStatus(
          input({
            client,
            stateSince: since(age),
            notes: client === "codex" ? ["session_pending"] : ["hooks_pending"],
          }),
        ),
      ).toEqual({ kind: "waits_first_message", place: "none" });
    }
  }
});

test("Claude Code and Qwen Code at 29 s are waiting and show nothing", () => {
  for (const client of ["claude_code", "qwen_code"] as const) {
    expect(
      hookStatus(
        input({
          client,
          stateSince: since(29),
          notes: ["hooks_pending", "session_pending"],
        }),
      ),
    ).toEqual({ kind: "waiting", place: "none" });
  }
});

test("Claude Code and Qwen Code at 30 s are silent, a problem line", () => {
  for (const client of ["claude_code", "qwen_code"] as const) {
    expect(
      hookStatus(
        input({
          client,
          stateSince: since(30),
          notes: ["hooks_pending", "session_pending"],
        }),
      ),
    ).toEqual({ kind: "silent", place: "problem" });
  }
});

test("the bound is 30 seconds and is the one constant the function reads", () => {
  expect(HOOK_REPORT_BOUND_MS).toBe(30_000);
  const edge = (ms: number) =>
    kind({
      stateSince: new Date(NOW - ms).toISOString(),
      notes: ["hooks_pending"],
    });
  expect(edge(HOOK_REPORT_BOUND_MS - 1)).toBe("waiting");
  expect(edge(HOOK_REPORT_BOUND_MS)).toBe("silent");
});

test("a silent role gives no line while Launch not confirmed is shown", () => {
  for (const client of ["claude_code", "qwen_code"] as const) {
    expect(
      hookStatus(
        input({
          client,
          stateSince: since(45),
          notes: ["hooks_pending"],
          launchNoticeShown: true,
        }),
      ),
    ).toEqual({ kind: "silent", place: "none" });
  }
});

test("the launch notice hides only silent, not the other problems", () => {
  const off = input({ notes: ["hooks_disabled"], launchNoticeShown: true });
  const tooOld = input({
    notes: ["unsupported_version"],
    launchNoticeShown: true,
  });
  expect(hookStatus(off).place).toBe("problem");
  expect(hookStatus(tooOld).place).toBe("problem");
});

test("a state that a report already moved is not silence", () => {
  expect(
    kind({
      state: "running",
      stateSince: since(120),
      notes: ["hooks_pending"],
    }),
  ).toBe("waiting");
});

test("an unreadable state_since claims nothing", () => {
  expect(kind({ stateSince: "not a time", notes: ["hooks_pending"] })).toBe(
    "waiting",
  );
});

test("a state_since after now (clock skew) is waiting", () => {
  expect(kind({ stateSince: since(-5), notes: ["hooks_pending"] })).toBe(
    "waiting",
  );
});

test("a role carrying both unsupported_version and hooks_disabled is too_old", () => {
  for (const client of ["claude_code", "qwen_code"] as const) {
    expect(
      hookStatus(
        input({ client, notes: ["hooks_disabled", "unsupported_version"] }),
      ),
    ).toEqual({ kind: "too_old", place: "problem" });
    expect(
      hookStatus(
        input({ client, notes: ["unsupported_version", "hooks_disabled"] }),
      ),
    ).toEqual({ kind: "too_old", place: "problem" });
  }
});

test("a verified Codex role without problem notes is reported, tooltip only", () => {
  const boundAt = "2026-12-22T14:59:40.000Z";
  expect(
    hookStatus(input({ client: "codex", verification: "verified", boundAt })),
  ).toEqual({ kind: "reported", place: "tooltip", reportedAt: boundAt });
  expect(
    hookStatus(input({ client: "codex", verification: "verified" })),
  ).toEqual({ kind: "reported", place: "tooltip" });
});

test("only the seven problem kinds may reach the header line and the roster chip", () => {
  // Rows in the order of the table in adapters.md 6.1.
  const cases: Array<[Role, string, string]> = [
    [{ terminal: "exited" }, "none", "none"],
    [{ notes: ["unsupported_version"] }, "too_old", "problem"],
    [{ notes: ["hooks_disabled"] }, "off", "problem"],
    [
      { client: "codex", notes: ["launch_shape", "hooks_pending"] },
      "not_recognised",
      "problem",
    ],
    [
      { client: "codex", state: "waiting_approval" },
      "asks_about_hooks",
      "problem",
    ],
    [{ client: "codex", notes: ["hooks_pending"] }, "not_approved", "problem"],
    [
      { verification: "unverified", notes: ["session_unverified"] },
      "reported_unmatched",
      "problem",
    ],
    [{ verification: "verified" }, "reported", "tooltip"],
    [{ client: "codex" }, "waits_first_message", "none"],
    [{ stateSince: since(1) }, "waiting", "none"],
    [{ notes: ["hooks_pending"] }, "silent", "problem"],
  ];
  for (const [role, expectedKind, place] of cases) {
    expect(hookStatus(input(role))).toMatchObject({
      kind: expectedKind,
      place,
    });
  }
});
