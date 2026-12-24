// English sentences that the browser cases check in Russian only: what those cases do needs one
// language, and words need no browser. Each test names the browser file it completes.
import { flush } from "solid-js";
import { beforeAll, expect, test } from "vitest";
import type {
  Common_RestartObstacle,
  Common_Terminal,
  Common_Waits,
} from "../ipc/wire.generated";
import { catalogs, setLanguage } from "../strings";
import { restartObstacle, waitTitle } from "../waiting/agent-wait";

beforeAll(() => {
  setLanguage("en");
  flush();
});

const { en } = catalogs;

const wait = (reason: Common_Waits["reason"]): Common_Waits => ({
  id: "wait",
  reason,
  since: "2026-12-24T09:00:00.000Z",
});

/** The words of a row in «Overview» about a tab that waits with this. */
const title = (reason: Common_Waits["reason"]) =>
  waitTitle({ title: "Developer" } as Common_Terminal, wait(reason));

test("limit-reset: the state of a role at its limit", () => {
  expect(en.terminal.role.limitWasReset).toBe("Limit reset");
  expect(en.terminal.role.state.at_limit).toBe("Limit reached");
  expect(en.control.role.unverified).toBe("Launch not confirmed");
});

test("self-restart: each reason why adehq did not restart a role", () => {
  const reasons: Record<Common_RestartObstacle, string> = {
    off: "restart after a limit reset is off in the role's settings",
    other_authority: "adehq is not the one who brings this role back",
    unsupported: "this client cannot be restarted with a message",
    unverified: "the session is not confirmed",
    metered: "the account can spend past its plan",
    account_held: "the account is on hold",
    home: "the account's folder is not usable",
    already_restarted: "it was already restarted after this reset",
    typed: "someone typed in the terminal after the agent stopped",
    unsent: "the terminal may hold unsent text or a queued message",
    background: "the agent's background command is still running",
    background_unknown: "it is not known whether background commands are left",
    limit_again: "the account's limit is used up again",
    no_reading: "there is no fresh limit reading",
    gate: "the account's ceiling or the project's share is reached",
    paused: "the project is paused",
    refused: "a start is not allowed right now",
  };
  for (const [obstacle, reason] of Object.entries(reasons))
    expect(
      restartObstacle({
        ...wait("limit_reset"),
        obstacle: obstacle as Common_RestartObstacle,
      }),
    ).toBe(reason);
  // Without an obstacle none is made up.
  expect(restartObstacle(wait("limit_reset"))).toBeUndefined();
});

test("account-hooks: the row of a role whose client asks about the hooks", () => {
  expect(title("hooks_question")).toBe(
    "Developer: Codex asks about adehq's hooks",
  );
});

test("agent-requests: a row says whether the agent asks or needs a permission", () => {
  expect(title("question")).toBe("Developer: waiting for your answer");
  expect(title("permission")).toBe("Developer: your permission is needed");
});

test("opencode-start: the client that a role has now", () => {
  expect(en.handover.now).toBe("now");
});

test("paused-project: a project where nothing runs", () => {
  expect(en.shell.badge.idle).toBe("Idle");
});

test("role-tab: why a start waits, and why a move went back", () => {
  expect(en.terminal.role.missing).toBe("The session file is unavailable.");
  expect(en.terminal.role.moveBillingReturned).toBe(
    "The move was cancelled: subscription billing was no longer verified right before the start. The agent is back on the previous account.",
  );
});

test("answer-language, role-permission: the check of a pack", () => {
  expect(en.handover.confirm.review).toBe("Check and start");
  expect(en.handover.confirm.title("Codex")).toBe("Files for Codex");
});
