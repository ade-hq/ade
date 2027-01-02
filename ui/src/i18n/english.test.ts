// English sentences that the browser cases check in Russian only: what those cases do needs one
// language, and words need no browser. Each test names the browser file it completes.
import { flush } from "solid-js";
import { beforeAll, expect, test } from "vitest";
import type {
  Common_RestartObstacle,
  Common_Terminal,
  Common_Waits,
} from "../ipc/wire.generated";
import { changesText } from "../overview/task-changes-text";
import { folderText } from "../overview/folder-changes-text";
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
    unsupported: "the agent program cannot be restarted with a message",
    unverified: "the session is not confirmed",
    metered: "work on this account can cost money",
    extra_charges_unchecked: "could not check whether there are extra charges",
    account_held: "the account is on hold",
    home: "the account's folder is not usable",
    already_restarted: "it was already restarted after this reset",
    limit_refused_again:
      "the limit refused again although the account shows room",
    typed: "someone typed in the terminal after the agent stopped",
    unsent: "the terminal may hold unsent text or a queued message",
    background: "the agent's background command is still running",
    background_unknown: "it is not known whether background commands are left",
    limit_again: "the account's limit is used up again",
    no_reading: "there is no fresh limit reading",
    sign_in_unanswered:
      "the agent program did not say who is signed in to the account",
    gate: "the account's ceiling or the project's limit is reached",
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

test("folder-changes: what kept a folder from being read", () => {
  const { issues } = folderText();
  expect(issues).toMatchObject({
    queueBusy:
      "Git is busy with other work in this project. Refresh in a minute.",
    slow: "The folder could not be read in 10 seconds: it is very large or the disk is busy. Try again.",
    tooMany: "Other changes are being read. Refresh in a few seconds.",
    gone: "The folder is no longer there.",
    creating: "The folder is still being created.",
    removing: "The folder is being removed.",
    failedFolder:
      "The folder was not fully created or removed. See the “Worktree” tab.",
    older: "adehq on the computer cannot show unsaved changes yet. Update it.",
  });
  expect(changesText().readError).toBe(
    "Could not read changes. Refresh to try again.",
  );
});

test("folder-changes: a new folder that is too large to count", () => {
  expect(folderText().noCommit).toBe("no commits yet");
  expect(folderText().folder(null)).toBe(
    "New folder with a very large number of files. The list is not shown.",
  );
  expect(folderText().cutList(1, null)).toBe(
    "Files shown: 1. There are more, and the exact number is unknown.",
  );
});

test("folder-commits: the commits took too long to read", () => {
  expect(folderText().commits.slow).toBe(
    "The commits could not be read in 10 seconds. Try again.",
  );
});

test("new-roles-permission: what applying the setting changes", () => {
  const { newRoles } = en.rolePermission;
  expect(newRoles.count(3, "As the agent has it")).toBe(
    "Permissions will change to “As the agent has it” for 3 roles.",
  );
  expect(newRoles.count(3, "Full access")).toBe(
    "Permissions will change to “Full access” for 3 roles.",
  );
  expect(newRoles.changed(3)).toBe("Permissions changed for 3 roles.");
  expect(en.core.errors.conflict).toBe("The state changed. Try again.");
});

test("palette: a project's Run and its editor", () => {
  expect(en.actions.reasons.checkingRun).toBe(
    "Checking which command Run is bound to.",
  );
  expect(en.actions.labels.projectRunStop("Build")).toBe("Stop: Build");
  expect(en.editor.choose).toBe("Choose an editor");
  expect(en.actions.reasons.computerOnly).toBe("Opens only on the computer.");
  // The word that finds «Open in IDE», which does not have it.
  expect(en.actions.keywords.editor).toContain("editor");
});

test("past-sessions: a session that stays on its account", () => {
  expect(en.terminal.past.only("Home")).toBe(
    "This session can continue only on Home, where its history is.",
  );
});

test("setup-checks: an empty scan where a project can be created", () => {
  expect(en.core.firstRun.noneWizard("/projects")).toBe(
    "No Git repositories found in /projects. Create a project or enter a folder with New project.",
  );
});
