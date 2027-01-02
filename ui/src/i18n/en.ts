import { appName } from "./app-name";
import type { ProjectState, WorktreeState } from "../data/projects-source";
import type {
  AgentRole,
  AgentState,
  RoleArea,
  StandingReason,
  CheckRefusal,
  TaskCheckStatus,
  ClientId,
  CloseField,
  Delivery,
  FindingAction,
  FindingSeverity,
  HandoffKind,
  Independence,
  Maker,
  MergeItemName,
  MergeMethod,
  MergePolicy,
  MergeStatus,
  MessageKind,
  ReplaceCause,
  ReviewVerdict,
  Task,
  TaskOutcome,
  TaskStatus,
  TaskStep,
} from "../team/team-source";
import type {
  Common_AccountClient,
  Common_AdapterHandoverInstructionFile,
  Common_AdapterHandoverNoteReason,
  Common_AdapterHandoverPart,
  Common_AdapterHandoverPhase,
  Common_AdapterHandoverResumeReason,
  Common_AdapterHandoverTaskSource,
  Common_AdapterHandoverUnavailable,
  Common_AdapterHandoverWorktreeDetail,
  Common_AccountLimitSource,
  Common_UsageLimitsAccount,
  Common_UsageNoneWhy,
  Common_ControlApprovalReason,
  Common_PaidElsewhere,
  Common_ControlSet,
  Common_StrictnessStep,
  Common_OwnSkillsVersion,
  Common_RestartObstacle,
} from "../ipc/wire.generated";
import type { CiStatus, WaitingKind } from "../overview/overview-source";
import type { Dimension, Period, ResourcePart } from "../usage/address";
import type { UsageProblem } from "../usage/usage-source";

import { createFormatters } from "./formatters";
import { createQuotaText, quotaRemaining } from "./quota";
import { introductions } from "./introductions/en";
import type { RestoreCounts } from "../core/RestoreSummary";

const locale = "en-US";
const withArticle = (name: string) =>
  `${/^[aeiou]/i.test(name) ? "an" : "a"} ${name}`;
const utcMonth = new Intl.DateTimeFormat(locale, {
  month: "long",
  year: "numeric",
  timeZone: "UTC",
});
const localHour = new Intl.DateTimeFormat(locale, {
  month: "short",
  day: "numeric",
  hour: "2-digit",
  minute: "2-digit",
  hourCycle: "h23",
});
const averageLoad = new Intl.NumberFormat(locale, {
  minimumFractionDigits: 2,
  maximumFractionDigits: 2,
});
const longDay = new Intl.DateTimeFormat(locale, {
  day: "numeric",
  month: "long",
  year: "numeric",
});
const {
  numbers,
  compact,
  gigabytes,
  gibibytes,
  dollars,
  percentOf,
  money,
  moneyShort,
  portion,
  calendarDay,
  calendarMinute,
  isToday,
  clock,
  moment,
  datedMoment,
  longDate,
  wholeDay,
  ago,
  when,
  counted,
  capitalized,
} = createFormatters(locale, "just now");

/** "at 14:00" today, "Dec 12, 14:00" on another day. */
const at = (iso: string) => (isToday(iso) ? `at ${moment(iso)}` : moment(iso));
const quota = createQuotaText(percentOf, {
  left: (amount) => `${amount} left`,
  used: (amount) => `${amount} used`,
  lessThan: (amount) => `less than ${amount}`,
  reached: "Limit reached",
});
const projectUsed = (
  value: number,
  cap: number | null,
  period: string | null,
  outside = true,
) => {
  if (cap === null || cap === 0) return null;
  const week = period?.match(/^week(?:, (.+)| \((.+)\))?$/i);
  const group = week?.[1] ?? week?.[2];
  const label = period?.replace(/^5 hours(?=$|[ ,(])/i, "5h");
  const detail = week ? group : label;
  const scope = detail ? ` (${detail})` : "";
  const used = `${percentOf(value)} of the ${week ? "week" : "limit"}${scope} is taken out of the ${percentOf(cap)} set for this project.`;
  return outside ? `${used} Work outside adehq counts too.` : used;
};
const accountQuotaLeft = (remaining: number, period: string) =>
  remaining > 0
    ? `Account has ${quota.left(remaining)} (${period})`
    : `Account limit reached (${period})`;
const weeklyQuotaLeft = (remaining: number, period = "weekly quota") => {
  const amount = quota.amount(remaining);
  return amount === null ? "Limit reached" : `${amount} of ${period} left`;
};

const roleQuotaUsage = (fiveHour: number, week: number) => {
  const short = quota.amount(quotaRemaining(fiveHour));
  const weekly = quota.amount(quotaRemaining(week));
  if (short !== null && weekly !== null)
    return `Left: 5h ${short}, week ${weekly}`;
  return `5h: ${quota.left(quotaRemaining(fiveHour))} · week: ${quota.left(quotaRemaining(week))}`;
};

/** The same of a `moment` that is ready. */
const atReady = (time: string) =>
  /^\d{2}:\d{2}$/.test(time) ? `at ${time}` : time;

const accountLimitReset = (iso: string, now: number) => {
  const time = moment(iso, new Date(now)).replace(
    /,? (\d{2}:\d{2})$/,
    " at $1",
  );
  return `resets ${atReady(time).replace(/at (?=\d{2}:\d{2}$)/, "at\u00a0")}`;
};

/** Behind the reason of a blocked move, or alone where that stands above. */
/** A role's state, in its row and in the count of a folded branch (ADE-933). */
const roleState = { running: "Running", idle: "Idle", ended: "Stopped" };
const noMoveTarget = "No eligible account for an automatic move.";

/** When a start is worth another try, where that is known. */
const again = (until?: string) => (until ? ` Try again ${at(until)}.` : "");

const skillsAndRules = (skills: number, rules: number) =>
  `${counted(skills, { one: "skill", few: "skills", many: "skills", other: "skills" })}, ${counted(rules, { one: "rule", few: "rules", many: "rules", other: "rules" })}`;

/** “A”, “B” and “C”; of four and more the first three. */
const namedAccounts = (accounts: readonly string[]) => {
  const quoted = accounts.map((name) => `“${name}”`);
  if (quoted.length > 3)
    return `${quoted.slice(0, 3).join(", ")} and ${numbers.format(quoted.length - 3)} more`;
  return [quoted.slice(0, -1).join(", "), ...quoted.slice(-1)]
    .filter(Boolean)
    .join(" and ");
};

/** Names in the order in which they are used. */
const orderedAccounts = (accounts: readonly string[]) =>
  accounts.length > 3
    ? namedAccounts(accounts)
    : accounts.map((name) => `“${name}”`).join(", ");

/** Up to three names, then how many more. */
const firstNames = (names: readonly string[]) =>
  names.length > 3
    ? `${names.slice(0, 3).join(", ")} and ${numbers.format(names.length - 3)} more`
    : names.join(", ");

/** ADE-946: only the person starts an agent on an account that can charge extra. */
const leftToPerson = (accounts: readonly string[]) =>
  `Extra charges are possible on ${namedAccounts(accounts)}, so adehq does not choose ${accounts.length === 1 ? "it" : "them"} by itself`;

/** ADE-946: the client of the account is signed in with a token. */
const onToken = (accounts: readonly string[]) =>
  accounts.length === 1
    ? `The account ${namedAccounts(accounts)} is connected by a token, and adehq cannot tell whose subscription it is`
    : `The accounts ${namedAccounts(accounts)} are connected by a token, and adehq cannot tell whose subscriptions they are`;
/** ADE-946: a program that never shows who pays. One account of it can be connected. */
const antigravityProof = {
  missing: "Could not confirm the Antigravity subscription.",
  checkSignIn: "Open Antigravity and check the sign-in.",
  retry: "adehq will try again by itself.",
};
const unseenPayer = (program: string) =>
  program === "Antigravity"
    ? antigravityProof.missing
    : `adehq does not pick the ${program} account by itself: the program does not show who pays for the work.`;
/** So only the person starts an agent there. */
const leftByToken = (accounts: readonly string[]) =>
  `${onToken(accounts)}, so it does not choose ${accounts.length === 1 ? "it" : "them"} on its own`;

/** ADE-519: when a start is possible after a slowdown near a limit. */
const startable = (until?: string) =>
  until ? ` You can start it after ${moment(until)}.` : "";

/** The role's earlier agent works on. `replacing`: a replacement was refused, not a restart. */
const worksOn = (replacing?: boolean) =>
  `The agent was not ${replacing ? "replaced" : "restarted"} and goes on as before`;

/** ADE-631: how a line about a refused start or restart begins. */
const refusedStart = (running: boolean, replacing?: boolean) =>
  running ? worksOn(replacing) : "The agent did not start";

/** A person's own version: when they confirmed it, and what it holds. */
const ownVersion = (version: Common_OwnSkillsVersion) => {
  const day = new Date(version.approved_at);
  return `${longDay.format(day)} at ${clock.format(day)}: ${skillsAndRules(version.skills, version.rules)}`;
};

/** The phases the core records for worktree operations (core-ipc.md 4.4.4, 4.4.5). */
const phaseNames: Partial<Record<string, string>> = {
  prepared: "Preparing",
  adding: "Git is creating the folder",
  verified: "Checking the result",
  checked: "Checks passed",
  removing_tree: "Git is removing the folder",
  tree_removed: "Folder removed",
  deleting_branch: "Deleting the branch",
};

/** ADE-545: commits of a finished task's folder that main does not have here. */
const notInMain = (mergeRecorded: boolean): string =>
  mergeRecorded
    ? "The merge is not visible on this computer yet. Update the project's main branch."
    : "These changes are not in the main branch on this computer yet. If they are already merged, update it.";

const paidWork = {
  title: "Paid work after the limit",
  explanation:
    "When the subscription limit runs out, the agent can keep working for an extra charge if the account has enabled it.",
  revokeHint:
    "You can turn it off in project settings under “Paid work after the limit”.",
  none: "Extra charges after the limit are off",
  possible: "Extra charges are possible after the limit",
  unknown: "adehq does not know whether extra charges are enabled",
  accountSettings: "Account settings",
};

/** “A”, “B”, and “C” */
const quoted = (names: readonly string[]): string =>
  new Intl.ListFormat("en").format(names.map((name) => `“${name}”`));

const subscriptionUnconfirmed =
  "Could not confirm that this work is paid by the subscription.";

/** The payer explanation when a file or variable can be named. */
function payerDetails({ kind, path, variable }: Common_PaidElsewhere) {
  const so = "adehq does not know who pays for the work";
  const place = path
    ? `The settings file ${path}`
    : variable && `The computer's environment (${variable})`;
  if (!place) return;
  if (kind === "unreadable") return `${place} cannot be read, so ${so}`;
  const other =
    kind === "address"
      ? "names another service address"
      : "sets another way to pay";
  return `${place} ${other}, so ${so}`;
}

export const en = {
  desktopPickers: {
    chooseFolder: "Choose…",
    chooseProgram: "Choose application…",
    projectsFolder: "Projects folder",
    projectFolder: "Project folder",
  },
  startAtLoginOtherBuild:
    "The core is from a different build. Click “Restart core” at the top of the window.",
  locale,
  appName,
  documentTitle: (project: string | null) =>
    project ? `${project} | adehq` : "Projects | adehq",
  skipToPage: "Skip to the project",
  skipToList: "Skip to the project list",
  number: (value: number) => numbers.format(value),
  percentOf,
  quota: {
    ...quota,
    projectUsed,
    overflowUsed: (value: number, cap: number, period: string) =>
      `Overflow account (${period.toLowerCase()}): ${quota.used(value)} against a ${percentOf(cap)} maximum`,
    ceiling: (limit: number) => `${percentOf(limit)} ceiling`,
  },
  money,
  moneyShort,
  portion,
  calendarDay,
  editor: {
    choose: "Choose an editor",
    unset: "No editor selected",
    unavailable: "Editor unavailable",
    detecting: "Looking for editors…",
    system: (app: string) => `System default (${app})`,
    other: "Other",
    command: "Command",
    commandHint:
      "Use an executable name or absolute path. Double-quote paths and arguments that contain spaces.",
    save: "Save",
    detectFailed: "Could not find installed editors.",
    saveFailed: "Could not save the editor.",
    openFailed: "Could not open the folder. Check Settings → General → Editor.",
    folder: "Folder",
    projectFolder: "Project folder",
  },
  windowClose: {
    stopWithoutReturn: "Stop without restoring agents",
    title: "When closing the window",
    choices: {
      keep: "Keep agents running",
      stop: "Stop all agents",
      ask: "Ask every time",
    },
    phone: {
      keep: "The phone stays connected.",
      stop: `The phone reconnects when you open ${appName} on the computer.`,
      ask: "The phone stays connected if you keep the agents running.",
    },
    remember: "Remember my choice",
    cancelClose: "Cancel window close",
    saveFailed: "Could not save the choice.",
    stopping: (count: number) =>
      count === 1
        ? "Stopping 1 agent…"
        : `Stopping ${numbers.format(count)} agents…`,
    couldNotStop: "These agents were not stopped.",
    unsentText: "Possibly unsent text in the terminal",
    interruptSent: "Turn interrupt sent",
    stopFailed: "Could not stop the core.",
    restoring: "Restoring the agents that stopped…",
    leaveWorking: "Leave running",
    attention: "Waiting for you",
    notifications: "Notifications",
    summary: `Agents after reopening ${appName}`,
    summaryCount: ({
      continued,
      interrupted,
      waiting_limit,
      started_new,
      skipped,
      limit_unknown = 0,
    }: RestoreCounts) => {
      const total = continued + interrupted + waiting_limit + started_new;
      const parts = [
        continued && `${numbers.format(continued)} resumed`,
        interrupted && `${numbers.format(interrupted)} interrupted`,
        waiting_limit &&
          `${numbers.format(waiting_limit)} waiting for a limit reset`,
        started_new && `${numbers.format(started_new)} started anew`,
        skipped && `${numbers.format(skipped)} skipped`,
        limit_unknown &&
          `${numbers.format(limit_unknown)} not started: limit unknown`,
      ].filter(Boolean);
      return `Restored ${numbers.format(total)} ${total === 1 ? "agent" : "agents"}${parts.length ? `: ${parts.join(", ")}` : ""}`;
    },
    continued: "Session resumed",
    interrupted: "Stopped mid-turn. Continue when you’re ready.",
    resetUnknown:
      "The account has reached its limit. The reset time is unknown.",
    waiting: (
      account: string | null,
      reset: string | null,
      personStarts = false,
    ) =>
      [
        account,
        reset
          ? `Limit resets ${atReady(reset)}`
          : "Waiting for the limit to reset",
      ]
        .filter(Boolean)
        .join(" · ") + (personStarts ? ". After the reset, press Start" : ""),
    limitUnknown: (account: string | null, personStarts = true) =>
      `Could not check the limit${account ? ` (${account})` : ""}${personStarts ? ". Press Start to try again" : ""}`,
    nextCheck: (at: string) => `adehq will check the limit again at ${at}`,
    startedNew: (client: string) =>
      `Started a new session: ${appName} cannot resume sessions with this version of ${client}`,
    removed: "Role or project removed",
    unavailable: "Could not restore the session",
    dismissSummary: "Dismiss summary",
    dismissDialog: "Close",
    closeAnyway: "Close anyway",
    agentsRunning: "Could not stop the agents. They are still working.",
    closeLeavingAgents: "Close without stopping the agents",
    keepOpen: "Keep the window open",
  },
  personStop: {
    waiting: (task: string) => `Stopped by you. Work is waiting: ${task}`,
    group: (roles: readonly string[]) =>
      roles.length === 1
        ? `You stopped: ${roles[0]}. Work is waiting for it.`
        : `You stopped: ${roles.join(", ")}. Work is waiting for them.`,
    question:
      "Stop all agents of this project? Anyone working now will be interrupted.",
    yes: "Yes, stop all",
    startAll: "Start all",
    stopAll: "Stop all",
    failed: "Some agents could not complete the request.",
  },

  demo: {
    real: "My projects",
    label: "Demo data",
    datasets: {
      demo: "Demo",
      worst: "Worst case",
      one: "One project",
      empty: "Empty",
    },
  },

  /** The desktop window's real source: the core's connection, actions and errors. */
  answerLanguage: {
    label: "Language used with you",
    inInterface: {
      en: "English, as in the interface",
      ru: "Russian, as in the interface",
    },
    names: { ru: "Russian", en: "English" },
    nextStart: "Applies on next start",
    notApplied: (program: string) =>
      `This launch did not set the reply language. The agent uses the language set in ${program}.`,
    willBe: (language: string) => `Language used with you: ${language}`,
  },
  documentLanguage: {
    inherit: (language: string) => `As for all projects (${language})`,
    delivery: {
      not_sent:
        "Not passed on. Tell the agent yourself which language to use for documents",
    },
  },
  rolePermission: {
    fullNoteGeneric:
      "The agent program will run commands and edit files without asking. With the worktree sandbox off, it can access every file you can access on this computer.",
    label: "Access to this computer",
    asClient: "As the agent has it",
    full: "Full access",
    nextStart: "Applies on next start",
    clientDoesNotAsk: (program: string) =>
      `${program} is configured to act without asking for permission.`,
    clientReviews: (program: string) =>
      `${program} decides when to ask for permission. Its model reviews the actions.`,
    clientUnknown: (program: string) =>
      `adehq does not yet know whether ${program} will ask for permission.`,
    fullNote: (program: string) =>
      `${program} will run commands and edit files without asking. With the worktree sandbox off, it can access every file you can access on this computer.`,
    codexNote:
      "Full access also removes Codex's own sandbox: commands run with no sandbox and no approvals.",
    qwenTrust: "Qwen Code will ask for permission until it trusts this folder.",
    blocked:
      "Claude Code settings on this computer forbid the no-prompt mode. Change them or choose “As the agent has it”.",
    launcher:
      "Full access does not work with this Codex installation: its codex.cmd file has no npm package beside it. Install Codex with npm or choose “As the agent has it”.",
    resumeUnread:
      "adehq could not read the permissions in Codex's settings, so the session was not resumed: it may still have the earlier ones. Try again or start a new session.",
    willBe: (permission: string) => `Permissions: ${permission}`,
    /** The header chip of a role that asks while new roles have full access. */
    chipAsClient: "Permissions as the agent has them",
    newRoles: {
      apply: "Apply to existing roles",
      count: (roles: number, permission: string) =>
        `Permissions will change to “${permission}” for ${counted(roles, { one: "role", few: "roles", many: "roles", other: "roles" })}.`,
      nextStart: "Takes effect from each role's next start.",
      confirm: "Apply",
      notNow: "Not now",
      changed: (roles: number) =>
        `Permissions changed for ${counted(roles, { one: "role", few: "roles", many: "roles", other: "roles" })}.`,
      none: "There are no roles to change.",
    },
  },
  worktreeSandbox: {
    label: "Worktree sandbox",
    off: "Off",
    worktree: "On",
    mark: "Sandboxed",
    unavailable: "Worktree sandboxing requires a newer core.",
    platform: "Worktree sandboxing is unavailable on this platform.",
    linux: "The worktree sandbox launcher is not available on Linux yet.",
    windows: "Worktree sandboxing is not available on Windows yet.",
    macos: "Worktree sandboxing is not available on macOS yet.",
    linked:
      "The sandbox works only in a separate worktree. Choose one in Agent working directory.",
    sessionCheckout:
      "This session has no ready linked worktree. Choose Off to continue here.",
    bubblewrap:
      "Worktree sandbox could not start because Bubblewrap (bwrap) is missing. Install Bubblewrap or choose Off.",
    setupFailed:
      "The sandbox does not start on this computer. Most often the system does not let bwrap create “user namespaces”. Look up in the system's documentation how to allow it, or ask the administrator. You can also turn the sandbox off.",
    launchFailed:
      "The sandbox did not start. Fix the cause shown below and start the agent again, or turn the sandbox off.",
    codexStorage: {
      title: "Codex was not started: the sandbox cannot open a folder it needs",
      missing: (folder: string) =>
        `The folder “${folder}” that this account links to is not on the disk.`,
      other_place: (folder: string) =>
        `This account keeps “${folder}” outside ~/.codex, where the sandbox gives no access.`,
      not_writable: (folder: string) =>
        `The folder “${folder}” cannot be written to.`,
      setting: (key: string) =>
        `Codex keeps its database elsewhere (setting ${key}), where the sandbox gives no access.`,
      remedy: "Start the agent without the sandbox or on another account.",
    },
  },
  core: {
    branches: {
      search: "Search branches",
      cut: "Not all branches are shown. Use the search to find yours.",
      remoteCut: (remote: string) =>
        `${remote}: not all branches were received`,
      notFound: "Branch not found",
      chooseBranch: "Choose a branch",
      fetchOnPick: "Fetched when selected",
      fetching: (branch: string, remote: string) =>
        `Fetching ${branch} from ${remote}…`,
      listAt: (remote: string, time: string) => `${remote}: list as of ${time}`,
      remoteRefused: (remote: string) =>
        `${remote} did not answer. Showing branches on this computer.`,
      gone: (remote: string) => `This branch is no longer on ${remote}`,
      fetchFailed: (branch: string, reason: string) =>
        `Could not fetch ${branch}: ${reason}`,
      fetchReason: (reason: string, remote: string) => {
        switch (reason) {
          case "timeout":
            return `${remote} did not answer in time`;
          case "offline":
            return `${remote} could not be reached`;
          case "sign_in_required":
            return `${remote} requires sign-in`;
          case "gone":
            return `it is no longer on ${remote}`;
          default:
            return "Git could not fetch it";
        }
      },
    },
    connecting: "Connecting to the adehq core…",
    waitingForPreviousCore: "Waiting for the previous adehq to close…",
    /** One browser holds one connection: another window has it (ADE-748). */
    elsewhere: {
      line: "adehq is open in another window. This one is not being updated.",
      take: "Continue here",
    },
    nextTry: (seconds: number) => `Next try in ${numbers.format(seconds)} sec.`,
    trying: "Trying again…",
    retry: "Retry now",
    /** Why there is no core (ADE-507): what happened, then what to do. */
    noCore: {
      desktop: {
        program_missing: [
          "The adehq core file was not found.",
          "Install adehq again. If the file disappears once more, look in your antivirus quarantine.",
        ],
        exited: [
          "The adehq core started and closed at once.",
          "adehq keeps trying. If this does not pass, restart the computer.",
        ],
        confined: [
          "Windows did not let adehq start its core apart from this window.",
          "Open adehq from the Start menu under your own account, not with “Run as different user” and not from another program.",
        ],
        pending: [
          "The previous start of the adehq core has not finished yet.",
          "Wait a little: adehq goes on by itself.",
        ],
        previous_core: [
          "The previous adehq core is still closing.",
          "Wait a minute. If this does not pass, restart the computer.",
        ],
        no_answer: [
          "The adehq core is not answering.",
          "adehq keeps trying. If this does not pass, close adehq and open it again. If that does not help, restart the computer.",
        ],
        start_timeout: [
          "The adehq core did not start in time.",
          "adehq keeps trying. If the computer is busy with an update or an antivirus scan, let it finish.",
        ],
        denied: [
          "The system did not let adehq start its core or open its files.",
          "Check whether your antivirus blocked adehq and whether your account may use its folders.",
        ],
        disk_full: [
          "The disk is full, and the adehq core cannot write its files.",
          "Free some space. adehq then goes on by itself.",
        ],
        session: [
          "adehq could not prepare its folders.",
          "Close adehq and open it again. If this does not help, sign out of the system and sign in again.",
        ],
        stopped: ["The adehq core was stopped.", "adehq is starting it again."],
        still_starting: [
          "The adehq core has been starting for more than 10 minutes.",
          "After an update it prepares its data first, so do not switch the computer off yet. If it never finishes, restart the computer.",
        ],
        lost: [
          "The connection to the adehq core was lost.",
          "adehq is restoring it. If it keeps breaking, restart the computer.",
        ],
        other_version: [
          "The adehq core is of another version than this window.",
          "Restart the computer: adehq then starts the core of its own version.",
        ],
        unknown: [
          "The adehq core did not start or is not answering.",
          "adehq keeps trying. If this does not pass, restart the computer and add the line below to your problem report.",
        ],
      },
      /** A browser has no core to start: what to do is at the computer. */
      browser: {
        no_answer: [
          "adehq on the computer is not answering.",
          "Check that the computer is on and awake and that adehq is running on it.",
        ],
        stopped: [
          "adehq on the computer was stopped.",
          "Open adehq on the computer. This page then connects by itself.",
        ],
        still_starting: [
          "adehq on the computer has been starting for more than 10 minutes.",
          "After an update adehq prepares its data first, so do not switch the computer off. Look at its screen.",
        ],
        lost: [
          "The connection to adehq on the computer was lost.",
          "This page is restoring it. If it keeps breaking, check the network here and on the computer.",
        ],
        other_version: [
          "This page and adehq on the computer are of different versions.",
          "Reload this page.",
        ],
        unknown: [
          "There is no connection to adehq on the computer.",
          "Check that the computer is on and awake, that adehq is running on it, and that this device is online.",
        ],
      },
    },
    errorCode: (code: string) => `Response code: ${code}`,
    working: (what: string, phase: string | null) =>
      phase ? `${what}: ${phaseNames[phase] ?? phase}…` : `${what}…`,
    firstRun: {
      title: "Repositories in the projects folder",
      text: (root: string) =>
        `adehq found these Git repositories directly under ${root}. Add the ones you want to see in the project list.`,
      settings: "You can change the projects folder in Settings.",
      loading: "Finding repositories…",
      none: (root: string) =>
        `No Git repositories found in ${root}. Use Add existing to enter a path.`,
      /** S5a: the path dialog is a choice of New project (projects.md 11). */
      noneWizard: (root: string) =>
        `No Git repositories found in ${root}. Create a project or enter a folder with New project.`,
      allAdded: "All repositories found have already been added.",
      readFailed: (root: string) =>
        `Could not read the projects folder ${root}.`,
      openSettings: "Open Settings",
      add: "Add",
      addLabel: (name: string) => `Add ${name} to adehq`,
      adding: "Adding",
      hide: "Hide",
    },
    pickPolicy: {
      keepEffort: "Keep each rule’s effort",
      automaticTitle: "adehq picks automatically",
      automaticHelp:
        "These are adehq’s rules for your connected programs. Each project’s accounts and limits determine what can run.",
      automaticWithOwnHelp:
        "These are your general rules. Each project’s rules, accounts and limits determine what can run.",
      accountModelVersion: "Version depends on the account",
      automaticBack: "Back to automatic selection",
      ownTitle: "Your rules",
      ownHelp:
        "You can change the model and effort for each kind of work. Connecting a program keeps your saved rules.",
      firstInRules: "First in the rules",
      nextInRules: "Next in the rules",
      noConnectedRule: "No rule for a connected program",
      setModel: "Set a model",
      groups: {
        people: {
          label: "Team and conversations",
          help: "Agents that stay on the team or talk to people.",
        },
        daily: {
          label: "Everyday work",
          help: "Small requests and repeatable work.",
        },
        build: {
          label: "Research and implementation",
          help: "Find answers, write code and design screens.",
        },
        review: {
          label: "Review and risk",
          help: "Check work and handle changes involving money, security or data.",
        },
      },
      kindHelp: {
        standing:
          "Agents that work with the team over time, such as its PM and lead.",
        client: "An agent talks with people on the team’s behalf.",
        helper: "Small requests such as finding a file or summarizing a note.",
        routine:
          "Repeatable work such as building, running tests or following an example.",
        research: "Read the code, logs or sources and explain what happened.",
        implementation: "Write code for a requested change.",
        review: "Check another agent’s work.",
        critical: "Work involving money, security or moving data.",
        design: "Design screens and how they work.",
      },
      oneProgram: "Use one program for everything",
      oneProgramHelp:
        "Keep rules for this program in each list. Use the chosen model for work that has no rule for it.",
      replaceEverywhere: "Replace a model everywhere",
      replaceEverywhereHelp: "Changes this model in every rule at once.",
      bulkProjectOverrides:
        "Rules set for individual projects stay as they are.",
      modelToReplace: "Model to replace",
      applyToDraft: "Apply to draft",
      bulkChanges: (count: number) => `Rules to change (${count})`,
      bulkGeneral: "General rules",
      bulkManualModel:
        "The account has no model list here. Enter an ID from the program. The rules will leave effort unset.",
      bulkUnavailable:
        "Choose a supported model and effort that will leave each list free of duplicates.",
      undoChanges: "Undo changes",
      updateModel: (model: string) => `Update this rule to ${model}`,
      kinds: {
        standing: "Standing roles",
        client: "Client conversations",
        helper: "Help",
        routine: "Routine work",
        research: "Research",
        implementation: "Implementation",
        review: "Review",
        critical: "Critical work",
        design: "Design",
      },
      client: "Agent program",
      chooseClient: "Choose",
      chooseModel: "Choose a model",
      noModels: "No models in the catalog",
      defaultSuggestions: (account: string, program: string) =>
        `Suggestions from the default account for ${program} (${account}).`,
      lastKnownSuggestions: (account: string, program: string) =>
        `Last known suggestions from the default account for ${program} (${account}).`,
      suggestionsUnavailable: "Default account suggestions are unavailable.",
      enterModelId: "Enter model ID…",
      useModelId: "Use model ID",
      cancelModelId: "Cancel",
      finishModelId: "Use the model ID or cancel to continue editing.",
      invalidModelId: "Enter a valid model ID without spaces.",
      savedModelId: "Saved model ID",
      clearEffort: "Clear effort",
      fixedEffort: "Fixed by model",
      chosenEffort: "Chosen by adehq",
      noEffortOptions: "No effort options",
      strengthComparison: (model: string) =>
        `Stronger or weaker than ${model}?`,
      chooseStrength: "Choose a comparison",
      strengthWeaker: "Weaker",
      strengthSame: "About the same",
      strengthStronger: "Stronger",
      invalidStrength: (model: string) =>
        `Invalid model strength. Choose a comparison with ${model}.`,
      addRule: "Add rule",
      ownList: "Your list. adehq will not add new models to it.",
      releaseList: "Use adehq's list",
      removeRule: "Remove",
      moveUp: "Move up",
      moveDown: "Move down",
      moved: (from: number, to: number) =>
        `Moved rule ${from} to position ${to}.`,
      row: (number: number) => `Rule ${number}`,
      editJson: "Correct the draft in the JSON view to edit these rules here.",
      accountPlan: "adehq picks from each project's accounts.",
      ruleOrder:
        "adehq checks each group from top to bottom and uses the first rule it can run.",
      returnToForm: "Close the JSON view to return to the form.",
      jsonOnly:
        "Override known model strength tiers and edit risk, weekly pace, owner limits, fallback, paused models, account rules, Claude reserve and project overrides in the JSON view.",
      untilFormat: "YYYY-MM-DD HH:mm",
      untilInvalid: "Enter a valid local date and time in the format shown.",
      advanced: "Rules as JSON, for advanced users",
      document: "Policy JSON",
      invalidJson: "Enter valid JSON.",
      objectRequired: "The policy must be a JSON object.",
      duplicateKey: (key: string) =>
        `The field “${key}” appears twice in the same object.`,
      tooLarge: "The policy is larger than 256 KiB.",
      diagnostic: (pointer: string, reason: string) => `${pointer} · ${reason}`,
      invalidValue: "The core rejected this value.",
      reasons: {
        missing_field: "A required field is missing.",
        unknown_field: "This field is not supported.",
        unknown_version: "This policy version is not supported.",
        unknown_value: "Choose a supported value.",
        invalid_type: "This value has the wrong type.",
        invalid_format: "This value has the wrong format.",
        invalid_range: "This value is outside the allowed range.",
        invalid_value: "This value is invalid.",
        malformed_json:
          "JSON syntax error: an extra or missing comma, quote or bracket.",
        duplicate_key: "This field occurs more than once.",
        duplicate_value: "This value occurs more than once.",
        duplicate_option: "This model and effort are already listed.",
        invalid_time: "Enter a valid date and time.",
        unknown_reference:
          "The referenced account or project could not be found.",
        references_unavailable:
          "The core could not check the accounts or projects.",
        too_large: "The policy is larger than 256 KiB.",
        unreadable: "The core could not read the policy file.",
        required: "This field is required.",
        hold_expiry_range: "Choose a time within the next 30 days.",
        stale_hold: "This hold was replaced. Refresh the list and try again.",
        copy_failed:
          "Could not save a copy of the damaged file, so it was not replaced. Check the disk space and access to the folder.",
      },
      damaged:
        "The rules file is damaged. Its text is below. Correct the error and save: the pauses and bans in the file stay.",
      damagedHidden:
        "The rules file is damaged and cannot be shown: it is larger than 256 KiB or is not text. Correct it in another program or take adehq's rules.",
      damagedDraft:
        "The rules file is damaged. The editor holds your draft, not the file's text. Saving the draft replaces the file.",
      damagedText: "Text of the damaged file",
      file: (path: string) => `File: ${path}`,
      place: (line: number, column: number) =>
        `Line ${String(line)}, character ${String(column)}:`,
      damagedStarts:
        "Until the file is fixed, adehq starts no agents by itself. You can still start an agent yourself if you choose the account.",
      copyNote: "Before replacing the file, adehq saves a copy beside it.",
      savedWithCopy: (path: string) =>
        `Policy saved. Copy of the damaged file: ${path}`,
      takeRelease: "Take adehq's rules",
      losses: "Your rules in the file will be lost:",
      loss: {
        pauses: (names: string) =>
          `Project pauses: ${names}. adehq will start agents there again.`,
        models: (names: string) => `Model bans: ${names}`,
        limits: "Effort limits and the Fable rule",
        accounts: (names: string) => `Account rules: ${names}`,
        reserve: "Claude reserve",
        fallback: "Fallback kind of work",
        kinds: (names: string) => `Your model lists: ${names}`,
        projects: (names: string) => `Other project rules: ${names}`,
      },
      lossesUnknown:
        "All your rules in the file will be lost: project pauses, model bans, effort limits, account rules and your model lists. adehq will start agents again in projects that were paused.",
      unreadable: {
        no_access: "adehq has no access to the file.",
        is_folder: "There is a folder in place of the file.",
        system: (cause: string) =>
          `The system could not read the file: ${cause}.`,
      },
      correctFile: "Correct this and reload the policy.",
      repair: "Save repair",
      conflict:
        "The saved policy changed while you were editing. Your draft is still here.",
      currentPolicy: "Current saved policy",
      currentInvalid: "The current policy file is invalid.",
      loadFailed: "Could not load the model selection policy.",
      loadLatest: "Load current policy for comparison",
      rebase: "Rebase draft",
      rebaseHelp:
        "Rebase adds your edits to the current policy. If both versions changed the same field, you can review that field before saving.",
      rebaseRepair:
        "Rebase keeps your draft and uses it to repair the current file when you save.",
      reviewOverlap:
        "Both versions changed these fields. The rebased draft keeps your values. Compare them with the saved policy before saving.",
      reload: "Reload policy",
      discard: "Discard draft and reload",
      discardPrompt:
        "Discard your unsaved changes and load the policy currently on disk?",
      confirmDiscard: "Discard changes",
      keepDraft: "Keep editing",
      save: "Validate and save",
      unchanged: "Edit the policy to enable saving.",
      saved: "Policy saved.",
      working: "Waiting for the core…",
      disconnected: "Connect to the core as the owner to edit these settings.",
      requestFailed: "The core request failed.",
      holds: "Active account holds",
      noHolds: "There are no active holds.",
      expires: (date: string) => `Until ${date}`,
      add: "Add hold",
      refresh: "Refresh holds",
      lift: "Lift hold",
      liftScope: (account: string) =>
        `Choose the project that will record the action to lift the hold on ${account}.`,
      confirmLift: "Confirm lift",
      chooseProject: "Choose a project",
      project: "Project",
      account: "Account",
      chooseAccount: "Choose an account",
      until: "Until (local time)",
      reason: "Reason",
      holdScope:
        "This pauses the account in every project for up to 30 days. The selected project records the hold in its history.",
      set: "Place hold",
      cancel: "Cancel",
      impact: "Confirm last subscription hold",
      confirmScope: (account: string, date: string) =>
        `This hold pauses ${account} until ${date}.`,
      affectedProjects: "Projects without a subscription:",
      otherProjects: (count: number) => `Other affected projects: ${count}`,
      noImpact:
        "The impact changed. No project now loses its last usable subscription. Confirm to place the hold.",
      confirm: "Confirm hold",
      backToHold: "Back to hold details",
    },
    projectsRoot: {
      title: "Projects folder",
      change: "Change folder",
      path: "Absolute folder path",
      save: "Save folder",
      saving: "Saving the folder",
      saved: "Projects folder updated.",
      cancel: "Cancel",
      found: "Repositories found",
    },
    /** core-ipc 4.4.9: "Cleaning up task folders". */
    cleanup: {
      modes: {
        off: "Do not remove",
        suggest: "Suggest",
        automatic: "Remove automatically",
      },
      inherit: (mode: string) => `Same as on this computer: ${mode}`,
      suggestHint: "The list is on the project's Worktree tab.",
      automaticHint:
        "adehq removes such folders by itself once the set time has passed. It checks after a task closes and once a day. Folders with unsaved work, an open terminal or a running program stay, and so do pinned ones.",
      daysPlace: "The time is set in Settings → Projects folder.",
      onComputer: (value: string) => `${value}. Change it on the computer.`,
      inheritOnComputer: (mode: string) =>
        `Same as on the computer: ${mode}. Change it there.`,
    },
    newProject: {
      title: "Add existing",
      path: "Project folder path",
      hint: (root: string) =>
        `Choose a Git repository under ${root}, outside .worktrees.`,
      submit: "Add",
      cancel: "Cancel",
      adding: "Adding project",
    },
    worktrees: {
      remove: "Delete",
      removeLabel: (folder: string) => `Delete worktree ${folder}`,
      confirm: (path: string) => `Delete the folder ${path}?`,
      external: "This folder is outside your projects folder.",
      deleteBranch: (branch: string) => `Also delete the branch ${branch}`,
      ignored: (count: number) =>
        `Deleting this folder will also erase its ignored files (${count}).`,
      ignoredTruncated: "The list shows the first 100 entries.",
      confirmRemove: "Yes, delete",
      cancel: "Cancel",
      removing: "Deleting worktree",
      /** ADE-935: what comes before a removal, after the press on it. */
      first: {
        terminals: (names: readonly string[]) =>
          names.length > 1
            ? `First finish the work in terminals ${quoted(names)}.`
            : `First finish the work in ${names.length === 1 ? `terminal ${quoted(names)}` : "the terminal"}.`,
        files: "First commit the files or delete them.",
      },
      /** ADE-935: a person's own programs do not stand in the way. */
      confirmPrograms: (names: readonly string[]) =>
        names.length > 1
          ? `Programs ${quoted(names)} are running in the folder, and their unsaved work can be lost. Delete it anyway?`
          : `${names.length === 1 ? `Program ${quoted(names)}` : "A program"} is running in the folder, and its unsaved work can be lost. Delete it anyway?`,
      checkChanges: "Check what changed, then remove the folder.",
      /** ADE-685: the folder is gone, and the core kept its branch. */
      branchKept: {
        not_merged: (branch: string) =>
          `The folder is removed, but the branch ${branch} stayed: its commits are not in the main branch.`,
        moved: (branch: string) =>
          `The folder is removed, but the branch ${branch} stayed: it changed during the removal.`,
        checked_out: (branch: string) =>
          `The folder is removed, but the branch ${branch} stayed: it is open in another worktree.`,
        git_failed: (branch: string) =>
          `The folder is removed, but the branch ${branch} stayed: Git returned an error.`,
        other: (branch: string) =>
          `The folder is removed, but the branch ${branch} stayed: it could not be deleted.`,
      },
      reconciling: "Checking the list against Git",
      createTitle: "New worktree",
      task: "Task folder",
      taskHint:
        "Use up to 64 lowercase Latin letters, digits, and hyphens. The folder will appear in .worktrees beside the project.",
      branch: "New branch",
      branchHint: (task: string) =>
        task
          ? `Leave blank to use ${task}.`
          : "Leave blank to use the task folder name.",
      base: "Base branch",
      create: "Create",
      creating: "Creating worktree",
      created: (folder: string) => `Created worktree ${folder}.`,
      people: {
        now: "Here now",
        elsewhere: (title: string) =>
          `${title}, a terminal from outside this project`,
        nobody: "Nobody is here now",
        offline: `No connection to ${appName}. Who is in the folder now is unknown.`,
        unconfirmed: `Some programs may still be running here: ${appName} could not confirm that they ended.`,
        last: "Worked here last",
        lastFailed: "Could not find out who worked here before",
        task: "Task",
        more: (count: number) => `${numbers.format(count)} more`,
        noTask: "No task",
        tasksFailed: "Could not load the tasks",
      },
      /** ADE-935: one row for a folder. */
      table: {
        columns: {
          task: "Task",
          branch: "Branch",
          who: "Who is here",
          unsaved: "Not saved in Git",
        },
        main: "Main",
        nobody: "nobody",
        offline: "unknown, no connection",
        last: (title: string, at: string) => `last was ${title}, ${at}`,
        more: (count: number) => `and ${numbers.format(count)} more`,
        unknown: "changes not read",
      },
      /** ADE-545: the cleanup of finished tasks' folders (core-ipc.md 4.4.9). */
      cleanup: {
        title: "Cleanup",
        summary: (ready: number, stay: number) =>
          `Can be removed: ${numbers.format(ready)}. Will stay: ${numbers.format(stay)}.`,
        nothing: "Nothing to remove yet",
        choose: "Remove…",
        byItself: `${appName} checks the folders by itself once a day and after a task closes.`,
        lastCheck: (iso: string) => `Last check: ${moment(iso)}`,
        checking: (done: number, total: number) =>
          `Checking the folders: ${numbers.format(done)} of ${numbers.format(total)}`,
        ready: "Can be removed",
        readyNote: (tasks: number) =>
          `${tasks > 1 ? "The tasks are" : "The task is"} closed and the changes are already in the main branch.`,
        byHand: "Can be removed by hand",
        stays: "Will stay",
        remove: (count: number) => `Remove selected (${numbers.format(count)})`,
        confirm: "Delete these folders? The branches stay.",
        removing: (done: number, total: number) =>
          `Removing: ${numbers.format(done)} of ${numbers.format(total)}`,
        removed: (count: number, size: string | null) =>
          `Removed: ${numbers.format(count)}.${size ? ` ${size} freed.` : ""}`,
        kept: (count: number) =>
          `Not removed: ${numbers.format(count)}. ${count === 1 ? "Its row says why." : "Each folder says why."}`,
        notRemoved: "Could not be removed.",
        finish: "Finish the removal",
        off: "Cleanup is off in Settings",
        pin: "Do not remove this folder",
        pinned: "Pinned",
        history: "Removed in the last 30 days",
        historyEmpty: "Nothing was removed in 30 days",
        historyMore: "Show more",
        removedAt: (iso: string) => moment(iso),
        /** After the title of a folder that has another one's. */
        madeAt: (iso: string) => `created ${moment(iso)}`,
        sizeUnknown: "size unknown",
        by: {
          automatic: "automatically",
          owner: "by you",
          phone: "from the phone",
          role: "by an agent",
          cli: "from the command line",
        },
        leftover: (path: string) =>
          `The folder was not deleted completely. What is left: ${path}`,
        failed: (error: string) => `Could not be removed: ${error}`,
        files: (names: string, more: number, count: number) =>
          `${names}${more ? ` and ${numbers.format(more)} more` : ""}, ${numbers.format(count)} files in all`,
        closed: (iso: string) => `The task closed ${at(iso)}.`,
        cutOff:
          "The removal was cut off half way, and some files are already deleted. The branch is intact, and the removal can be finished.",
        cutOffLine: "The removal was cut off half way:",
        cutOffNew: (count: number) =>
          `The removal was cut off half way, and the folder has new files: ${numbers.format(count)}. Move them elsewhere, then finish the removal.`,
        reasons: {
          pinned: () =>
            "You pinned it. Clear “Do not remove this folder” if you no longer need it.",
          external: () =>
            "It is outside the projects folder. You can remove it here.",
          busy: () => "The folder is being created or removed right now.",
          missing: () =>
            "The folder is not in its place. Connect the disk or put the folder back.",
          in_use: (names: readonly string[]) =>
            names.length === 0
              ? "It stays: a terminal is open here."
              : names.length === 1
                ? `It stays: terminal ${quoted(names)} is open here.`
                : `It stays: terminals ${quoted(names)} are open here.`,
          may_be_in_use: () =>
            `Some programs may still be running here. ${appName} checks again after the computer restarts.`,
          outside_program: (programs: readonly string[]) =>
            programs.length > 1
              ? `It stays: programs ${quoted(programs)} are running in the folder.`
              : programs.length === 1
                ? `It stays: program ${quoted(programs)} is running in the folder.`
                : "It stays: a program is running in the folder.",
          will_resume: (name: string | undefined) =>
            `${name ? `Agent ${name}` : "An agent"} is due to continue here. Let it continue or stop it.`,
          task_open: (keys: readonly string[]) =>
            keys.length === 0
              ? "The task is still open."
              : keys.length === 1
                ? `Task ${keys.join()} is still open.`
                : `Tasks ${keys.join(", ")} are still open.`,
          run_folder: () =>
            "The project's Run uses this folder. Choose another folder for it.",
          locked: (reason: string | null) =>
            `The folder is locked in Git${reason ? `: ${reason}` : ""}. Unlock it with git worktree unlock.`,
          submodules: () =>
            `The folder has Git submodules, and ${appName} does not remove such folders. Remove it in a terminal.`,
          uncommitted: (count: number) =>
            `It stays: some files are not saved in Git (${numbers.format(count)}).`,
          changed_since_close: () =>
            "It stays: the folder changed after the task closed.",
          not_in_main: (recorded: boolean) => notInMain(recorded),
          pushed_only: (recorded: boolean) => notInMain(recorded),
          ignored_files: (names: string) =>
            `It has files that are not in Git: ${names}. Check them, then remove the folder here.`,
          not_by_ade: () =>
            `${appName} did not make this folder and will not remove it by itself.`,
          no_closed_task: () => "The folder has no task.",
          removal_failed: (error: string) =>
            `The last removal failed: ${error}. ${appName} will try again.`,
          waiting: (until: string) =>
            `Can be removed automatically ${at(until)}.`,
          not_checked: (onlyPrograms: boolean): string =>
            onlyPrograms
              ? `On this system ${appName} cannot see which programs are open in a folder, so it only suggests.`
              : "The folder could not be checked, so it stays. Open the tab again or check the folder in a terminal.",
          changed_since_plan: () =>
            "The folder changed while the list was open. It stays.",
        },
      },
    },
    sandbox: {
      create: "Create sandbox",
      creating: "Creating the sandbox",
      remove: "Remove sandbox",
      confirm: (path: string) =>
        `Stop the role sessions and delete ${path} and its worktrees?`,
      confirmRemove: "Yes, remove the sandbox",
      removing: "Removing the sandbox",
      inspectPaths: (paths: string) =>
        `${appName} could not verify these sandbox paths. Inspect ${paths}.`,
      roles: "Sandbox roles",
      client: "ade-replay",
    },
    settings: {
      remove: "Remove from adehq",
      confirm: (name: string) =>
        `Remove ${name} from adehq? Your folder, branches, and worktrees stay on disk. You can add the project again.`,
      confirmRemove: "Yes, remove",
      cancel: "Cancel",
      removing: "Removing project",
    },
    /** ADE-10r: the window and the running core come from different builds. */
    build: {
      other: "The adehq core is from another build.",
      builds: (own: string, core: string | null) =>
        `Window: ${own}, core: ${core ?? "no build number"}.`,
      restart: "Restart core",
      counting: "Asking the core how many terminals are running…",
      confirm: (running: number) =>
        `${
          running === 0
            ? "No terminals are running in the core."
            : `${counted(running, {
                one: "terminal is running",
                few: "terminals are running",
                many: "terminals are running",
                other: "terminals are running",
              })} in the core.`
        } Restarting closes every terminal, including any opened before it.`,
      confirmRestart: "Yes, restart",
      cancel: "Cancel",
      restarting: "Restarting the core and waiting for the new one…",
      waitingForSignIn: (client: string) =>
        `The agents have stopped. Waiting for ${client} to finish checking sign-in. This can take up to 35 seconds.`,
      waitingForExit: "The agents have stopped. Waiting for the core to close…",
      development:
        "This window is a development build working with the installed core. There is no need to restart the core from here.",
      reopen:
        "There is no core of this window's build next to it. Close this window and open the installed adehq again; the core keeps running.",
      replaced:
        "The adehq files were updated, but the core still runs from the earlier build, so a new agent could not report what it is doing. Press “Restart core” at the top of the adehq window on the computer. If the button is not there, close the window and open adehq again.",
      failed: "The core did not restart.",
      reconnect: "Reconnect",
      incomplete: (reason: "timeout" | "other_build", build: string | null) =>
        reason === "timeout"
          ? "The new core did not connect within a minute."
          : `The new core is from another build: ${build ?? "no build number"}.`,
    },
    system: {
      connecting: "Core connecting",
      elsewhere: "Core: connected in another window",
      failed: "Core unavailable",
      starting: "Core starting",
      ready: "Core online",
      degraded: "Core running with limited features",
      stopping: "Core stopping",
    },
    /** A saved conversation goes on in one place only; the terminal is named as its tab is. */
    conversationOpen: (terminal: string) =>
      `This conversation is open in the terminal “${terminal}”. End it there, then continue here.`,
    /** Without the last sentence a person whose conversation is at work would press in circles. */
    conversationChanged: `The conversation changed while ${appName} was copying it. Start it again. If it is open somewhere else, stop it there first.`,
    /** An older Antigravity takes the person's own settings, which lead off the subscription. */
    antigravityRoute: {
      warning:
        "Google Cloud sign-in is on: the work may be billed there and not to the plan.",
      provider: (version: string) =>
        `The agent was not started: in this version of Antigravity, your modelProvider setting would move it from the subscription to paying by an API key. Update Antigravity to ${version} or later, or remove modelProvider.`,
      cloud: (version: string) =>
        `The agent was not started: in this version of Antigravity, signing in through Google Cloud (the enableAdc setting) would move it from the subscription to paying through Google Cloud. Update Antigravity to ${version} or later, or switch enableAdc off.`,
      both: (version: string) =>
        `The agent was not started: in this version of Antigravity, your modelProvider and enableAdc (Google Cloud sign-in) settings would move it from the subscription to paying by an API key or through Google Cloud. Update Antigravity to ${version} or later, or remove both settings.`,
    },
    /** OpenCode does not start without a model the person chose or set. */
    openCodeModel: {
      notChosen:
        "Choose a model: adehq found none in OpenCode's settings. Without one, OpenCode may send your text to a free model of its own.",
      notFound: (model: string) =>
        `OpenCode did not find the model${model && ` ${model}`}. Check OpenCode's sign-in and settings, or choose another model.`,
      notConfirmed: (model: string) =>
        `OpenCode did not confirm the model${model && ` ${model}`}. The agent was not started and no text was sent. Try again.`,
      contentUnreadable:
        "adehq did not start OpenCode: it could not read its settings in the environment variable OPENCODE_CONFIG_CONTENT. Correct the value or remove the variable, then restart the adehq core.",
      wentOnPicked: (model: string, before: string) =>
        `The agent went on with ${model}, picked in adehq. Before the restart it ran on ${before}.`,
      wentOnSet: (model: string, before: string) =>
        `The agent went on with ${model} from OpenCode's settings. Before the restart it ran on ${before}.`,
    },
    /** What to do about an account at its limit, behind the reason below. */
    limitAdvice: {
      reached: (reset?: string) =>
        reset
          ? `Choose another account or wait for the reset: ${moment(reset)}.`
          : "Choose another account or wait for the reset.",
      unknown: "Choose another account or try again later.",
    },
    unusableKeyRoute: (path: string, vendor: string, host?: string) =>
      host
        ? `${path} sets another service address: ${host}. The key would go there and not to ${vendor}, so the agent was not started. Remove that address or choose another account.`
        : `Because of the settings in ${path} the key could go somewhere other than ${vendor}, so the agent was not started. Remove them or choose another account.`,
    keyRouteRefusal: (path: string, vendor: string, host?: string) =>
      host
        ? `${path} sets another service address: ${host}. The key was withheld. Remove that address or choose another account.`
        : `Because of the settings in ${path}, the key could go somewhere other than ${vendor}. The key was withheld. Check the settings or choose another account.`,
    /** Why an account cannot start, by the core's `reason` (accounts.md 6.4). */
    unusable: {
      antigravity_version:
        "To start automatically, update Antigravity to version 1.5.32 or later.",
      antigravity_settings: "Could not read the Antigravity settings.",
      antigravity_adc:
        "To start on the subscription, turn off Google Cloud sign-in in the Antigravity settings (enableAdc).",
      antigravity_subscription_unverified: `${antigravityProof.missing} ${antigravityProof.checkSignIn}`,
      home_missing:
        "The account's folder is missing: it was deleted, moved or is not a folder",
      home_changed:
        "Another folder is now in the account's place. Confirm that it is the same account: Settings → Accounts.",
      own_home:
        "adehq does not start roles in your own OpenCode folder. Add a separate OpenCode account for them: Settings → Accounts.",
      client_not_installed:
        "The program for this account is not installed on this computer",
      signed_out: "The account is signed out",
      expired: "The account's sign-in has expired",
      key_missing: "The key is missing on this device.",
      key_sign_in: "Could not sign in with the API key.",
      key_locked: "The key was not read: the key store is locked.",
      key_removing: "Wait for key removal to finish.",
      key_rejected: "The vendor rejected this key.",
      key_spending_off:
        "adehq cannot start agents on this key yet. Choose another account.",
      key_spending_replaced: "Spending is off: the key was replaced.",
      key_spending_restored:
        "Spending is off: adehq data was restored from a backup.",
      key_route:
        "The client settings prevent this key from starting on its vendor.",
      // ADE-183: a start the ceiling or the project's share holds (accounts.md 4.4).
      ceiling_reached:
        "The account reached the ceiling set for its subscription: no new sessions start on it until the limit resets",
      ceiling_unknown:
        "The account's usage is unknown, so its ceiling cannot be checked: no new sessions start on it",
      share_reached:
        "The project reached its limit on this subscription: no new sessions start on it until the limit resets",
      share_unknown:
        "The account's usage is unknown, so the project's limit cannot be checked: no new sessions start on it",
      overflow_maximum_exceeded: "The account exceeded its overflow maximum.",
      overflow_maximum_unknown:
        "The account's usage in the chosen period is unknown.",
      vendor_limit_reached: "The account reached its vendor limit.",
      vendor_limit_unknown: "The account's current vendor limit is unknown.",
      account_held: "The account is on hold",
    } as Partial<Record<string, string>>,
    limitLeft: {
      week: "week",
      fiveHours: "5 hours",
      day: "day",
      month: "month",
      left: (windows: string) => `Left: ${windows}`,
      reached: "Limit reached",
      reachedWindow: (window: string) => `Limit reached (${window})`,
      reset: accountLimitReset,
      unknown: "Limit unknown",
      awaitingReading: "The limit has reset, waiting for new numbers",
      asOf: (line: string, iso: string, now: number) =>
        `${line} · as of ${moment(iso, new Date(now))}`,
      apiKey: "Paid by API key",
      now: (account: string, line: string) => `Now: ${account}, ${line}`,
      weekLeft: (remaining: number) => weeklyQuotaLeft(remaining, "the week"),
    },
    /** ADE-485: the account a role starts on in a project with a plan (accounts.md 3.4). */
    launchAccount: {
      checkingCharges: "Checking extra charges…",
      byPlan: (account: string) => `Automatic: “${account}”`,
      byPlanNone: "Automatic: no account has room now",
      byPlanChargeCheck: "Automatic: extra charges are checked at the start",
      byPlanNoneUntil: (until: string) =>
        `No account of the project has room now.${startable(until)}`,
      byPlanNoAccountOf: (client: string) => `Automatic: no ${client} account`,
      byPlanNoModelFor: (client: string) => `Automatic: no model for ${client}`,
      byPlanOverloaded:
        "Automatic: the provider's model is overloaded right now",
      byPlanOverloadedLine: (until?: string) =>
        `The provider's model is overloaded right now.${again(until)}`,
      byPlanSlowed: (until?: string) =>
        `The suitable account is close to its limit.${startable(until)}`,
      planPick: (client: string, model: string) =>
        `adehq will start the agent in ${client} with ${model}.`,
      /** ADE-582: the core names nobody, and the plan can give any client. */
      planPicks: "adehq picks",
      /** ADE-605: the same on a card of the common list, which has no column names. */
      planPicksAll: "adehq picks the program, model and account",
      planPicksAccount: "adehq picks the account",
      newPair: (pair: string) => `Program and model: ${pair}.`,
      paidStart: "This account is paid: work costs money.",
      maybePaidStart: "This account may cost money.",
      overageStart: "Use beyond the subscription may cost extra.",
      noPlanLimits: (until?: string) =>
        `No suitable account has enough limit left for a start right now.${startable(until)}`,
      chooseFullAccount: "Choose an account and start",
      chooseFullAccountHint: "To start anyway, choose an account yourself.",
      fullLimit: {
        unknown: (name: string) => `The limits of “${name}” are unknown.`,
        used: (name: string, percent: number) =>
          `“${name}” has used ${percent}% of its limit.`,
        full: (name?: string) =>
          name
            ? `The last reading showed the account “${name}” at its limit.`
            : "The last reading showed this account at its limit.",
        fresh: (name?: string) =>
          name
            ? `The account “${name}” is at its limit.`
            : "This account is at its limit.",
        stale: (readAt: string) => {
          const date = new Date(readAt);
          const time = clock.format(date);
          return isToday(readAt)
            ? `At ${time} the limit was used up; there is no newer data.`
            : `On ${longDate(date)} at ${time} the limit was used up; there is no newer data.`;
        },
        resetMoment: (time: string) => moment(time),
        reset: (time: string) => `Expected reset: ${time}.`,
        noReset: "The reset time is unknown.",
        startQuestion: "Start anyway?",
        resumeQuestion: "Resume anyway?",
        start: "Start",
        resume: "Resume",
        cancel: "Cancel",
      },
      overageUnknown: (account: string) =>
        `Not checked: whether “${account}” charges extra once the plan's limit is used up.`,
      overagePossible: (account: string) =>
        `Once the plan's limit is used up, “${account}” can spend money on top of it.`,
      moveNeedsChargeCheck: (account: string, quota: string) =>
        `${quota} is left on “${account}”, but adehq will not move there until you confirm that it has no extra charges.`,
      moveChecksProgram: (account: string, quota: string) =>
        `${quota} is left on “${account}”. adehq needs to check extra charges before moving there.`,
      moveChargesPossible: (account: string, quota: string) =>
        `${quota} is left on “${account}”, but extra charges are possible.`,
      currentLimitNearlyUsed: (account: string) =>
        `The limit on “${account}” is nearly used up.`,
      /** In a replacement the person picks the client. */
      planModel: (model: string) => `adehq picks the model: ${model}.`,
      newByPlan: (account: string) =>
        `Starts on “${account}”, the account adehq picked`,
      newChosen: (account: string) =>
        `Starts on “${account}”, the account you chose`,
      chosenBlocked: (account: string, reason: string) =>
        `You chose “${account}”, but ${reason}. Press to let adehq choose or to change the account.`,
      same: (account: string) => `Continues on “${account}”`,
      sameMoved: (account: string) =>
        `Continues on “${account}”: the previous account has no room`,
      sameChosen: (account: string) =>
        `Continues on “${account}”, the account you chose`,
      roleAccount: "the agent's account",
      projectAccount: "the project's account",
      defaultAccount: "the default account",
      startsOn: (account: string, source: string) =>
        `Starts on “${account}”, ${source}`,
      continuesOn: (account: string, source: string) =>
        `Continues on “${account}”, ${source}`,
      resolvedChanged: (from: string, to: string) =>
        `The account has changed: now “${to}” instead of “${from}”. Press again.`,
      sameNotCarried: (account: string, chosen: string) =>
        `Continues on “${account}”: this conversation cannot move to “${chosen}”. Your choice applies to the next new session.`,
      refused: (account: string, reason: string) =>
        `The agent did not start. You chose “${account}” for it, but ${reason}.`,
      refusedRunning: (account: string, reason: string, replacing?: boolean) =>
        `${worksOn(replacing)}. You chose “${account}” for it, but ${reason}.`,
      reasons: {
        limitUntil: (until: string) =>
          `its subscription limit is used up until ${moment(until)}`,
        limit: "its subscription limit is used up",
        ceiling: "it reached the ceiling set for the subscription",
        share: "the project used up its limit on this subscription",
        reserve: "it reached the limit set for the reserve list",
        unread: "its remaining limit could not be read",
        held: (until: string) => `it is on hold until ${moment(until)}`,
        signedOut: "it is not signed in",
        unavailable: "it is not available now",
      },
      startByPlan: (account: string) => `Start on “${account}”`,
      startByPlanNote:
        "This clears the account you chose. From then on adehq picks the account.",
      planNoRoom: "No other account has room now either.",
      planOverloaded: (until?: string) =>
        `adehq cannot start the agent now either: the provider's model is overloaded.${again(until)}`,
      chosenClient: {
        noRoom: (client: string, until?: string) =>
          `The project has no ${client} account with room now.${again(until)}`,
        held: (client: string, until: string) =>
          `The project has no free ${client} account: a suitable one is on hold until ${moment(until)}.`,
        noAccount: (client: string) =>
          `The project has no ${client} account. Choose an account or a different agent program.`,
        noModel: (client: string) =>
          `The model rules have no model for ${client}. Choose a model or an account.`,
        noModelLocked: (client: string) =>
          `The model rules have no model for ${client}. Choose an account.`,
      },
      chooseAnother: "Choose another account",
      limitOfferChanged:
        "Nothing was started: the account or its limit changed in the meantime. Press again.",
      changed: (from: string, to: string) =>
        `The agent did not start: while the form was open, the account changed from “${from}” to “${to}”. Press again to start on “${to}”.`,
      changedRunning: (from: string, to: string, replacing?: boolean) =>
        `${worksOn(replacing)}: while the form was open, the account changed from “${from}” to “${to}”. Press again to start on “${to}”.`,
    },
    /** ADE-489: a start that an account's hold refused. */
    held: {
      account: (until: string) =>
        `The account is on hold until ${moment(until)}. Lift the hold or choose another account.`,
      afterChoice: (until: string) =>
        `The account was put on hold until ${moment(until)} while the agent was starting. Start the agent again and ${appName} will choose another account.`,
      noneFree: (until: string) =>
        `No account is free: a suitable one is on hold until ${moment(until)}.`,
    },
    /** ADE-560: the provider has no capacity for the model (docs/contracts/pick.md). */
    overloaded: {
      noneFree: (model: string, until?: string) =>
        `The agent did not start: the provider's model ${model} is overloaded right now, and no other suitable model is free.${again(until)}`,
      noneFreeRunning: (model: string, until?: string, replacing?: boolean) =>
        `${worksOn(replacing)}: the provider's model ${model} is overloaded right now, and no other suitable model is free.${again(until)}`,
      named: (model: string) =>
        `The provider's model ${model} is overloaded right now: the first answer may not come.`,
    },
    /** ADE-519: only slowing down near a limit keeps the plan's accounts from a start. */
    slowed: {
      noneFree: (until?: string) =>
        `The agent did not start: the suitable account is close to its limit.${startable(until)}`,
      noneFreeRunning: (until?: string, replacing?: boolean) =>
        `${worksOn(replacing)}: the suitable account is close to its limit.${startable(until)}`,
    },
    /** ADE-631: the project's plan started nothing. `running`: the role's earlier agent works on. */
    planRefused: {
      limits: (running: boolean, until?: string, replacing?: boolean) =>
        `${refusedStart(running, replacing)}: no account of the project has room in its limits now.${startable(until)}`,
      unread: (running: boolean, until?: string, replacing?: boolean) =>
        `${refusedStart(running, replacing)}: could not read how much of their limits the project's accounts have left. Refresh them on the Limits page.${startable(until)}`,
      signIn: (running: boolean, replacing?: boolean) =>
        `${refusedStart(running, replacing)}: the project's accounts are not signed in. Sign in under Settings, Accounts.`,
      other: (running: boolean, until?: string, replacing?: boolean) =>
        `${refusedStart(running, replacing)}: adehq could not choose an account.${startable(until)}`,
    },
    /** ADE-946: after a refusal of the plan, the account that only the person starts on. */
    startByHand: (account: string) =>
      `The agent can start on “${account}” if you choose this account by hand.`,
    /** ADE-631: without a plan, the client has accounts and none is the default. */
    noDefaultAccount:
      "No default account is selected. Choose an account for this launch or set a default under Settings → Accounts.",
    /** ADE-565: a project on pause, where only the person starts an agent. */
    paused: {
      refused:
        "The project is paused. The pause can be lifted on the owner's computer: Settings → Model selection.",
      starts: (line: string) => `The project is paused. ${line}`,
      noPlan:
        "The project is paused, so adehq starts no agent by itself. To start one anyway, choose an account.",
      /** Where no list of accounts is at hand. */
      noPlanHere: "The project is paused, so adehq starts no agent by itself.",
      planItem: "Automatic: the project is paused",
    },
    /** The refusal of a restart after a limit whose wait is over (ADE-484). */
    waitOver: "The agent is no longer waiting, no restart is needed.",
    /** Another program holds the store, and the core has given the press up (core-ipc.md 2.9). */
    storeHeld:
      "The adehq database is busy right now. Nothing has changed. Press again.",
    /** An answer to an agent whose stop has not ended in time (core-ipc.md 2.9). */
    answerUnheard:
      "The agent is still being stopped, so it did not get your answer. Press again later.",
    /** A switch while the core saves what was just chosen. */
    saving: "Saving…",
    unusableFix: {
      install: "How to install the program",
      missing: (path: string) => `There is no folder at ${path}`,
      moved:
        "If you moved the folder, add it at its new place and remove this entry.",
      addHome: "Add a folder",
      removeEntry: "Remove this entry",
    },
    errors: {
      core_unreachable: "The adehq core could not start or is not responding",
      connection_closed: "Lost connection to the adehq core",
      not_connected: "No connection to the adehq core",
      request_cut:
        "The connection was lost. It is not known whether adehq did this: check before you repeat it.",
      unsupported: "The core does not support this action yet",
      not_ready: "The core is still starting",
      store_unavailable: "The core store is unavailable",
      shutting_down: "The core is shutting down",
      invalid_argument: "The core rejected the input",
      not_found: "This item is no longer available",
      already_exists: "This project is already in the list",
      conflict: "The state changed. Try again.",
      timeout: "The core timed out",
      unavailable: "The required program is unavailable",
      internal: "Internal core error",
      os_error: "Operating system error",
      too_many_requests: "Too many requests at once",
      op_in_progress: "This operation is still in progress",
      interrupted: "The core restarted before the operation finished",
      role_running: "This role's agent is already running",
      single_agent_project: "This project supports one agent role",
      not_idle: "The agent did not confirm it was idle and is still running",
      not_resumable: "This session cannot be resumed right now",
      session_busy: "Another agent is using this session",
      role_tab: "Use the role's actions to manage this tab",
      no_account: "There is no registered account for this agent program",
      account_unusable: "This account is currently unavailable",
      key_unusable: "The key could not be used. Try again.",
      move_in_progress: "This role is already moving to another account",
      no_move_target: "This account cannot take the session now",
      metered_target: "Work on this account can cost money",
      move_not_supported: "This session cannot be moved now",
      client_not_installed: "The agent program is not installed",
      path_not_found: "Folder not found",
      projects_root_not_writable: "Cannot read and write to this folder",
      projects_root_inside_project: "Choose a folder outside the repository",
      path_outside_root: "Folder is outside the projects folder",
      path_unsupported: "adehq does not support this path",
      path_too_long: "Path is too long",
      not_a_repository: "Not a Git repository",
      not_main_worktree:
        "This is a worktree. Choose the repository's main checkout.",
      project_key_taken: "Another project uses this key",
      project_has_live_terminals: "This project has running terminals",
      repository_identity_mismatch:
        "This path now points to a different repository",
      worktree_identity_mismatch: "The worktree folder was replaced",
      base_not_found: "The worktree base branch was not found",
      base_moved: "The worktree base branch has moved",
      branch_exists: "This branch already exists. Choose another branch name.",
      branch_not_found: "Branch not found",
      branch_checked_out:
        "This branch is already checked out in another worktree",
      invalid_branch_name: "Git rejected the branch name",
      worktree_path_taken: "The worktree folder is already in use",
      worktree_is_main: "The main checkout cannot be removed",
      worktree_locked: "Git has locked this worktree",
      worktree_dirty: "The worktree has uncommitted changes or new files",
      worktree_has_ignored:
        "Deleting this worktree would remove its ignored files",
      worktree_has_holders: "This worktree has running terminals",
      worktree_has_survivors: "This worktree may still have running processes",
      branch_not_merged_or_pushed:
        "Deleting this branch would lose commits that were neither merged nor pushed",
      branch_not_merged:
        "The branch has not been merged into the default branch",
      external_needs_confirm:
        "Confirm before removing a worktree outside the projects folder",
      git_failed: "Git returned an error",
      scan_failed: "Could not read the folder",
      pairing_code_invalid: "The code did not match",
      capability_revoked: "This device was disconnected in adehq settings",
      unauthenticated: "The adehq core did not recognise this device",
      permission_denied:
        "This action is available only on the computer running adehq",
      folder_not_empty: "The folder is not empty",
      folder_taken: "A file or link is where the folder should be",
      registered_before: "This folder was an adehq project before",
      creation_in_progress: "Another new project is creating this folder",
      plan_changed: "The plan changed and needs a new approval",
      creation_cancelled: "The creation was cancelled",
      creation_finished: "The project is already created",
      creation_running: "The creation is still running",
    } as Partial<Record<string, string>>,
    /** A step that needs models of two makers, in a project with one (strictness.md 2). */
    oneMaker: {
      refused:
        "Needs an account from another provider: the code is reviewed by a model other than the one that wrote it",
      add: "Add account",
    },
    unknownError: (code: string) => `The core returned error ${code}`,
    unexpected: "Unexpected error",
  },

  handover: {
    program: {
      otherClient: (source: string, target: string) =>
        `${target} cannot continue the ${source} session. The new agent will receive the context in a file.`,
      clientMismatch: (program: string) =>
        `This account belongs to ${program}.`,
      cannotConfirmIdle: (program: string) =>
        `${program} does not report that the agent is paused`,
      unsupported: (program: string) =>
        `adehq cannot read data from ${program} yet`,
      notInstalled: (program: string) =>
        `the ${program} program is not installed`,
      noAccount: (program: string) => `there is no account for ${program}`,
    },
    menu: "Replace agent, model, or account…",
    menuWithoutAccount: "Replace agent or model…",
    menuSandbox: "Replace agent…",
    newSessionNote:
      "The new session will receive the previous session’s context.",
    title: "Replace agent",
    busy: "A handover is running. Wait for it to end or stop the agent.",
    disconnected: `No connection to ${appName}: wait until it is back.`,
    asking: "Answer the question below.",
    inputHeld: "Handover in progress: input is closed for now",
    client: "Agent program",
    now: "now",
    clientReasons: {
      notInstalled: "not installed",
      none: "no account",
      unusable: (label: string) => `account “${label}” is unavailable`,
      allUnusable: "accounts are unavailable",
      unknown: "could not check",
    },
    account: "Account",
    profile: {
      title: "Profile recovery",
      changed: "Profile folder changed",
      changedNext:
        "Review the folder and the affected account choices before deciding whether to register it.",
      missing: "Profile folder is missing",
      missingNext:
        "Restore the folder on the desktop or choose a different account.",
      notDirectory: "Profile path is not a folder",
      notDirectoryNext:
        "Restore the folder at that location on the desktop or choose a different account.",
      unreadable: "Access to the profile folder is denied",
      unreadableNext:
        "Check the folder permissions on the desktop or choose a different account.",
      unsupported: "Model discovery is unavailable for this account",
      unsupportedNext: "Use the default or enter a model ID manually.",
      auth: "Account sign-in required",
      authNext: "Check the sign-in in Accounts or choose a different account.",
      denied: "Model list access denied",
      deniedNext:
        "Check account access in Accounts or choose a different account.",
      desktop:
        "Open adehq on the computer where this profile is registered to review it.",
      upgrade:
        "Update adehq and its desktop core to a build that supports profile review, or choose a different account.",
      review: "Review profile",
      reviewing: "Checking the profile and account choices…",
      identity:
        "adehq cannot verify that this folder belongs to the previous account.",
      future:
        "Registering this folder creates a separate account for future use. Existing sessions, history, limits and permissions stay with the original account. Defaults, projects and roles keep their existing selections until you change them.",
      default: "Default for Codex",
      defaultAffected:
        "The default still points to the original account and needs review.",
      projects: "Affected projects",
      roles: "Affected roles",
      none: "None",
      cancel: "Cancel review",
      register: "Register for future use",
      registering: "Registering the folder…",
      expired: "This review expired. Review the profile again.",
      reviewAgain:
        "The profile or its account choices may have changed. Review the profile again.",
      reviewFailed:
        "Could not review the profile. Try again or choose a different account.",
      uncertain:
        "Could not confirm the result. Check Accounts before attempting another registration.",
      success: "Profile registered",
      select: "Select new account",
      waitingForAccount: "Waiting for the new account to appear in the list…",
      freshSession:
        "This registration is for future use. Start a new session to use it.",
      chooseAccount: "Select an available account for the replacement.",
      tryAccountOrRestoreFolder:
        "Try another account or restore the original profile folder on the computer.",
      restoreFolder:
        "Restore the original profile folder on the computer where the account is registered.",
      attention: "Needs attention",
      chooseRegistration: "Choose the new registration in the account field.",
      reviewFor: (label: string) => `Original registration “${label}”.`,
      registered: (label: string) =>
        `“${label}” is ready to select in this draft.`,
    },
    pickAccount: "Choose an account",
    defaultAccount: (label: string | null) =>
      label ? `Default · ${label}` : "Default",
    context: "Context",
    resume: "Continue this session",
    fresh: "New session with the context handed over",
    when: "When",
    wait: "Wait for a pause",
    waitLimit: "up to 10 minutes",
    stopNow: "Stop and apply now",
    note: "Agent's note",
    askNote: "Ask the agent to write a note before it stops",
    noteWaiting: `${appName} is still checking whether a note can be asked for.`,
    noteFailed:
      "Could not check whether a note can be asked for: press “Ask again”.",
    confirmFirst: "Show what the new agent gets before it starts",
    ownerNote: "Anything else to pass on",
    ownerCount: (count: number, max: number) =>
      `${numbers.format(count)} of ${numbers.format(max)}`,
    receives: "What the new agent gets",
    estimate: "Estimate: built before the stop and without the note",
    stays: "The context stays in the session",
    loading: "Building…",
    estimating: `${appName} is still gathering what the new agent gets.`,
    previewFailed: "Could not gather what the new agent gets. Ask again.",
    estimateFailed: `Replacing waits until ${appName} gathers what the new agent gets: ask again.`,
    retryEstimate: "Ask again",
    show: "Show",
    back: "Back",
    packTitle: "Files for the new agent",
    packUnreadable: "The files could not be read.",
    packGone: `These files are gone: ${appName} keeps a role's last three handovers.`,
    submit: "Replace",
    lines: {
      cache:
        "The first answer on the new model rereads the whole conversation without the cache",
      unchecked: (client: string) =>
        `A model change on a continued session is not verified for ${client}`,
      move: "The session moves to the other account, as a move does",
      moveChecked:
        "The account was checked against stored data; the check repeats before the move",
      interrupts: "The agent's current step will be interrupted",
      noteCost:
        "Takes one answer of the agent on the current account, up to 5 minutes",
      noteOff: "Without a note the new agent gets the end of the conversation.",
      thin: "The new agent gets only the branch and the instructions: there is no task and no conversation. Describe the task in the field below.",
    },
    resumeReasons: {
      pending: "The agent has not confirmed its session yet.",
      unverified: "The session is not confirmed.",
      missing: "The session file is unavailable.",
      lease_held: `This conversation cannot be continued yet: it is open in a terminal, or ${appName} has not yet confirmed that the agent's previous process ended.`,
      other_client:
        "A session from another program cannot be continued. The new agent will receive the context in a file.",
      not_found: "The account was not found.",
      client_mismatch: "This account belongs to a different agent program.",
      same_account: "This is the same account.",
      plain_home:
        "The current or the chosen account keeps its sessions in its own folder: the session cannot move.",
      client_not_yet:
        "The session can continue on another account only from the agent's tab, once the limit is reached.",
      move_in_progress: "This session is already moving.",
      history_conflict:
        "The chosen account already has a session with the same id.",
      one_account: "Antigravity has one account.",
      home: "The chosen account's folder is unavailable.",
      signed_out: "The chosen account is signed out.",
      left_on_limit:
        "The role already left this account at its limit, and the limit has not reset yet.",
      metered: "Work on this account can cost money.",
      reading_full: "The chosen account has no limit left.",
      ceiling_reached: "The chosen account reached its ceiling.",
      share_reached: "The project used up its limit on this account.",
      overflow_maximum_exceeded:
        "The chosen account exceeded its overflow maximum.",
      account_held: "The chosen account is on hold.",
      unknown: "The session cannot be continued now.",
    } satisfies Record<Common_AdapterHandoverResumeReason | "unknown", string>,
    noteReasons: {
      not_requested: "you did not ask for it",
      no_note_transport: "the agent cannot receive a note request",
      not_running: "the agent is not running",
      unverified: "the session is not confirmed",
      client_cannot_confirm_idle:
        "the agent program does not report that the agent is paused",
      not_idle: "the agent is working now",
      draft_possible: "the terminal may hold an unfinished reply",
      not_submitted: "the request did not reach the agent",
      tool_requested: "the agent asked for an action",
      error: "the agent answered with an error",
      exited: "the agent exited",
      no_marker: "the reply came without the note marker",
      too_long: "the note is too long",
      empty: "the note is empty",
      timeout: "the agent did not send it within 5 minutes",
      not_kept: "the note could not be kept",
      unknown: "the reason is unknown",
    } satisfies Record<Common_AdapterHandoverNoteReason | "unknown", string>,
    unavailable: {
      session_pending: "the session is not confirmed yet",
      session_unverified: "the session is not confirmed",
      unsupported_client: "adehq cannot read data from the agent program yet",
      file_missing: "the session file is missing",
      file_unreadable: "the session file cannot be read",
      no_mailbox: "there is no role mail yet",
      git_failed: "Git did not answer",
      timeout: "reading took too long",
      unreadable: "cannot be read",
      unknown: "no data",
    } satisfies Record<Common_AdapterHandoverUnavailable | "unknown", string>,
    rows: {
      task: "Task",
      taskSource: {
        task_record: "from the role's task",
        role_brief: "from the role's brief",
        previous_pack: "from the previous handover",
        first_message: "from the session's first message",
      } satisfies Record<Common_AdapterHandoverTaskSource, string>,
      taskMissing: "not found: the new agent will ask you",
      cut: "cut",
      worktree: "Branch state",
      branch: (detail: Common_AdapterHandoverWorktreeDetail) => {
        const operations = {
          merge: "merge",
          rebase: "rebase",
          cherry_pick: "cherry-pick",
        };
        const changes = [
          detail.staged ? `${numbers.format(detail.staged)} staged` : "",
          detail.unstaged ? `${numbers.format(detail.unstaged)} changed` : "",
          detail.conflicted
            ? `${numbers.format(detail.conflicted)} conflicted`
            : "",
          detail.untracked ? `${numbers.format(detail.untracked)} new` : "",
        ].filter(Boolean);
        return [
          detail.branch ?? "branch unknown",
          detail.ahead_of_default
            ? `${counted(detail.ahead_of_default, {
                one: "commit",
                few: "commits",
                many: "commits",
                other: "commits",
              })} ahead of ${detail.default_branch}`
            : `no commits ahead of ${detail.default_branch}`,
          changes.length ? changes.join(", ") : "no uncommitted changes",
          detail.operation ? `${operations[detail.operation]} in progress` : "",
        ]
          .filter(Boolean)
          .join(" · ");
      },
      unavailable: (reason: string) => `unavailable: ${reason}`,
      note: "Agent's note",
      noteRequested: "will be asked for",
      noNote: (reason: string) => `none: ${reason}.`,
      excerpt: (turns: number) =>
        `End of the conversation: ${counted(turns, {
          one: "turn",
          few: "turns",
          many: "turns",
          other: "turns",
        })}`,
      noExcerpt: (reason: string) => `No end of the conversation: ${reason}.`,
      emptyExcerpt: "the conversation is empty",
      instructions: "Project instructions",
      files: (count: number) =>
        counted(count, {
          one: "file",
          few: "files",
          many: "files",
          other: "files",
        }),
      none: "none",
      fileState: {
        copied: "copied",
        cut: "copied, cut",
      },
      listed: {
        personal: "personal file, not passed on",
        untracked: "not in Git",
        ignored: "ignored by Git",
        link: "a link",
        outside_repository: "outside the repository",
        subfolder: "in a subfolder, only named",
        over_limit: "did not fit, only named",
        unknown: "only named",
      } satisfies Record<
        | NonNullable<Common_AdapterHandoverInstructionFile["reason"]>
        | "unknown",
        string
      >,
      messages: "Role messages",
      noMailbox: "there is no role mail yet",
      messageCount: (count: number) =>
        count
          ? counted(count, {
              one: "message",
              few: "messages",
              many: "messages",
              other: "messages",
            })
          : "none",
      sessions: "Earlier sessions",
    },
    step: {
      waiting: "Waiting for the agent to pause…",
      left: (time: string) => `${time} left`,
      note: "The agent is writing its note…",
      of: (elapsed: string, total: string) => `${elapsed} of ${total}`,
      stopping: "Stopping the agent…",
      building: "Building the context…",
      starting: (client: string) => `Starting ${client}…`,
    },
    phases: {
      waiting_idle: "waiting for a pause",
      requesting_note: "the agent's note",
      stopping: "stopping the agent",
      building: "building the context",
      confirming: "the check before the start",
      starting: "starting the new agent",
      done: "done",
      failed: "failure",
      cancelled: "cancelled",
    } satisfies Record<Common_AdapterHandoverPhase, string>,
    confirm: {
      ready: (size: string, client: string) =>
        `What the new agent gets is ready: ${size}. Check it before ${client} starts.`,
      review: "Check and start",
      title: (client: string) => `Files for ${client}`,
      goesTo: (vendor: string) =>
        `It goes to ${vendor} with the new agent's first message`,
      goesToServer: (address: string, model: string) =>
        `It goes to your server ${address}, model ${model}, with the new agent's first message`,
      start: (client: string) => `Start ${client}`,
      cancel: "Cancel the handover",
      rebuild: "Build again",
      changed:
        "The files changed after they were built. Build them again and check them once more.",
      rebuilt: `The files changed, and ${appName} built them again. Check them once more.`,
    },
    result: {
      done: (names: readonly string[], more: number, size: string) => {
        const listed =
          more > 0
            ? `${names.join(", ")} and ${numbers.format(more)} more`
            : names.length > 1
              ? `${names.slice(0, -1).join(", ")} and ${names.at(-1)}`
              : (names[0] ?? "");
        return listed
          ? `Handed over: ${listed} (${size})`
          : `Handed over: ${size}`;
      },
      parts: {
        task: "the task",
        worktree: "the branch state",
        note: "the agent's note",
        transcript: "the end of the conversation",
        instructions: "the project's instructions",
        messages: "the role's messages",
        sessions: "the earlier sessions",
        owner_note: "your text",
        role: "the role's description",
        header: "the handover details",
      } satisfies Record<Common_AdapterHandoverPart["kind"], string>,
      accepted: "The new agent took over",
      noNote: (reason: string, excerpt: boolean) =>
        excerpt
          ? `No note: ${reason}; the end of the conversation was passed on`
          : `No note: ${reason}`,
      passed: "What was handed over",
      dismiss: "Hide the handover result",
      notIdle:
        "The agent did not pause within 10 minutes and keeps working. Nothing changed.",
      failed: (phase: string, reason: string) =>
        `The handover failed at “${phase}”: ${reason}.`,
      failedUnknown: "The handover failed.",
      stoppedNone: "The agent is stopped, and no new one started",
      outgoingRuns: "The previous agent keeps working.",
      incomingRuns: "The new agent is working.",
      cancelled:
        "Handover cancelled: the agent is stopped, and no new one started",
    },
    failure: {
      stopTimeout: "the agent did not stop in time",
      buildTimeout: "the context was not built in time",
      timeout: "time ran out",
      codes: {
        interrupted: "the handover was interrupted",
        not_idle: "the agent did not pause in time",
        internal: `an internal error of ${appName}`,
        conflict: "the role changed meanwhile",
        client_not_installed: "the agent program is not installed",
        no_account: "there is no account for the agent program",
        account_unusable: "the account cannot be used",
        spawn_failed: "the new agent did not start",
        core_unreachable: `${appName} did not answer`,
        connection_closed: `the connection to ${appName} dropped`,
        not_connected: `there was no connection to ${appName}`,
        unsupported: `this version of ${appName} cannot do that`,
        not_ready: `${appName} was still starting`,
        store_unavailable: `${appName}'s data was unavailable`,
        shutting_down: `${appName} was restarting`,
        invalid_argument: `${appName} did not accept the handover's data`,
        unauthenticated: `${appName} did not recognise this device`,
      } as Partial<Record<string, string>>,
      unknown: (code: string) => `${appName} answered with error ${code}`,
    },
    vendors: {
      claude_code: "Anthropic",
      codex: "OpenAI",
      qwen_code: "Alibaba Cloud",
      antigravity: "Google",
      open_code2: "OpenCode",
    } satisfies Record<Common_AccountClient, string>,
    errors: {
      handingOver: "A handover is running: wait for it to end.",
      notIgnored:
        "Git in this repository does not ignore the .adehq folder, so the files for the new agent could end up in a commit. The handover did not start.",
      notConfirming: "The handover no longer waits for a check.",
      shared: {
        core_unreachable: `${appName} is not answering. Try again in a minute.`,
        connection_closed: `The connection to ${appName} dropped. Try again once it is back.`,
        not_connected: `No connection to ${appName}. Try again once it is back.`,
        unsupported: `This version of ${appName} cannot do that.`,
        not_ready: `${appName} is still starting. Try again in a minute.`,
        store_unavailable: `${appName}'s data is unavailable right now. Try again later.`,
        shutting_down: `${appName} is restarting. Try again in a minute.`,
        invalid_argument: `${appName} did not accept this data.`,
        timeout: `${appName} did not answer in time. Try again.`,
        internal: `An internal error of ${appName}.`,
        interrupted: `An ${appName} restart interrupted this. Try again.`,
        unauthenticated: `${appName} did not recognise this device.`,
      } as Partial<Record<string, string>>,
      unknown: (code: string) => `${appName} answered with error ${code}.`,
    },
    size: (bytes: number) =>
      bytes < 1024
        ? `${numbers.format(bytes)} B`
        : bytes < 1024 ** 2
          ? `${gigabytes.format(bytes / 1024)} KB`
          : `${gigabytes.format(bytes / 1024 ** 2)} MB`,
  },

  modelPicker: {
    savedListUnavailable:
      "Choose another model if this one no longer works on the account.",
    details: "Details",
    search: "Name or version",
    noMatches: "No matching models",
    latestVersion: (family: string, model: string) =>
      `${family}, always latest (now ${model})`,
    earlierVersions: "Earlier versions",
    hideEarlier: "Hide earlier versions",
    opusHint: "Stronger, uses up the limit faster.",
    effortHint: "Higher effort takes longer and uses more of your limit.",
    ultracodeHint: "Claude Code’s extra-high effort mode.",
    signIn: "Sign in to see this account’s models.",
    accessDenied:
      "This account can’t read the model list. Choose another account.",
    refreshFailedFrom: (time: string) =>
      `Could not refresh the list of models, showing the one from ${time}`,
    model: "Model",
    effort: "Effort",
    default: "Default",
    namedDefault: (model: string) => `Default · ${model}`,
    defaultFromAccount: (account: string) => `from the settings of ${account}`,
    defaultFromProject: "from the project settings",
    defaultFromEnvironment: "from the launch environment",
    defaultAccountSentence: (model: string, account: string) =>
      `${model}, from the settings of the account “${account}”.`,
    defaultProjectSentence: (model: string) =>
      `${model}, from the project's settings.`,
    launchOrderDefault: "The default model may differ on another account.",
    defaultModelAndEffort: "Default model and effort",
    other: "Other model…",
    notListed:
      "Missing from this account’s model list. Choose another model or account.",
    custom: "Model ID",
    /** The line under an identifier typed where no list exists (ADE-817). */
    identifierForm:
      "Provider and model with a slash, for example anthropic/claude-sonnet-5-6.",
    samePrice: "Same price",
    free: "Free",
    paid: "Paid, default is free",
    priceDifference: (higher: boolean, factor: number) =>
      factor < 1.5
        ? higher
          ? "Slightly more expensive"
          : "Slightly cheaper"
        : `${Math.round(factor)} times ${higher ? "more expensive" : "cheaper"}`,
    outputRate: (usd: number) =>
      `${usd.toLocaleString("en-US", { style: "currency", currency: "USD", minimumFractionDigits: 0, maximumFractionDigits: 6 })} per 1M output tokens`,
    configured: (program: string | undefined) =>
      `From ${program ?? "the agent program’s"} settings`,
    cached: (program: string | undefined) =>
      `From the ${program ?? "agent program"} cache`,
    provider: "From the model provider",
    client: (program: string | undefined) =>
      `From ${program ?? "the agent program"}`,
    documented:
      "Names from Claude Code's documentation: each stands for the newest model",
    organization: "The organization sets the models for this account",
    unavailable: "Model list unavailable",
    fallback: "Use Default or enter a model ID.",
    refresh: "Refresh",
    refreshing: "Refreshing…",
    refreshed: "Model list refreshed",
    refreshFailed: "Could not refresh the model list",
    tryLater: "Refresh requested recently. Try again shortly.",
    offline: "Offline · showing the last model list",
    levels: {
      none: "None",
      low: "Low",
      medium: "Medium",
      high: "High",
      xhigh: "Extra high",
      max: "Maximum",
      persistent: "Persistent",
      ultra: "Ultra",
      ultracode: "Ultracode",
    },
  },
  refusedStart: {
    start: (who: string) => `"${who}" asked to start this agent`,
    relaunch: (who: string) => `"${who}" asked to restart this agent`,
    lead: (who: string) => `"${who}" asked to make this agent the lead`,
    newRole: (role: string) => `This agent asked to start "${role}"`,
    until: (account: string, reset: string) =>
      `, but the account "${account}" has reached its limit. It resets ${moment(reset)}.`,
    undated: (account: string) =>
      `, but the account "${account}" has reached its limit, and the reset time is unknown.`,
    unknown: (account: string) =>
      `, but adehq could not check the limit of the account "${account}".`,
    byPerson: "You can start it yourself.",
    running: "The current one keeps working.",
    ready: "The limit has reset, you can start the agent.",
    readyNewRole: (role: string) =>
      `The limit has reset, you can start "${role}".`,
    gotIt: "Got it",
    open: "Open the agent",
    actionError: "Could not update the refused start.",
  },
  terminal: {
    ownerAttachments: {
      attach: "Attach",
      attachFile: "Attach file",
      photos: "Photos",
      camera: "Camera",
      files: "Files",
      retry: "Try again",
      connectionLost: "Connection lost",
      restarted: "The agent was restarted. Attach the file again",
      tooMany: "No more than 8 files at a time",
      otherTab:
        "Another agent's tab still has an attachment. Insert or remove it there, then try again.",
      photoLarge: "The photo exceeds 10 MB",
      fileLarge: "The file exceeds 32 MB",
      totalLarge: "The files exceed 64 MB in total",
      photoFormat: "Could not open the photo. Choose JPEG or PNG",
      imageUnsupported: "This model cannot see images",
      imageFormat: "This photo format can be shared as a file path",
      insert: "Insert in the draft",
      insertPath: "Insert file path",
      copyPath: "Copy file path",
      copied: "File path copied",
      copyFailed: "Select the path to copy it",
      progress: "Attachment upload",
      cancel: "Remove attachment",
      writing: "Inserting in the draft…",
      inserted:
        "Attachment added to the input line. Send your message to the agent",
      uncertain: "Check the draft. The attachment may have been inserted",
      refused: "This terminal cannot accept the attachment right now",
      storage: "Cannot save attachments in this checkout",
      inProgress: "Finish or cancel the current selection first",
      dropToAttach: "Drop to attach",
      folder: "A folder cannot be attached",
      unreadable: "Could not read the file",
    },
    changingRole: "Updating the agent session…",
    startingRole: "Starting the agent…",
    startLate:
      "The start is still being prepared and goes on by itself. No need to press again.",
    role: {
      title: "Agent",
      resume: "Resume",
      restartSession: "Restart the same session",
      newSession: "Restart with a new session",
      start: "Start",
      startFreshAfterRecovery: "Start with a new session",
      changeClient: "Switch program",
      limitLine: (account: string | null, reset: string | null) =>
        `${account ? `Account “${account}”` : "The account"} reached its limit${reset ? `. It resets ${at(reset)}` : ""}.`,
      /** The role's state while its limit has reset and it stands (ADE-529). */
      limitWasReset: "Limit reset",
      /** The limit has reset and the agent stands (docs/contracts/recovery.md). */
      limitPayer: (account: string | null, room: boolean) =>
        `The limit of ${account ? `account “${account}”` : "the account"} ${room ? "has room again" : "has reset"}.`,
      limitReset: (account: string | null, restart: boolean) =>
        `The limit of ${account ? `account “${account}”` : "the account"} has reset, but the agent has not gone on yet. ${restart ? "Write to it or press “Restart and go on”." : "Write to it."}`,
      /** The same where the account shows room and no announced reset is over (ADE-987). */
      limitRoom: (account: string | null, restart: boolean) =>
        `The limit of ${account ? `account “${account}”` : "the account"} has room again, but the agent has not gone on yet. ${restart ? "Write to it or press “Restart and go on”." : "Write to it."}`,
      /** adehq went on for such room once, and the limit refused again. */
      limitRefusedAgain: (restart: boolean) =>
        `The limit refused again although the account shows room. ${restart ? "Write to the agent or press “Restart and go on”." : "Write to the agent."}`,
      limitHasRoom: "The limit has room again",
      limitRefused: "The limit refused again",
      notRestarted: (reason: string) =>
        `adehq did not restart it by itself: ${reason}.`,
      goOn: "Restart and go on",
      goOnWarning:
        "The session stays the same. An unsent draft, queued messages and the agent's background commands will be lost.",
      unsentHoldsMove:
        "There may be unsent text in the terminal. The account changes by itself once you send it.",
      limitStartRefused:
        "Starting on this account is refused for now: switch accounts.",
      closeOptions: "Close options",
      stop: "Stop",
      stopNow: "Stop now",
      returnStopPending: "Stop pending",
      /** The payer changed while the agent worked (docs/contracts/accounts.md 1.7). */
      lettersHeld: {
        program: "The agent's program",
        byKey: (program: string) =>
          `${program} reports an API key: work may be billed to it, not to the subscription.`,
        // A key in the settings is no proof that it pays.
        byNamedKey:
          "The settings name an API key: work may be billed to it, not to the subscription.",
        byToken:
          "The subscription is not confirmed: the program signed in with a token, and adehq cannot see who pays for it.",
        unanswered: (program: string) =>
          `${program} does not say who is signed in. adehq will ask again.`,
        wait: "Letters and events for the agent are waiting.",
        signedOut: {
          nobody: (program: string) =>
            `Nobody is signed in to the ${program} account. Letters and events for the agent wait until you sign in.`,
          expired: (program: string) =>
            `The sign-in to the ${program} account has expired. Letters and events for the agent wait until you sign in.`,
        },
        ownCommand:
          "The agent's background command is still running; it may go on by itself after it.",
        ownWork:
          "The agent's background work is still running; it may go on by itself after it.",
        goOn: "Go on anyway",
        going: "Going on…",
        failed: "That did not work, press again.",
      },
      returnStopWarning: "Stopping now can discard a draft or a queued prompt.",
      onSpare: (reason: string) => `Still on the spare account: ${reason}.`,
      returnDelay: {
        working: "the agent is still working",
        unfinished_task: "the agent has an unfinished task",
        unsent: "there is unsent text in the input",
        noReading: (account: string) =>
          `no fresh reading of free limit on “${account}” yet`,
        noRoom: (account: string, until?: string) =>
          `no room on “${account}” again${until ? `, resets ${moment(until)}` : ""}`,
        held: (account: string, until?: string) =>
          `account “${account}” is on hold${until ? ` until ${moment(until)}` : ""}`,
        billing: (account: string) =>
          `starting on “${account}” has not been verified to be free of extra charges`,
        signIn: (account: string) => `sign-in is needed on “${account}”`,
        home: (account: string) =>
          `the folder for account “${account}” is unavailable`,
        leftOnLimit: (account: string) =>
          `the limit on “${account}” has not reset yet`,
        codexTrust: (account: string) =>
          `Codex on “${account}” has not approved adehq's hooks yet`,
        slowed: (account: string) =>
          `“${account}” is close to its limit, and the rest is kept`,
        overloaded: (account: string) =>
          `the provider's model on “${account}” is overloaded right now`,
        retry: (account: string) =>
          `adehq will check again whether it can return to “${account}”`,
      },
      /** A role that should hear the team and has no open wait (docs/contracts/tasks.md 9.2). */
      deaf: "does not hear messages",
      /** Under that mark in the role's own tab: what to do. */
      /** Nobody has to act: a worker, of whose letters the dispatcher or the PM is told. */
      deafIdle:
        "The agent is not listening for messages now. If a message stays unread, adehq will show it here.",
      unreadMail: "Unread mail",
      mailResumeRefusal: {
        room: "adehq stopped the agent so it could read its letters but did not start it again: the account has no room left or the project's threshold is reached.",
        payer:
          "adehq stopped the agent so it could read its letters but did not start it again: it could not confirm that the subscription pays.",
        start:
          "adehq stopped the agent so it could read its letters but could not start it again.",
      },
      unreadWaitMark: (count: number) =>
        `has not read ${numbers.format(count)} ${count === 1 ? "message" : "messages"}`,
      /** The mark by a role's name; its label names what is counted. */
      unreadMailCount: (count: number) =>
        counted(count, {
          one: "unread",
          few: "unread",
          many: "unread",
          other: "unread",
        }),
      unreadMailLabel: (count: number) =>
        counted(count, {
          one: "unread message",
          few: "unread messages",
          many: "unread messages",
          other: "unread messages",
        }),
      remove: "Remove role",
      more: "More actions",
      details: "About the agent",
      viewChanges: "View changes",
      dialog: "Dialogue",
      cancel: "Cancel",
      account: "Account",
      model: "Model",
      effort: "Effort",
      limit: "Limit",
      usage: "Tokens this run",
      usageIncomplete: "Usage incomplete",
      unknown: "No data",
      dash: "—",
      default: "Default",
      limitReached: "Reached",
      /** Always after its label "Limit". */
      limitUnknown: "unknown",
      limitUnread: `The limit is unknown: ${appName} could not connect its status line to Claude Code, and limit readings come through it.`,
      lost: "Interrupted",
      starting: "The agent is starting.",
      stopped: "The agent has stopped.",
      busy: "Wait for the current operation.",
      disconnected: "The core is disconnected.",
      /** Once above the greyed items of the agent's menu (ADE-483). */
      menuBusy: {
        disconnected:
          "The core is disconnected. These actions will be available once it reconnects.",
        busy: "Another operation is running. These actions will be available when it finishes.",
        handover:
          "The agent is being handed over. These actions will be available when that ends or you stop the agent.",
        starting:
          "The agent is starting. These actions will be available once it has started.",
      },
      pending: "The agent has yet to confirm the session.",
      unverified: "The session is unverified.",
      codexResumeUnavailable: "Resume is not available for Codex roles yet.",
      missing: "The session file is unavailable.",
      notWritten:
        "The session is not saved yet: Claude Code writes it after the first message.",
      leaseHeld: `The session is held. ${appName} has not yet confirmed that the agent's previous process exited.`,
      removeConfirm:
        "Remove the role and close its tab? The agent will keep its session history.",
      removeConfirmFor: (program: string) =>
        `Remove the role and close its tab? ${program} will keep the session history.`,
      lastPm: "The team will be left without a PM.",
      confirmRunning: "Interrupt the working agent?",
      restartedMeanwhile:
        "The agent was restarted while the question was open. Nothing was sent.",
      confirmDetail: (action: string) =>
        `“${action}” stops the agent and cuts off its current reply.`,
      confirmYes: (action: string) => `Yes, ${action.toLocaleLowerCase("en")}`,
      secondRole: "Add an agent",
      moveAction: "Move to another account",
      /** `stop`: the board's reason, where it was no limit; so in the next ones. */
      moveBlocked: (role: string, stop = "limit reached") =>
        `${role}: ${stop}. ${noMoveTarget}`,
      moveNowhere: noMoveTarget,
      moveTriesAgain: (role: string, until: string, stop = "limit reached") =>
        `${role}: ${stop}, ${appName} will try again after ${moment(until)}`,
      /** A reason of the board as a sentence of its own; the limit without one. */
      sentence: (stop = "limit reached") => `${capitalized(stop)}.`,
      moveKeepsReserve: (account: string, until: string) =>
        `Account “${account}” is keeping its reserve; ${appName} will try to move the agent there after ${moment(until)}.`,
      /** The client of the account it would go to did not say who is signed in. */
      moveAsksAgain: (program: string, until: string) =>
        `${program} did not say who is signed in. ${appName} will ask again ${at(until)}.`,
      moveUnanswered: (program: string) =>
        `The agent did not move to another account: ${program} did not say who is signed in there. Start the agent yourself.`,
      /** Nobody learned its limits within an hour after its reserve. */
      moveLimitsUnknown: (account: string) =>
        `${appName} will not go on by itself: the limits of “${account}” are unknown. Start the agent yourself.`,
      moveHeld: (role: string, until: string) =>
        `${role} cannot continue: the account is on hold until ${moment(until)}.`,
      moveHoldEnded: (role: string) =>
        `${role}: the account's hold has ended, start the agent again`,
      moveOverloaded: (role: string, until: string) =>
        `${role} cannot continue: the provider's model is overloaded right now. ${appName} will try again ${at(until)}.`,
      moveStartAgain: (role: string) => `${role}: start the agent again`,
      moveTo: "Account",
      moveClaudeCopy: (account: string) =>
        `Claude will copy this conversation to ${account}. Its whole history and the files Claude has read will be visible there.`,
      chooseCopyAccount: (account: string) =>
        `To continue on ${account}, choose it yourself in Replace agent.`,
      moveCopyApproval: (account: string) =>
        `The move is waiting for you: allow ${account} to receive this conversation`,
      copyQuestion:
        "Claude needs your answer about continuing this conversation.",
      copyDeliveryUnconfirmed:
        "Check whether Claude received the message in the copied conversation.",
      continueOwnershipCopy: "Continue this conversation",
      ownershipCopyLastMessage: (time: string) =>
        `Last message ${moment(time)}`,
      moveUnsentLoss: "Any unsent text left in the terminal will be lost.",
      moveBillingWarning: `${appName} could not verify subscription billing. This move may incur API charges.`,
      /** ADE-665: the core refused to say; “Retry” stands beside it. */
      moveBillingUnread:
        "Could not check how this account is billed. This move may incur API charges.",
      moveBillingChanged:
        "The move did not start: subscription billing is no longer verified. To move anyway, press Move again.",
      moveApply: "Move",
      moveClient: (program: string) =>
        `Moving sessions in ${program} is not available yet.`,
      moveNotAtLimit:
        "The session can move only once it has stopped at its limit.",
      moveMenu: "Move session to another account…",
      accountNote: "The conversation will continue where it left off.",
      moveJustReached:
        "The limit has only just been used up. It can be moved in a few seconds.",
      moveUnproven: `It cannot be moved now: ${appName} does not see that the agent has ended its turn. Open the terminal: it shows whether Claude Code goes on by itself after the limit resets.`,
      moveNoTarget: "No other account without charges beyond the limit.",
      moveSignedOut:
        "No other account can take this session yet: sign in to one of those without extra charges first.",
      /** For a session of Codex or Qwen Code. */
      moveFromPlainHome: `This session cannot move: its account was not created in ${appName} and keeps its sessions in its own folder.`,
      moveOnlyCreated: `No other account can take this session: it moves only between accounts created in ${appName}.`,
      movePlainHome: `The session cannot move: one of the two accounts keeps its sessions in its own folder, as an account not created in ${appName} does. To change the account, replace the agent: a new session gets the context.`,
      moveCodexTrustPending: `The session cannot move yet: Codex has not approved ${appName}'s hooks in that account. Start an agent on that account, trust the hooks when Codex asks, then retry. If Codex does not ask, update it to 0.178 or later, or turn the hooks on with /hooks.`,
      moveSkipped: {
        home: "This account's folder is not available.",
        signed_out: "This account is signed out.",
        left_on_limit:
          "This role already left this account at its limit, and the limit has not reset yet.",
        reading_full: "This account has no limit left.",
        reading_unknown: "Could not tell how much limit this account has left.",
        metered: "Work on this account can cost money.",
      } as Partial<Record<string, string>>,
      autoMoveSkipped: {
        billing_route_unknown: "Subscription billing could not be verified.",
        codex_trust_pending: `Codex has not approved ${appName}'s hooks in this account. Start an agent in it and trust the hooks when Codex asks.`,
        account_held: "This account is on hold.",
        slowed: "This account is close to its limit, and the rest is kept.",
        model_overloaded:
          "The provider's model for this account is overloaded right now.",
        unavailable: "This account is unavailable for the move.",
      } as Partial<Record<string, string>>,
      moveSkippedHeld: (until: string) =>
        `This account is on hold until ${moment(until)}.`,
      /** ADE-985: the person's move to an account the role left, after asking it. */
      moveLeftNoRoom: (until?: string) =>
        `The role left this account at its limit. ${appName} has just checked: the limit has no room yet.${until ? ` It resets ${moment(until)}.` : ""}`,
      moveLeftNoAnswer: (until?: string) =>
        `The role left this account at its limit. ${appName} has just asked the account but got no full answer.${until ? ` It resets ${moment(until)}.` : ""}`,
      moveSkippedSlowed: (until: string) =>
        `This account is close to its limit, and the rest is kept until ${moment(until)}.`,
      moveSkippedOverloaded: (until: string) =>
        `The provider's model for this account is overloaded right now. ${appName} will try again ${at(until)}.`,
      moving: "Input to the terminal is closed while the move runs.",
      moveStep: {
        waiting_turn_end: "Moving: waiting for the end of the turn",
        stopping: "Moving: stopping the agent",
        preparing: "Moving: copying the session history",
        starting: "Moving: starting on the new account",
        verifying: "Moving: checking the session",
        rolling_back: "The move failed: returning to the previous account",
      } as Partial<Record<string, string>>,
      movePreparingShared: "Moving: checking the shared session history",
      moveDone: (label: string) => `The session moved to "${label}".`,
      moveRolledBack:
        "The move failed and the session is back on the previous account.",
      moveBillingReturned:
        "The move was cancelled: subscription billing was no longer verified right before the start. The agent is back on the previous account.",
      moveOldLost:
        "The move failed and the session did not come back on the previous account either. Start it with Continue.",
      moveInterrupted: "The move was interrupted.",
      moveFailed:
        "The move failed and the agent is stopped. Start it with Continue.",
      idle: roleState.idle,
      /** ADE-266: running, its session not linked before the first message. */
      firstMessage: "Waiting for the first message",
      /** The turn is over, and work of the agent's own goes on (tasks.md 9.2). */
      background: {
        command: "Waiting for its background command",
        commandFor: (minutes: number) =>
          `Waiting for its background command, ${numbers.format(minutes)} min`,
        unknown: "Background work is running",
      },
      /** ADE-413: the consequence first, then the cause, then what to do. */
      hookStatus: {
        chip: "Work not visible",
        reported: (time: string | null) =>
          time ? `Session confirmed ${at(time)}` : "Session confirmed",
        offInSettings: `${appName} cannot see what the agent is doing: hooks are off in Claude Code's settings. Turn them on and restart the agent.`,
        off: (client: string) =>
          `${appName} cannot see what the agent is doing: ${client} runs without the ${appName} hooks. Check the ${client} settings and restart the agent.`,
        tooOld: (client: string) =>
          `${appName} cannot see what the agent is doing: the ${client} version is too old or unknown. Update ${client} and restart the agent.`,
        /** The refusal of a resume: the update alone does not help that session. */
        tooOldToResume: (client: string) =>
          `The session was not resumed: the ${client} version is too old or unknown. Update ${client} and start a new session.`,
        /** The same for a client whose session goes on after the update. */
        tooOldUntilUpdated: (client: string) =>
          `The session was not resumed: the ${client} version is too old or unknown. Update ${client} and try again.`,
        offToResume: (client: string) =>
          `The session was not resumed: hooks are switched off in the ${client} settings, and without them ${appName} cannot see what the agent does. Switch them on and try again.`,
        beforeStart: `At the start Codex will ask about ${appName}'s hooks: trust them, and ${appName} will see what the agent is doing and when it waits for you.`,
        asks: `The agent waits for your answer: Codex asks whether to trust ${appName}'s hooks. Answer in the agent's tab: through the hooks ${appName} sees what the agent is doing.`,
        asksShort: `Answer Codex about ${appName}'s hooks`,
        notApproved: `${appName} cannot see what the agent is doing: Codex has not approved ${appName}'s hooks. Type /hooks in the agent's terminal, then turn the hooks on and trust them. If you have already sent a message, start a new session after that. If ${appName}'s hooks are not in the list, update Codex to 0.178 or later and restart the agent.`,
        notRecognised: `${appName} cannot see what the agent is doing: it could not tell which Codex is running. Install Codex from the official site or through npm and restart the agent.`,
        unmatched: `${appName} cannot see what the agent is doing: the agent reports another session, not the one ${appName} started. Restart it with a new session.`,
        silent: `${appName} cannot see what the agent is doing: it has not reported yet. Check its tab.`,
        causes: "Possible causes",
        causeList: (client: string) => [
          "The agent waits for an answer in the folder trust dialog.",
          `Your organisation's rules or ${client} settings that ${appName} cannot read block the reports.`,
          "The command that carries the agent's reports did not start.",
        ],
      },
      /** ADE-266 B2: the Dialogue's notice in short, while the state is unknown. */
      blocked: {
        missing: "Codex hooks missing",
        approval_needed: "Hooks not approved",
        unreadable: "Hooks not checked",
        launch_shape: "Codex not recognised",
        missed: "Session not found",
        unavailable: "Dialogue unavailable",
      },
      state: {
        starting: "Starting",
        running: roleState.running,
        waiting_input: roleState.idle,
        waiting_approval: "Waiting for approval",
        at_limit: "Limit reached",
        ended: roleState.ended,
        unknown: "State unknown",
      },
      keyRouteWaiting: "Waiting",
      keySignInRefused: (program: string) =>
        `${program} could not sign in with the API key.`,
      keySignInRepair: "Check or replace the key in the account settings.",
      /** At rest, until the person decides who may pay. */
      waitsForDecision: "Waiting",
    },
    past: {
      session: "Session",
      resume: "Continue a past session",
      previous: "Past session",
      fresh: "New session",
      recent: "Recent sessions",
      submit: "Continue session",
      untitled: "Untitled session",
      live: "Already running",
      defaultHome: (program: string | undefined) =>
        `Default ${program ?? "agent program"} profile`,
      loading: "Looking for recent sessions…",
      failed: "Couldn’t load recent sessions. You can still start a new one.",
      outside:
        "Close this session in any terminal outside adehq before continuing.",
      projectAgent: "Continuing this session makes it the project agent.",
      different: (source: string, plan: string) =>
        `This session is on ${source}. adehq would choose ${plan} now.`,
      stay: (account: string) => `Stay on ${account}`,
      copy: (account: string) => `Copy history and continue on ${account}`,
      only: (account: string) =>
        `This session can continue only on ${account}, where its history is.`,
    },
    single: {
      title: "Project agent",
      terminals: "All terminals",
      unavailable:
        "This adehq core cannot start agents. Update adehq on the computer.",
      lead: "One agent works in the project folder, without a team.",
      client: "Agent program",
      account: "Account",
      model: "Model",
      modelDefault: "The agent's default model",
      local: {
        source: "Your model server",
        key: "Server key (optional)",
        check: "Check server",
        checking: "Checking server…",
        noList:
          "This server does not provide a model list. Enter the model name.",
        empty: "Start a model with tool support, then connect its server.",
        server:
          "The model server did not answer. Check that it is running and the address is right.",
        stopped:
          "The model server did not answer. Check it, then resume the agent.",
        retrying: "The model server did not answer. The agent is trying again.",
        load: (model: string) =>
          `Could not load ${model}. Try a smaller or more compressed one.`,
        turn: "The connection broke during a reply. Check the last reply before retrying.",
        keyError: "Check the server key or unlock the key store.",
        missing: (model: string) =>
          `The server does not list ${model}. Choose a model it offers.`,
        tools: (model: string) =>
          `${model} cannot work with files and commands.`,
        unknownTools: (model: string) =>
          `The server did not report whether ${model} can work with files and commands.`,
        unknownContext:
          "The server did not report its context size. An agent works better with 32,000 tokens or more.",
        context: (tokens: number) =>
          `Server reports ${numbers.format(tokens)} tokens of context.`,
        small: (model: string, tokens: number) =>
          `Context of ${model}: ${numbers.format(tokens)} tokens. The agent will soon forget how the work began; 32,000 or more is better.`,
        tooSmall: (model: string, tokens: number, min: number) =>
          `Context of ${model}: ${numbers.format(tokens)} tokens. An agent needs about ${numbers.format(Math.ceil(min / 100) * 100)} tokens to start. Raise the context size in the server settings.`,
        insecure:
          "Anyone who can inspect this network traffic may see the server key. Use HTTPS if the server supports it.",
        address: "Server address",
        example: "For example, http://192.168.1.20:11434/v1",
        answered: (count: number) =>
          `The server answered. Models: ${numbers.format(count)}.`,
        terms:
          "This server decides where requests run and whether they cost money.",
        platform: (platform: string) =>
          `adehq can’t start OpenCode on ${platform} yet.`,
        client: (version: string) =>
          `OpenCode ${version} is required. Install it and try again.`,
        selection: "Check the server address and choose a model.",
        recheck: (check: string) =>
          `The server has to be checked again: press ${check} beside its address.`,
        route: (model: string) =>
          `OpenCode did not accept ${model}. The agent did not start.`,
      },
      clientByPlan: "Automatic",
      clientFromPlan:
        "adehq picks the agent program from the project's accounts. At a limit, the agent may switch to an account for a different program.",
      clientStays: (program: string) =>
        `The agent stays on ${program}. At a limit, it switches to another account for that program or waits for the reset. To allow it to switch programs, choose “Automatic”.`,
      clientWaits: (client: string) =>
        `The agent stays on ${client}. At a limit it waits for the reset: switching to another subscription is off for this project.`,
      launchOrder: "By launch order",
      launchOrderAccount: (label: string) => `By launch order: “${label}”`,
      notInstalled:
        "Claude Code is not installed on the computer running adehq.",
      noAccount:
        "No Claude Code account. Add one in Settings, under “Agent accounts”.",
      start: "Start Claude Code",
      startClient: (client: string) => `Start ${client}`,
      /** ADE-73: the agent before its start, one row; Start opens the form. */
      open: "Start the agent",
      idle: "Not started",
      openTerminal: (title: string) => `Open terminal “${title}”`,
      adopt: "Make it the project agent",
      startNew: "Start a new agent",
      separateAgent: (client: string) => `Start ${client} as a separate agent`,
      terminalsEmpty: "No terminals yet.",
      waitingNone: "Waiting for you: nothing",
      waitingUnknown: "Waiting for you: no data",
      mode: "Mode: one agent",
      team: "Build a team",
      teamQuestion: "Switch to team mode?",
      teamEffect:
        "You can start several roles in this project. Running agents will keep working.",
      teamConfirm: "Switch to team mode",
      waiting: {
        permission: "Approve the agent's action",
        question: "Answer the agent",
        limit: "Agent limit reached",
        start_unconfirmed: "The agent's start is not confirmed",
        resumed_idle: "Session resumed, write to the agent",
        limit_reset: "Limit reset, write to the agent",
        limit_room: "The limit has room again, write to the agent",
        limit_reset_payer: "Limit reset, start the agent",
        limit_room_payer: "The limit has room again, start the agent",
        limit_refused: "The limit refused again, write to the agent",
        try_failed: "the try after the limit reset failed, start the agent",
        payer_changed: "Work may not be on the subscription",
        key_sign_in: "API key rejected",
      },
      limits: "Agent limits",
      limitsLoading: "Finding the account…",
      limitsNoAccount: (client: string) => `No account for ${client}.`,
      limitsUnknownAccount: "The agent's account could not be identified.",
      limitsUnavailable: "The start account is unavailable.",
      limitsNoAnswer:
        "Could not find out which account adehq would pick. Try again.",
      limitsSignedOut: "This account is signed out.",
      limitsNoReading: "No limit reading yet.",
      limitsSettings: "Account settings",
    },
    projectTitle: "Project terminals",
    create: "New terminal",
    withClient: "Terminal with an agent",
    /** ADE-73, an empty Terminals tab: what opens one. */
    empty: (agentTab: string) =>
      `No terminals yet. Open “New terminal” or start the agent on the “${agentTab}” tab.`,
    creating: "Opening terminal…",
    launching: "Starting agent…",
    checkout: "Agent working directory",
    mainCheckout: "Main project checkout",
    respawn: "Start again",
    agentNotFound: (name: string) => `${name} was not found on PATH`,
    installAgent: "Installation instructions",
    close: "Close terminal",
    closeShort: "Close",
    standalone: "Outside a project role",
    closing: "Closing terminal…",
    select: "Active terminal",
    option: (title: string, position: number) => `${title} · ${position + 1}`,
    demoTitle: "Terminal demo",
    screen: "Terminal input",
    skip: "Skip to the terminal",
    keyboardExit: (keys: string) => `Press ${keys} to leave the terminal.`,
    keyboardShell: (keys: string, sent: string) =>
      `${keys} sends ${sent} to the terminal.`,
    output: {
      title: "Output actions",
      /** ADE-266: the floating bar's short label. */
      short: "Output",
      close: "Close",
      empty: "No copyable items in recent terminal output.",
      copyCommand: "Copy",
      copyCode: "Copy code",
      copyPartial: "Copy visible text",
      copyPath: "Copy path",
      copyLink: "Copy link",
      openBrowser: "Open in browser",
      openPhone: "Open on phone",
      openFailed: "Could not open the link.",
      manualCopy: "Use your device’s Copy action on the selected text.",
      copied: "Copied",
      partial: "Partial block",
      hostFile: "File on your computer",
      hostAddress: "Address on your computer",
      table: "Table",
      taskDone: "Done",
      taskOpen: "Not done",
      image: "Image",
    },
    links: {
      address: "Link actions",
      file: "File actions",
      openLine: (line: number) => `Open in IDE at line ${line}`,
      noLine:
        "Opens at the start of the file: this editor does not take a line number",
      showFolder: "Show the file's folder",
      outside: "This file is not in the project's folders",
      openFailed: "Could not open the file. Check Settings → General → Editor.",
      hint: (key: string) => `${key}+click: link actions`,
      openHint: (key: string) =>
        `Click: open in the browser. ${key}+click: more actions`,
      menuHint: "Click: more actions",
    },
    screenReader: "Terminal screen reader",
    attach: "Attach",
    detach: "Detach",
    letters: {
      title: "Letters",
      to: "to",
      loading: "Loading letters…",
      empty: "No letters yet.",
      unavailable: "Letters are unavailable in this version of adehq.",
      failed: "Could not load letters.",
      watchFailed: "New letters may not show up.",
      older: "Show earlier letters",
      delivery: {
        queued: "Waiting for the agent",
        delivered: "Delivered",
        acked: "Delivered",
        failed: "Not delivered",
      },
      notice: {
        generic: "adehq service message.",
        review: (key?: string) =>
          key ? `Review of ${key}.` : "Review update.",
        reviewApproved: (key?: string) =>
          key ? `Review of ${key}: approved.` : "Review approved.",
        reviewChanges: (key?: string) =>
          key ? `Review of ${key}: changes requested.` : "Changes requested.",
        dispatch: (key?: string) =>
          key ? `Assignment update for ${key}.` : "Assignment update.",
        dispatchAdmitted: (key?: string) =>
          key
            ? `The assignment for ${key} was accepted.`
            : "The assignment was accepted.",
        dispatchRefused: (key?: string) =>
          key
            ? `The assignment for ${key} was declined.`
            : "The assignment was declined.",
        dispatchWithdrawn: (key?: string) =>
          key
            ? `The assignment for ${key} was withdrawn.`
            : "The assignment was withdrawn.",
        dispatchSuperseded: (key?: string) =>
          key
            ? `The assignment for ${key} was replaced.`
            : "The assignment was replaced.",
        events: {
          dispatched: "Task assigned.",
          hand_in: "Work handed in.",
          withdrawn: "Work withdrawn.",
          worker_stopped: "The agent stopped.",
          worker_started: "The agent started.",
          worker_warning: "The agent needs attention.",
          unanswered: "A question is waiting for an answer.",
          unread: "Letters are waiting for the agent.",
          answered: "A question was answered.",
          ci_final: "Checks finished.",
          ci_stalled: "Checks stalled.",
          reassigned: "Task reassigned.",
          closed: "Task closed.",
          mail_failed: "A letter could not be delivered.",
          recovered: "The agent recovered.",
          recovery_failed: "The agent could not recover.",
          strictness_changed: "The review rules changed.",
        },
      },
    },
    stoppedRole: {
      stopped: "Agent stopped",
      at: (iso: string) => `Agent stopped at ${clock.format(new Date(iso))}`,
      failed: "Agent ended with an error",
      unrecordedExit:
        "adehq closed before it could record how the work ended. If the agent had stopped at a limit, adehq will not bring it back: check the limits and start the agent.",
      code: (code: number) => `Agent ended with an error (exit code ${code})`,
      signal: (signal: string) =>
        `Agent ended with an error (signal ${signal})`,
      clientError: (name: string, line: string) => `${name} said: ${line}`,
    },
    /** tasks.md 9.2: a worker or a reviewer that handed in and was stopped. */
    handedIn: {
      verdict: {
        approve: "Review handed in: approved",
        changes: "Review handed in: changes requested",
      },
      result: {
        ready: "Work handed in",
        blocked: "Not handed in: needs a decision",
        declined: "Task handed back: not for this role",
      },
      /** The header's chip on a phone says the verdict alone. */
      short: { approve: "Approved", changes: "Changes requested" },
      /** The project's card, among its lower-case states. */
      card: { review: "review handed in", work: "work handed in" },
      round: (round: number, time: string) =>
        `Round ${numbers.format(round)} · ${time}`,
      quiet: "adehq starts this agent again if there is more work for it.",
      input: "Start the agent to send it a message.",
    },
    endedUnreported: {
      ended: "The new session ended before the agent sent its first report.",
      back: "The role is back at its earlier session.",
      worked: "The agent may have worked on the message it was started with.",
      output:
        "Its output is still in the terminal: read it before you send the message again.",
      check: "Check what is already done before you send the message again.",
    },
    transcript: {
      show: "Show output",
      hide: "Hide output",
      title: "Terminal transcript",
      loading: "Loading terminal output…",
      unavailable: "Terminal output is unavailable.",
    },
    state: {
      detached: "Detached",
      attaching: "Attaching…",
      attached: "Attached",
      ended: "Session ended",
      error: "Could not attach the terminal.",
    },
    emptyScreen: {
      detached: "Attach to see terminal output.",
      attaching: "Waiting for the terminal to connect.",
      attached: "Waiting for the session to write to the terminal.",
      ended: "This session has no terminal output.",
      error: "Attach again to load terminal output.",
    },
    dialogue: {
      mode: {
        back: "Back to terminal",
        continueTerminal: "Continue in terminal",
        continueDialogue: "Continue in Dialogue",
        wait: "Switches when the agent finishes its turn",
        queue: "Queued messages go out first, then the terminal opens.",
        held: "Messages held by the limit stay in Dialogue. They won’t be sent to the terminal.",
        cancel: "Cancel switch",
        verifying: "Checking that the same session opened",
      },
      composer: {
        enable: "Write in Dialogue",
        enableHint:
          "A chat with an input field replaces the terminal. You can go back to the terminal at any time.",
        enableRoleHint:
          "Team messages wake the agent when it is running and idle. Idle compaction does not work in this mode.",
        versionMismatch:
          "This Claude Code version has not been verified for Dialogue yet. For now, you can write to the agent in the terminal.",
        preparing: "Preparing Claude Code for Dialogue…",
        downloading:
          "Downloading Claude Code for the dialogue. You can start in the terminal instead of waiting.",
        fetchFailed:
          "adehq could not download or verify its copy of Claude Code.",
        runInTerminal: "Run in terminal",
        newInTerminal: "Start a new terminal session",
        // ADE-266 (PM 12:04 a, b): why the copy is not ready, and what next.
        fetchFailedBecause: (cause: string) =>
          `adehq could not download or verify its copy of Claude Code: ${cause}.`,
        fetchCause: {
          network: "no network, or the server did not answer",
          disk: "not enough disk space",
          storage: "could not write to the disk",
          check: "the copy failed its check",
          busy: "the copy is already being prepared",
          start: "the copy did not start",
        },
        prepareAgain: "Retry",
        otherClient:
          "Write in Dialogue works only with Claude Code. Choose a Claude Code account or start the role in the terminal.",
        startsInTerminal:
          "The Claude Code copy for Dialogue is not ready, so the agent starts in the terminal.",
        label: "Message to agent",
        send: "Send",
        retry: "Retry send",
        queued: (count: number) => `Queued: ${count}`,
        /** `mayMove`: the agent can go on with another account before the reset. */
        held: (until: string, mayMove: boolean) =>
          `The limit is used up. Messages go out after the reset ${at(until)}${mayMove ? ", or sooner if the agent moves to another account" : ""}.`,
        /** The list of the messages a person can still take back. */
        waiting: "Waiting to be sent",
        withdraw: "Remove from the queue",
        previous: "From earlier sessions",
        previousHint:
          "In a new session the agent can’t see the previous conversation. Choose what to send.",
        previousCount: (count: number) =>
          `Unsent messages from past sessions: ${count}`,
        copyWaiting: "Copy",
        removeWaiting: "Remove",
        confirmRemove:
          "Remove this message from the queue? You can’t get it back.",
        confirm: "Remove message",
        cancel: "Cancel",
        copyFailed: "Couldn’t copy. Select the text manually.",
        changed:
          "The message is no longer in the queue: it was removed or sent.",
        alreadySent:
          "The message has already gone to the agent and cannot be taken back.",
        tooLong:
          "The text is longer than 16,384 characters. Shorten it to send it.",
        offline: "Waiting for Claude Code",
        /** ADE-612: nothing is starting, and a message is refused until then. */
        stopped: "The agent is stopped. Start it to send a message.",
        message: "Message",
        mail: "Inbox notice",
        permission: (tool: string) => `Allow ${tool}?`,
        asksQuestion: "The agent asks a question",
        requestMore: (fields: string) => `Also in the request: ${fields}`,
        requestWhole: "Show the whole request",
        requestLess: "Hide the whole request",
        emptyText: "empty text",
        onlySpaces: "only spaces and line breaks",
        showWhole: "Show in full",
        requestSize: (size: string) => `Request size: ${size}`,
        startOf: (size: string) => `Only the start is shown, ${size} in all`,
        loadingWhole: (done: string, all: string) =>
          `Loading the request: ${done} of ${all}`,
        wholeFailed:
          "The whole request could not be loaded. Press “Show in full” to continue.",
        requestEnded: "This request is already closed.",
        openFirst: "To allow the request, open it in full first.",
        outsideSandbox: "The command will run outside Claude Code’s sandbox.",
        onlyBlanks: "only blank characters",
        /** A blank's sign, its name and how many there are. */
        blankCount: {
          space: (sign: string, count: number) => `${sign} spaces: ${count}`,
          tab: (sign: string, count: number) => `${sign} tabs: ${count}`,
          line: (sign: string, count: number) =>
            `${sign} line breaks: ${count}`,
          return: (sign: string, count: number) =>
            `${sign} carriage returns: ${count}`,
          other: (sign: string, count: number) =>
            `${sign} other invisible characters: ${count}`,
        },
        severalChoices: "You can choose more than one.",
        ownAnswer: "Your own answer",
        ownAnswerTo: (question: string) => `Your own answer to “${question}”`,
        answerAll:
          "Answer every question: choose an option or write your own answer.",
        answer: "Answer",
        /** Why a request can only be denied here. */
        cannotAllow: {
          cut: "The request is too large and is not shown in full, so it cannot be allowed here.",
          large: "The request is too large, so it cannot be allowed here.",
          limit:
            "The request is over 1 MB, so it cannot be allowed here. Deny it and ask the agent to do this in parts.",
          question:
            "The agent’s question cannot be answered here: deny the request and write your answer as a message in the dialogue; the agent gets it after its current turn.",
        },
        allow: "Allow once",
        deny: "Deny",
        sendFailed: "Send interrupted. Your draft is saved.",
        actionFailed: "The session changed. Check the current request.",
        checking: "Checking the previous submission…",
        keepDraft: "Keep draft for this session",
        continueQueue: "Continue without replaying this turn",
        state: {
          queued: "Queued",
          submitting: "Submitting",
          running: "Running",
          complete: "Complete",
          failed: "Failed",
          interrupted: "Interrupted",
          unknown: "Delivery unconfirmed",
        },
      },
      title: "Dialogue",
      views: "What to show for the role",
      standaloneViews: "Terminal view",
      terminalView: "Terminal",
      dialogueView: "Dialogue",
      readOnly: "Read only. Talk to the agent in the terminal.",
      readOnlyStopped: "Read only.",
      loading: "Reading the dialogue…",
      noRecord: "There is no session record yet.",
      empty: "The session's record has no messages yet.",
      failed: "The dialogue could not be read.",
      retry: "Try again",
      older: "Earlier messages",
      loadingOlder: "Loading earlier messages…",
      latest: "To the latest messages",
      newBelow: "New messages",
      gap: "Part of the dialogue is shown: new messages are not added until you return to the latest.",
      user: "You",
      fromRole: (title: string) => `Message from ${title}`,
      fromSession: (name: string) => `Message from session ${name}`,
      agent: "Agent",
      call: "Call",
      callFailed: "The call failed",
      noResult: "No answer yet",
      compacted: "Context compacted",
      /** One line for a row of the same notice (adapters.md 13.5). */
      notices: {
        command_ended: (count: number) =>
          count > 1
            ? `Background commands ended: ${count}`
            : "A background command ended",
        task_ended: (count: number) =>
          count > 1
            ? `Background tasks ended: ${count}`
            : "A background task ended",
        task_update: (count: number) =>
          count > 1
            ? `Background tasks sent updates: ${count}`
            : "A background task sent an update",
        command_answer: (count: number) =>
          count > 1 ? `Replies to commands: ${count}` : "Reply to a command",
        interrupted: (count: number) =>
          count > 1
            ? `Turns interrupted: ${count}`
            : "The turn was interrupted",
      },
      result: "Result",
      error: "Error",
      truncated: "The text is cut.",
      codexSetup: {
        missing: `The ${appName} hooks are missing from this Codex home.`,
        missingManaged: `${appName} cannot see this session: Codex runs without ${appName}'s hooks here. Update Codex to 0.178 or later and restart the agent: ${appName} passes its hooks to that Codex at the start.`,
        approval_needed: `${appName} may not see what the agent is doing: Codex is not running all of ${appName}'s hooks. Start the agent if it is stopped, and trust the hooks when Codex asks in the terminal. If it does not ask, type /hooks, turn ${appName}'s hooks on, trust them and start a new session.`,
        approval_recorded: `Codex has saved an approval for the ${appName} hooks.`,
        unreadable: "The hook file could not be checked for this Codex home.",
        stopped: `The role is stopped. Dialogue will appear after you start the role and ${appName} confirms its session.`,
        launchShape: `${appName} could not recognise the Codex that ran. Install Codex from the official site or through npm, then restart the role.`,
        launchShapeFound: `${appName} could not recognise the Codex that ran. You can use another Codex installation for new launches.`,
        launcherSelected: `${appName} will use the selected Codex installation. Restart the role.`,
        launchPath: `${appName} needs to find official Codex before wrapper scripts on its PATH. Choosing an installation applies only to launches from ${appName}.`,
        details: "Details",
        addHooks: `Add ${appName} hooks to the Codex profile`,
        useLauncher: `Use official Codex in ${appName}`,
        changed: "Codex setup changed. Check it again.",
        failed: "Codex setup could not be updated.",
        recheck: "Check again",
        // ADE-266 B6 (PM 12:36): two rows with «Подробнее» in the 18rem Dialogue.
        firstPrompt:
          "Write to Codex in the terminal, and the Dialogue connects.",
        firstPromptMissed: `The message went in, but ${appName} still does not see the session.`,
        firstPromptWhy: `The Codex session links after your first message in the terminal. Codex tells ${appName} about its session through hooks, which run only with the first message, so the Dialogue stays empty until then.`,
      },
      reasons: {
        session_pending:
          "Waiting for the agent to confirm its session. Talk to the agent in the terminal.",
        session_unverified: `${appName} cannot confirm that this is the session it started: the agent changed it from inside. The record is not read and the conversation goes on in the terminal. A new session brings the dialogue back.`,
        unsupported_client:
          "The dialogue of this agent is not read yet: use the terminal.",
        file_missing:
          "The session's record was not found. The agent may have deleted it after its retention period.",
        file_unreadable: "The session's record could not be read.",
      },
    },
    inputError: "The terminal rejected input or a resize.",
    /** ADE-722: a phone's keys under a question; all three for screen readers. */
    keys: { title: "Keys", up: "Up arrow", down: "Down arrow" },
    /** ADE-723: the strip that answers an agent's question on a phone. */
    answer: {
      /** By what the client calls the action. */
      asks: {
        shell: "Run this command?",
        read: "Read this file?",
        edit: "Change this file?",
        external_directory: "Let the agent use a folder outside the project?",
        webfetch: "Let the agent fetch this page?",
      },
      others: (count: number) => `Deny also refuses other requests: ${count}`,
      inTerminal: "Answer this question in the terminal.",
      silent: "OpenCode did not answer. Try again.",
      /** Its stop has not ended in time, and the question ends with this run (core-ipc.md 2.9). */
      stopping:
        "The agent is being stopped and did not get your answer. Answer when it runs again.",
      sent: "Answer sent",
      late: "This question is already answered",
      /** The client can go on showing one of several closed requests. */
      refused: {
        one: "Denied. The agent has stopped, tell it what to do next.",
        several:
          "Denied, the agent has stopped. The terminal may still show a closed question: press Enter below, then type.",
      },
    },
    /** ADE-463: the size and the font of terminals, chosen on each device. */
    look: {
      size: (percent: number) => `Text ${percentOf(percent)}`,
      percent: (percent: number, usual: boolean) =>
        `${percentOf(percent)}${usual ? " (normal)" : ""}`,
      keys: (command: string, zero: string) =>
        `In a terminal: ${command} and plus, ${command} and minus; ${zero} goes back to normal.`,
      usual: (font: string) => `${font} (normal)`,
      other: "Other…",
      nameHint: (font: string) =>
        `The name of an installed monospaced font. Empty: ${font}.`,
      apply: "Apply",
      unseen: (font: string) =>
        `${appName} cannot see the font “${font}” on this device. Check the name.`,
      uneven: (font: string) =>
        `The letters of “${font}” differ in width, so terminal lines would not line up. Choose a monospaced font.`,
    },
    /** ADE-459: a program's OSC 52, where the page may not copy by itself. */
    programCopy: {
      offer: "The program in the terminal wants to copy text.",
      copied: "Copied",
      failed: "Could not copy: the browser did not allow it.",
      tooLarge: "The program tried to copy more than 1 MB. Nothing was copied.",
    },
  },

  projects: {
    outsideRoot: "Outside the projects folder",
    heading: "Projects",
    newProject: "New project",
    listLabel: "Project list",
    loading: "Loading projects…",
    loadFailed: "Could not load projects.",
    retry: "Retry",
    emptyTitle: "No projects yet",
    emptyText: "Your projects and their teams will appear here.",
    state: {
      ok: "",
      missing: "Folder not found",
      not_a_repository: "Not a Git repository",
      identity_changed: "This path points to a different repository",
    } satisfies Record<ProjectState, string>,
    worktreeCount: (count: number) =>
      count === 0
        ? "no worktrees"
        : counted(count, {
            one: "worktree",
            few: "worktrees",
            many: "worktrees",
            other: "worktrees",
          }),
    runningTerminals: (count: number) =>
      counted(count, {
        one: "terminal running",
        few: "terminals running",
        many: "terminals running",
        other: "terminals running",
      }),
  },

  noProject: {
    title: "No project selected",
    text: "Select a project from the list.",
    noneTitle: "No project to show",
    noneText: "A project will open here once it appears in the list.",
    notFoundTitle: "Project not found",
    notFoundText: "This project is no longer in the list. Select another one.",
  },

  page: {
    back: "All projects",
    defaultBranch: (branch: string | null) =>
      branch ? `main branch ${branch}` : "no main branch",
    pm: {
      title: "PM",
      qualifier: "(agent)",
      empty: "No PM assigned",
      text: "The project manager, their model, account, and conversation will appear here.",
    },
    team: {
      title: "Team",
      empty: "No team yet",
      text: "Project roles, models, accounts, and tasks.",
    },
    ci: {
      title: "CI",
      empty: "CI is not connected",
      text: (branch: string | null) =>
        branch
          ? `The latest CI run for ${branch} will appear here.`
          : "The latest CI run will appear here.",
    },
    limits: {
      title: "Project limits",
      empty: "No limits to show",
      text: "Usage limits for the agents working on this project.",
    },
    load: {
      title: "System load",
      qualifier: "(computer)",
      summary: "no data",
    },
    deploy: {
      title: "Deploy",
      qualifier: "(server)",
      summary: "no server configured",
      hide: "Hide",
      hideLabel: "Hide the Deploy block",
      hiddenNote: "The Deploy block is hidden for this project.",
      show: "Show Deploy",
    },
    worktrees: {
      title: "Worktree",
      none: "none",
      loading: "Loading worktrees…",
      noBranch: "no branch",
      external: "outside the projects folder",
      state: {
        creating: "creating",
        ready: "",
        missing: "folder missing",
        removing: "removing",
        failed: "failed",
      } satisfies Record<WorktreeState, string>,
    },
    teamWork: {
      title: "Team activity",
      empty: "Nothing here yet",
      text: "Follow task handoffs and progress, agent conversations, terminals, reviews, checks, and merges.",
    },
    terminals: {
      title: "Terminals",
      empty: "No terminals",
      text: "Terminals for this project's agents will open here.",
    },
  },

  projectRun: {
    start: "Run",
    stop: "Stop",
    unbound: "No command has been chosen for this button yet",
    unboundSingle: "Tell the agent in the terminal which command to run",
    askAgent: "Ask an agent",
    bindRequest:
      "Please set up the Run button for this project. Check the command and working directory, then bind the command with ade project run set.",
    bindRequested: "Request sent.",
    noBindAgent: "There’s no agent in this project to ask yet.",
    settings: "Project Run button",
    label: "Label",
    command: "Command",
    cwd: "Working directory",
    shell: "Shell",
    noShell: "Unavailable",
    owner: "the owner",
    bound: (who: string, when: string) => `Bound by ${who}, ${when}`,
    confirm: (label: string) => `Run “${label}”?`,
    edit: "Edit",
    cancel: "Cancel",
    main: "Main checkout",
    missingCheckout: "Worktree unavailable",
    clear: "Clear binding",
    save: "Save",
    running: "Running",
    succeeded: "Succeeded",
    duration: (seconds: number) => `${seconds.toLocaleString("en-US")} s`,
    stopped: "Stopped",
    interrupted: "Interrupted",
    failed: "Failed",
    delivered: (agent: string) => `Failed · sent to ${agent}`,
    offline: "Failed · agent is offline and will receive it when started",
    queued: "Failed · queued",
    undelivered: "Failed · could not deliver",
    startFailed: "Could not start",
    exitCode: (code: number) => `exit code ${code}`,
    startAgent: "Start agent",
    dismissResult: "Dismiss run status",
    openOutput: "Open last run output",
    /** A press on a palette row that is older than the button's state. */
    late: {
      ended: "The command has already ended.",
      another:
        "That run has already ended. A new one is running and was not stopped.",
      running: "The command is already running.",
      changed: "This button’s command has changed. Nothing was started.",
    },
  },
  /** «Обзор»: what waits for the owner over all projects. */
  waiting: {
    readMail: {
      action: "Have it read them",
      pending: "Asking the agent to read its letters…",
      sent: "The agent can now read its letters.",
      waiting: "Waiting for the agent to read its letters.",
      read: "No letters are waiting for this agent.",
      draft: "There is unsent text in the terminal. Send it or clear it.",
      queued:
        "The terminal still has input waiting. Wait for the agent to take it.",
      changed:
        "The letters were already read, or the agent is busy. The list is up to date now.",
      rereadFailed:
        "The list could not be updated. Open the agent tab for its current state.",
      busy: "The agent is busy. Wait for it to finish.",
      room: "This account has no free limit, or it could not be read. Check its limits and try again.",
      key: "This account may charge for the turn. Check its payer in Accounts.",
      payer:
        "The payer could not be verified. Check the sign-in and billing in Accounts.",
      signIn: "The account did not confirm its sign-in. Check it in Accounts.",
      approval:
        "This action needs the ordinary launch approval. Check the pending request in Overview.",
      unavailable:
        "Reading from here is unavailable. Open Letters or use the agent tab.",
      authority:
        "This cannot be done from here. Open adehq on the computer or on a paired phone.",
      account:
        "This account cannot start the agent. Check the account and its limits.",
      outsidePlan:
        "This agent's account was removed from the project. Restart the agent on another account of the project. Its letters will wait.",
      stopped:
        "The old process could not be confirmed stopped. Check the agent tab before trying again.",
      refused:
        "The agent could not be asked to read its letters. Open its tab for the current state.",
      work: (role: string) => role + " is stopped and has work waiting.",
      start: "Start",
    },
    /** A dispatch that waits for room on its agent's account. */
    letter: {
      internal:
        "An internal error in adehq kept the agent from starting. We will try again.",
      planMoves:
        "Dispatch is waiting for an account in the plan with room. adehq will start the agent when there is room.",
      planWaits:
        "Dispatch is waiting for someone to start the agent or return the account to the plan.",
      unknown: (account: string) =>
        `The letter is waiting: the account “${account}” may be at its limit. adehq keeps checking and delivers it once there is room.`,
      unaskable: (account: string) =>
        `The letter is waiting: the account “${account}” may be at its limit and adehq cannot check it. Start the agent yourself.`,
      until: (account: string, reset: string) =>
        `The letter is waiting: the account “${account}” is at its limit until ${moment(reset)}.`,
      undated: (account: string) =>
        `The letter is waiting: the account “${account}” is at its limit, and the reset time is unknown. adehq keeps checking.`,
      nearUntil: (account: string, reset: string) =>
        `The letter is waiting: the account “${account}” is near its limit, resets ${at(reset)}.`,
      nearUndated: (account: string) =>
        `The letter is waiting: the account “${account}” is near its limit, and the reset time is unknown. adehq keeps checking.`,
      thresholdUntil: (account: string, reset: string) =>
        `The letter is waiting: the account “${account}” has reached the project's threshold, resets ${at(reset)}.`,
      thresholdUndated: (account: string) =>
        `The letter is waiting: the account “${account}” has reached the project's threshold, and the reset time is unknown. adehq keeps checking.`,
    },
    undatedLimit: {
      heldLetters: (count: number, manual: boolean) =>
        `${count} ${count === 1 ? "letter is" : "letters are"} waiting: the account has reached its limit and the reset time is unknown. ${manual ? "Continue in this tab yourself." : "adehq keeps checking."}`,
      lettersWaiting: "Letters are waiting.",
      many: (count: number) => `Agents waiting: ${count}`,
      advice: (program: string) =>
        `The ${program} limit is used up and its reset time is unknown. Letters are waiting, and adehq keeps checking. You can also go on earlier, in the agent's tab.`,
      adviceWithoutReader: (program: string) =>
        `The ${program} limit is used up and its reset time is unknown. Letters are waiting. Go on yourself, in the agent's tab.`,
      tab: (program: string) =>
        `It is unknown when the ${program} limit resets. Letters are waiting, and adehq keeps checking.`,
      tabWithoutReader: (program: string) =>
        `It is unknown when the ${program} limit resets. Letters are waiting. Continue in this tab yourself.`,
      sender: (program: string, reset?: string | null) =>
        reset
          ? `The letter is waiting: the agent is at its ${program} limit. It ${accountLimitReset(reset, Date.now())}.`
          : `The letter is waiting: the agent is at its ${program} limit and the reset time is unknown.`,
    },
    kinds: {
      refused: "Refused starts",
      proposals: "Proposals",
      questions: "Questions",
      unread: "Not reading messages",
      permissions: "Agents waiting for you",
      approvals: "Permissions: actions in adehq",
      codexStarts: "Codex is waiting for you",
      moves: "Blocked account moves",
      copyApproval: "Claude conversation moves",
      strictness: "Strictness",
      notDone: "Not done",
      merges: "Ready to merge",
      ci: "Checks that need you",
    },
    /** Said where the kind's rows would stand. */
    failed: {
      proposals: (project: string) =>
        `Could not read the proposals of “${project}”.`,
      questions: (project: string) =>
        `Could not read the questions of “${project}”.`,
      unread: (project: string) =>
        `Could not check who is not reading messages in “${project}”.`,
      permissions: () => "Could not read what agents ask permission for.",
      approvals: () => "Could not read the approval requests.",
      codexStarts: () => "Could not read the waiting Codex starts.",
      moves: () => "Could not read the blocked account moves.",
      copyApproval: (project: string) =>
        `Could not read the account choice for “${project}”.`,
      strictness: (project: string) =>
        `Could not read the strictness of “${project}”.`,
      notDone: (project: string) =>
        `Could not check what is not done in “${project}”.`,
      merges: (project: string) =>
        `Could not check what is ready to merge in “${project}”.`,
    },
    codexStarts: {
      title: (role: string) => `${role}: Codex needs your permission`,
      waiting: (task: string) =>
        `Let adehq see what Codex is doing: open the terminal, type /hooks and confirm. Then ${task} starts automatically if the limit allows.`,
      taskTitle: (title: string) => `“${title}”`,
      task: "the task",
      checking: "Checking whether adehq has permission in Codex…",
      setup:
        "Type /hooks and confirm. This is how adehq sees what Codex is doing.",
      setupTask: (task: string) => `Waiting to start: ${task}`,
      declined:
        "You didn't give permission. You can still start, but adehq won't see this session: it can't resume it after a restart or stop it by itself.",
      silent:
        "Codex didn't say whether adehq has permission. adehq will ask again; the start is waiting.",
      proceedNote:
        "You can start without waiting, but adehq may not see this session: then it can't resume it after a restart or stop it by itself.",
      paymentChanged: "The account’s payment terms changed.",
      policyUnread:
        "The start is waiting: the model selection rules cannot be read. Fix them and it will go on by itself.",
      reorder: "This start didn't happen. Start Codex again.",
      reorderPayment:
        "This start didn't happen. Check the terms and start Codex again.",
      decline: "I won't allow it",
      proceed: "Start without permission",
      cancelled: "Start cancelled. The task was not sent to the agent.",
    },
    /** Behind the first thing that a return left out. */
    andMore: (count: number) => `and ${numbers.format(count)} more`,
    seen: "Got it",
    seenFailed: "Could not mark it as seen. Try again.",
    /** On a question that went up to the owner. */
    noAnswer: (role: string, minutes: number) =>
      minutes < 60
        ? `No answer from ${role} for ${numbers.format(minutes)}\u00a0min`
        : `No answer from ${role} for ${numbers.format(Math.floor(minutes / 60))}\u00a0h`,
    noAnswerOfBoth: (role: string, pm: string) =>
      `No answer from ${role} or ${pm}`,
    doesNotRead: (role: string, count: number) =>
      `${role} does not read messages about its tasks: ${numbers.format(count)}`,
    /** On the row a pressed notification opened. */
    fromNotice: "From the notification",
    retry: "Retry",
    loading: "Checking what is waiting for you…",
    away: "Waiting for the adehq core.",
    asksPermission: (role: string) => `${role}: your permission is needed`,
    asksAnswer: (role: string) => `${role}: waiting for your answer`,
    atLimit: (role: string) => `${role}: limit reached`,
    startUnconfirmed: (role: string) => `${role}: start not confirmed`,
    resumedIdle: (role: string) =>
      `${role}: session resumed, write to the agent`,
    limitReset: (role: string) => `${role}: limit reset, write to the agent`,
    limitRoom: (role: string) =>
      `${role}: the limit has room again, write to the agent`,
    limitResetPayer: (role: string) => `${role}: limit reset`,
    limitRoomPayer: (role: string) => `${role}: limit has room again`,
    limitRefused: (role: string) =>
      `${role}: the limit refused again, write to the agent`,
    tryFailed: (role: string) => `${role}: the try failed, start the agent`,
    payerChanged: (role: string) =>
      `${role}: work may not be on the subscription, decide whether to go on`,
    keySignIn: (account?: string) =>
      account ? `API key rejected for “${account}”` : "API key rejected",
    openKeyAccount: "Open account settings",
    idleUnread: (role: string, count: number, fromTeam: boolean) =>
      `${role} has not read ${numbers.format(count)} ${count === 1 ? "message" : "messages"}${fromTeam ? " from the team" : ""}`,
    /**
     * What the settings or the environment name in place of the plan. It
     * names the file or the variable, never a value from there.
     */
    payer: {
      unknown: (payer: Common_PaidElsewhere) => {
        const details = payerDetails(payer);
        return details ? `${details}.` : subscriptionUnconfirmed;
      },
      resumeCodex: "Check the sign-in in Accounts or start a new conversation.",
      retry: "Check the sign-in in Accounts and try again.",
      signInClaude: "Sign in to Claude Code with a subscription.",
      notStarted: (payer: Common_PaidElsewhere) => {
        const details = payerDetails(payer);
        const why = details
          ? `${details} and`
          : subscriptionUnconfirmed + " adehq";
        const action =
          payer.kind === "unreadable"
            ? "Check the file or start the agent yourself."
            : "Start it yourself.";
        return `${why} does not start the agent itself. ${action}`;
      },
      letterKept: (role: string) => `${role}: there is a letter`,
      letterByKey:
        "A key pays for the work here, so the agent will read the letter when you write to it or start it.",
    },
    /** Why adehq did not restart the agent by itself (docs/contracts/recovery.md). */
    restartObstacle: {
      off: "restart after a limit reset is off in the role's settings",
      other_authority: "adehq is not the one who brings this role back",
      unsupported: (program: string | undefined) =>
        program
          ? `${program} cannot be restarted with a message`
          : "the agent program cannot be restarted with a message",
      unverified: "the session is not confirmed",
      metered: "work on this account can cost money",
      extra_charges_unchecked:
        "could not check whether there are extra charges",
      account_held: "the account is on hold",
      home: "the account's folder is not usable",
      already_restarted: "it was already restarted after this reset",
      limit_refused_again:
        "the limit refused again although the account shows room",
      typed: "someone typed in the terminal after the agent stopped",
      unsent: "the terminal may hold unsent text or a queued message",
      background: "the agent's background command is still running",
      background_unknown:
        "it is not known whether background commands are left",
      limit_again: "the account's limit is used up again",
      no_reading: "there is no fresh limit reading",
      sign_in_unanswered: (program: string | undefined) =>
        `${program ?? "the agent program"} did not say who is signed in to the account`,
      gate: "the account's ceiling or the project's limit is reached",
      paused: "the project is paused",
      refused: "a start is not allowed right now",
    } satisfies Record<
      Exclude<Common_RestartObstacle, "unsupported" | "sign_in_unanswered">,
      string
    > &
      Record<
        "unsupported" | "sign_in_unanswered",
        (program: string | undefined) => string
      >,
    asksAboutHooks: (role: string) =>
      `${role}: Codex asks about ${appName}'s hooks`,
    answerInTerminal: "Answer in the terminal",
    openDialogue: "Open dialogue",
    openLetters: "Open Letters",
    requestUnread: "Could not read the agent’s request.",
    openTask: "Open task",
    /** Why a task's checks need the owner. */
    ciNeeds: {
      failed: "checks failed, neither the author nor the PM is running",
      not_started:
        "a check has not started, neither the author nor the PM is running",
      no_change:
        "a check stands still, neither the author nor the PM is running",
      approval: "a run waits for your approval",
    },
    /** «Обзор» under what waits: each project's agents and limits in short. */
    now: {
      title: "Projects right now",
      stands: (count: number) => `${numbers.format(count)} stuck`,
      works: (count: number) => `${numbers.format(count)} working`,
      idle: (count: number) => `${numbers.format(count)} idle`,
      stopped: "stopped",
      lost: "interrupted",
      noTask: "no task",
      tasksLoading: "reading tasks…",
      tasksFailed: "tasks not read",
      openProject: "Open project",
      openLimits: "Open the project’s limits",
      left: (percent: string) => `${percent} left`,
      reached: "limit reached",
      unknown: "limit unknown",
      noAccounts: "no accounts",
      limitLoading: "reading limit…",
      /** The rest of the card was read, so the line names the limits. */
      limitsFailed: "Could not get the limits from the adehq core.",
      others: (count: number) => `${numbers.format(count)} more`,
      othersUnknown: (count: number) => `${numbers.format(count)} unknown`,
      withoutAgents: (count: number) =>
        `No agents: ${counted(count, {
          one: "project",
          few: "projects",
          many: "projects",
          other: "projects",
        })}`,
      noProjects: "No projects yet.",
      /** Around the link to the section «Проекты». */
      createIn: { before: "Create one in ", after: "." },
      away: "No connection to the adehq core. Who is doing what is unknown for now.",
      loading: "Loading projects…",
    },
    /** The count in the left panel, as it is read out. */
    count: (count: number) => `Waiting for you: ${count}`,
    countFailed: (count: number) =>
      `Waiting for you: ${count}. Not everything could be read.`,
  },

  ownerPages: {
    sections: "Agent sections",
    roles: "Roles",
    proposals: "Proposals",
    decisions: "Decisions",
    /** An area of proposals and decisions that no role area names. */
    product: "Product",
    status: "Status",
    open: "Open proposals",
    answered: "Answered proposals",
    loading: "Loading…",
    retry: "Retry",
    more: "Show more",
    loadFailed: "Could not load this view.",
    emptyProposals: "No proposals here.",
    emptyProposalsHelp:
      "When a choice is yours, the team asks here: the options and buttons to answer. No questions yet.",
    emptyDecisions: "No decisions here.",
    emptyCurrentDecisions:
      "Your decisions are kept here, in your own words, so that agents do not ask the same thing twice. They appear when the PM records them from your talks. If one is missing, ask the PM to record it.",
    emptyWithdrawnDecisions: "No withdrawn decisions.",
    importEmptyHint: (button: string) =>
      `If your team kept proposals and decisions in files before adehq, "${button}" brings them in.`,
    current: "Current",
    withdrawn: "Withdrawn",
    decisionHistory: "Decision history",
    backToDecisions: "Back to decisions",
    recordedBy: "Recorded by",
    legacyId: "Legacy ID",
    round: "Round",
    revision: "Revision",
    roundHistory: "Round and verdict history",
    hideHistory: "Hide history",
    previousRound: "Previous round",
    nextRound: "Next round",
    ownerPhone: "Owner · Phone",
    ownerDesktop: "Owner · Desktop",
    changeVerdict: "Change verdict",
    chooseVerdict: "Choose a verdict",
    saveVerdict: "Record verdict",
    optionalComment: "Your comment (optional)",
    requiredComment: "Your comment (required)",
    saving: "Saving…",
    retrySave: "Retry save",
    retryVerdict: "The connection dropped. Retry to settle the same verdict.",
    saveFailed: "Could not record the verdict.",
    reworkWords: "Add what needs to change before requesting rework.",
    stale:
      "The verdict or round changed. Review the updated round and choose again.",
    openRound: "Open round",
    hideRound: "Hide round",
    mediaFailed: "Could not load the attachment.",
    openMedia: "Open attachment",
    retryMedia: "Retry attachment",
    before: "Before",
    attachment: "Attachment",
    mediaViews: { phone: "Phone", desktop: "Desktop", other: "Attachment" },
    importTitle: "Import team records",
    importSources: "Legacy sources",
    decisionFile: "Choose decision log",
    proposalFolder: "Choose proposal folder",
    journalFile: "Choose verdict journal",
    noJournal: "There is no verdict journal for these proposals",
    preview: "Preview import",
    confirmImport: "Confirm import",
    close: "Close",
    clear: "Clear",
    sourceAbsent: "No source selected",
    pickFailed: "Could not open the file picker.",
    previewFailed: "Could not prepare the import preview.",
    importIssues: "Resolve these issues before importing.",
    moreIssues: "The preview contains more issues.",
    importChanged: "Import could not be confirmed. Open a fresh preview.",
    importRetry: "The connection dropped. Retry to settle the same import.",
    decisionsImported:
      "This project has imported its decision log. Clear that source to import proposals.",
    proposalsImported:
      "This project has imported its proposals. Clear that source to import decisions.",
    importScope:
      "Earlier proposal rounds and verdicts stay in the original files. Old decision workflow and expiration fields are omitted.",
    importCounts: (
      decisions: number,
      proposals: number,
      excluded: number,
      media: number,
    ) =>
      `Decisions: ${decisions} · Proposals: ${proposals} · Excluded proposals: ${excluded} · Attachments: ${media}`,
    importBytes: (kib: number) => `Total attachment size: ${kib} KiB`,
    importMedia: (count: number, kib: number) =>
      `Attachments: ${count} (${kib} KiB)`,
    importComplete: (decisions: number, proposals: number, media: number) =>
      `Imported decisions: ${decisions} · Proposals: ${proposals} · Attachments: ${media}`,
    sourceNames: {
      decisions: "Decisions",
      proposals: "Proposals",
      verdicts: "Verdict journal",
    },
    issues: {
      malformed_json: "Malformed JSON",
      duplicate_key: "Duplicate field",
      duplicate_id: "Duplicate ID",
      unsupported_version: "Unsupported version",
      required_field: "Required field is missing",
      invalid_type: "Invalid field type",
      invalid_date: "Invalid date",
      invalid_value: "Invalid field value",
      limit_exceeded: "Size or count limit exceeded",
      invalid_path: "Source is outside its allowed folder",
      unreadable: "Could not read the source",
      missing_source: "Source file is missing",
      invalid_media: "Invalid or missing attachment",
      missing_predecessor: "Missing predecessor",
      forked_chain: "Decision has multiple replacements",
      cyclic_chain: "Replacement chain contains a cycle",
    },
    standing: "Standing roles",
    workers: "Workers",
    otherRoles: "Other roles",
    recovery: "adehq recovery",
    noWatchers: "No recovery watches for this project.",
    statusScope:
      "Status covers activity recorded in adehq. External stands and timers are outside this view.",
    run: "Run",
    noRunBinding: "No Run binding",
    noRun: "No recorded run",
    ci: "CI",
    noCi: "No CI run to show",
    openTerminal: "Open terminal",
    sets: {
      pm: "PM",
      lead: "Lead",
      duty: "Duty",
      worker: "Worker",
      reviewer: "Reviewer",
      agent: "Agent",
    },
    states: {
      active: "Active",
      succeeded: "Succeeded",
      failed: "Failed",
      stopped: "Stopped",
      interrupted: "Interrupted",
      starting: "Starting",
      running: "Running",
      waiting_approval: "Waiting for approval",
      at_limit: "Limit reached",
      ended: "Ended",
      exited: "Exited",
      lost: "Lost",
      closed: "Closed",
      never_started: "Never started",
      queued: "Queued",
      passed: "Passed",
      skipped: "Skipped",
      cancelled: "Cancelled",
      neutral: "Neutral",
      unknown: "Unknown",
      ready: "Ready",
      none: "Unavailable",
      unavailable: "Unavailable",
      disabled: "Disabled",
      loading: "Loading",
      waiting: "Waiting",
      verifying: "Verifying",
      watching: "Watching",
    } as Readonly<Record<string, string>>,
  },
  projectTabs: {
    label: "Project tabs",
    scrollStart: "Scroll to earlier project tabs",
    scrollEnd: "Scroll to more project tabs",
    tabs: {
      overview: "Overview",
      tasks: "Tasks",
      agents: "Agents",
      terminals: "Terminals",
      code: "Code",
      worktree: "Worktree",
      ci: "CI",
      meetings: "Meetings",
      settings: "Settings",
    },
    placeholder: {
      terminals: "Project terminals will appear here.",
      code: "Project files and changes will appear here.",
      worktree: "Project worktrees and actions will appear here.",
      ci: "Project CI runs will appear here.",
      meetings: "Imported recordings will appear here.",
      settings: "Project settings will appear here.",
    },
  },

  meetings: {
    title: "Meetings",
    import: "Import recording",
    demo: "Sample recordings",
    recordings: "Meeting recordings",
    loading: "Loading meetings…",
    empty: "No recordings imported yet.",
    emptyHint:
      "Use one file for the call or one per participant. Transcription runs on this computer.",
    retry: "Retry",
    retryFiles: "Select the recording files again.",
    desktopImport: `Open the ${appName} desktop app to import recordings.`,
    name: "Meeting title",
    date: "Meeting date",
    time: "Meeting time",
    at: calendarMinute,
    source: "Recording layout",
    mixed: "Mixed recording",
    mixedSpeaker: "Mixed track",
    participants: "One track per participant",
    tracks: (count: number) =>
      count === 1
        ? "1 participant with a separate recording"
        : `${count} participants, each with a separate recording`,
    choose: "Choose WAV files",
    member: "Roster member",
    selectMember: "Select a member",
    mixedHelp: "One recording appears as a single track.",
    tracksHelp:
      "Select the roster member for each file. Tracks start at the same time.",
    wav: "16-bit PCM WAV, up to 8 files, 60 minutes per track and 512 MiB total.",
    download: (size: string) =>
      `First import downloads up to ${size} MiB for local transcription.`,
    consent:
      "Everyone recorded agreed to the recording and its use in this import.",
    keepAudio: `Keep ${appName}’s copy of the audio after transcription`,
    privacy: `Only you can open this transcript on this computer. ${appName} deletes its audio copy after transcription by default.`,
    start: "Start transcription",
    cancel: "Cancel",
    cancelJob: "Cancel import",
    transcript: "Transcript",
    showOriginal: "Show original text",
    segmentActions: (time: string) => `Actions for segment at ${time}`,
    renameSpeaker: "Rename speaker",
    speakerName: "Speaker name",
    renameHint: "The name will change throughout this meeting's transcript.",
    editSegment: "Edit segment text",
    segmentText: "Segment text",
    saveEdit: "Save",
    more: "More transcript",
    noSpeech: "No speech detected.",
    noAudio: `No audio copy in ${appName}.`,
    deletedTranscript: "Transcript deleted.",
    updateCore: "Update the desktop core to use meeting recordings.",
    requestFailed: "Could not complete the meeting request.",
    status: {
      importing: "Importing",
      processing: "Transcribing locally",
      failed: "Failed",
      ready: "Ready",
    },
    failure: {
      invalid_audio:
        "Could not read the recording. Use 16-bit PCM WAV, mono or stereo, at 8 to 48 kHz. Up to 60 minutes per file and 512 MiB total.",
      storage: `${appName} could not save or remove its meeting files.`,
      download: "Could not download or verify the local transcription files.",
      engine: "Local transcription failed while processing the recording.",
      timeout: "Transcription reached the 45-minute limit.",
      cancelled: `Import cancelled. ${appName} removed its audio copy.`,
      interrupted: `The host stopped during import. ${appName} removed its audio copy.`,
    },
    refusal: {
      title: "Enter a meeting title of up to 120 characters.",
      date: "Enter a valid meeting date.",
      consent: "Confirm that everyone recorded agreed.",
      track_count: "Choose between one and eight recording files.",
      audio_path: "Choose a different WAV file for each track.",
      roster:
        "Choose a different project roster member for each participant track.",
      transcript_unavailable: "This transcript is no longer available to edit.",
      speaker_name: "Enter a speaker name of up to 160 characters.",
      speaker_track: "This track is missing from the transcript.",
      segment_text: "Enter segment text of up to 500 characters.",
      segment_index: "This segment is missing from the transcript.",
      busy: "An import is already running on this computer.",
      missing: "This project or meeting is no longer available.",
      storage: "Could not access private meeting storage.",
      full: "This project has 100 meetings. Delete one to import another.",
      unsupported: "Local transcription is available on 64-bit Linux hosts.",
    },
    deleteMenu: "Delete",
    deleteItem: {
      audio: "Audio",
      transcript: "Transcript",
      meeting: "Meeting",
    },
    remove: {
      audio: "Delete audio",
      transcript: "Delete transcript",
      meeting: "Delete meeting",
    },
    confirmRemove: {
      audio: `Delete ${appName}’s copy of the recording? Your original file stays where you selected it.`,
      transcript: "Delete this transcript?",
      meeting: `Delete this meeting and its audio and transcript from ${appName}?`,
    },
    sample: {
      daily: "Release readiness daily",
      planning: "Weekly planning",
      pm: "Project lead",
      lead: "Developer",
      lines: [
        "The desktop build is ready for review. What is still open for the phone layout?",
        "The settings menu is done. I’m checking the project list at narrow widths today.",
        "Please share the screenshots here before we hand the build off.",
        "I’ll add the screenshots after the browser checks finish.",
      ],
    },
  },

  team: {
    loading: "Loading team activity…",
    loadFailed: "Could not load team activity.",
    retry: "Retry",
    owner: "You",
    unknownAgent: "unknown agent",
    missing: "This item is no longer in the project team.",
    /** A task opened from a search whose read was refused. */
    taskLoadFailed: "Could not load the task.",
    /** Local time of an event the concept adds, `HH:MM`. */
    now: () => clock.format(new Date()),
    /** A time the core recorded: «2:05 PM» today, «Dec 12, 2:05 PM» before. */
    at: (iso: string) => wholeDay(moment(iso)),
    ago,
    /** tasks.md 2.4: the holder stopped and did not return the task. */
    stop: {
      turnEnded: "turn ended, the task is not handed in",
      silent: (minutes: number) =>
        `no sign of work for ${numbers.format(minutes)} min`,
      exited: "the agent has exited, the task is not handed in",
      exitedGoesOn: `the agent has exited, ${appName} will start it again`,
      needsAnswer: "waits for your answer",
      needsApproval: "waits for your permission",
      limit: "limit used up",
      limitUntil: (time: string) => `limit used up until ${time}`,
      limitDue: (time: string) =>
        `the limit was due to reset (${time}), the agent did not go on`,
      limitReset: "the limit has reset, but the agent did not go on",
      noAccount: "limit used up, no other account",
      noAccountUntil: (time: string) => `no free account until ${time}`,
      noAccountGoesOn: (time: string | null) =>
        `no free account, ${appName} will try again${time ? ` after ${time}` : ""}`,
      unanswered: (program: string) =>
        `did not move to another account: ${program} did not say who is signed in there`,
      waitOver: "the wait is over, start the agent again",
      tryFailed: "the try after the limit reset failed, start the agent",
      ceiling: "subscription ceiling reached",
      share: "the project used up its limit on the account",
      overflow: "overflow account over its maximum",
      resetsAt: (bound: string, time: string) =>
        `${bound}, resets ${atReady(time)}`,
      stoppedSince: (words: string, time: string) =>
        `${words}, stopped since ${time}`,
      goesOnAfter: (bound: string, time: string | null) =>
        `${bound}, goes on by itself after ${time ?? "the reset"}`,
      accountRemoved: "its account was removed from the project",
      byPerson: "stopped by you",
      byPersonAtLimit: "stopped by you, the limit was used up",
      resumedIdle: "session resumed, but the agent did not go on",
      startUnconfirmed: "start not confirmed",
      signedOut: "the account needs a new sign-in",
      turnFailed: "the answer broke off with an error",
      refused: "the model refused to answer because of the request's content",
      refusedReview:
        "review not finished: the model refused to answer because of the content",
      refusedNote: (role: string | null) =>
        `${appName} does not repeat such a request.${role ? ` ${role} decides what to do next.` : ""}`,
      unknown: "agent stopped working",
    },
    warning: {
      longCommand: (minutes: number) =>
        `one command has been running for ${numbers.format(minutes)} min`,
      repeating: "keeps repeating the same action",
      refusals: "keeps asking for what it is not allowed to do",
    },

    cards: {
      loading: "Loading…",
      failed: "Could not load the team.",
      account: (name: string) => `account ${name}`,
      states: "Agents by status",
      stateCount: (state: string, count: number) =>
        `${state}: ${numbers.format(count)}`,
    },

    summary: {
      open: "Open tasks",
      line: (agents: string, tasks: string, owner: number) =>
        [
          agents,
          tasks,
          ...(owner > 0 ? [`${numbers.format(owner)} waiting for you`] : []),
        ].join(" · "),
    },
    back: {
      board: "All tasks",
      roster: "All agents",
      task: (id: string) => `Back to task ${id}`,
      agent: (name: string) => `Back to ${name}`,
    },
    steps: {
      pm: "PM",
      lead: "Lead",
      worker: "Worker",
      review: "Review",
      merge: "Merge",
    } satisfies Record<TaskStep, string>,
    stepPosition: (index: number, total: number, step: string) =>
      `step ${numbers.format(index)} of ${numbers.format(total)}: ${step}`,
    taskStatus: {
      working: "in progress",
      waiting: "waiting",
      owner: "waiting for you",
      returned: "changes requested",
      failed: "checks failed",
      merged: "merged",
      closed: "closed",
    } satisfies Record<TaskStatus, string>,
    /** Shown on a task whose agent cannot move it now. */
    holderProblem: {
      stopped: "agent stopped",
      stuck: "agent stalled",
      no_account: "agent has no account",
      limit: "agent reached its usage limit",
      paused: "role paused",
    } satisfies Partial<Record<AgentState, string>>,
    tasks: {
      title: "Tasks",
      count: (count: number) =>
        counted(count, {
          one: "task",
          few: "tasks",
          many: "tasks",
          other: "tasks",
        }),
      pipeline: "Tasks by stage",
      onStep: (step: string, count: number) =>
        `${step}: ${counted(count, {
          one: "task",
          few: "tasks",
          many: "tasks",
          other: "tasks",
        })}`,
      empty: "No tasks yet",
      emptyText: "Tasks will appear here once the PM assigns them.",
      active: "In progress",
      merged: "Merged",
      closed: "Closed",
      holder: (name: string) => `now: ${name}`,
      showAll: (count: number) => `Show all (${numbers.format(count)})`,
      showFewer: "Show less",
      round: (round: number) => `review round ${numbers.format(round)}`,
    },
    board: {
      agentWorking: "agent working",
      columns: {
        backlog: "Backlog",
        todo: "To do",
        in_progress: "In progress",
        done: "Done",
      },
      newTask: "New task",
      edit: "Edit task",
      save: "Save",
      cancel: "Cancel",
      empty: "Plan and track your project’s tasks here.",
      noMatches: "No tasks match these filters.",
      emptyColumn: "No tasks",
      search: "Search by title or key",
      searchPlaceholder: "Search tasks",
      who: "Work by assignee",
      board: "Board",
      archived: "Archived",
      noArchived: "No archived tasks.",
      assignees: "Assignees",
      allAssignees: "All assignees",
      boardAssignees: "Board assignees",
      noBoardAssignees: "None on the board",
      unassigned: "Unassigned",
      labels: "Labels",
      allLabels: "All labels",
      labelsHint: "One label per line",
      title: "Title",
      description: "Description",
      status: "Status",
      parent: "Parent task",
      noParent: "None",
      subtasks: "Subtasks",
      none: "None",
      people: "People",
      agents: "Agents",
      addPerson: "Add person",
      personName: "Name",
      comments: "Comments",
      noComments: "No comments yet.",
      comment: "Comment",
      post: "Post comment",
      activity: "Activity",
      older: "Load older activity",
      showMore: "Show more",
      historyFailed: "Couldn’t load activity.",
      archive: "Archive task",
      archivePrompt: "Archive this task?",
      confirmArchive: "Archive",
      writeFailed: "Couldn’t save this change. Try again.",
      refused: "This change was refused.",
      offline: "Connection lost. Try again when connected.",
      denied: "You don’t have permission to make this change.",
      moved: "Task moved.",
      moveEarlier: "Move up",
      moveLater: "Move down",
      pr: "Pull request",
      prLink: "Pull request URL",
      ci: "Checks",
      checks: {
        none: "No checks",
        missing: "Waiting for checks",
        running: "Checks running",
        passed: "Checks passed",
        failed: "Checks failed",
        unavailable: "Checks unavailable",
      },
      events: {
        created: "Created task",
        updated: "Edited task",
        dispatched: "Assigned work",
        returned: "Handed in work",
        withdrawn: "Withdrew assignment",
        session_changed: "Changed session",
        reassigned: "Reassigned work",
        worker_ended: "Agent stopped working",
        worker_warned: "Warning",
        raised: "No response: PM told",
        head_changed: "Updated commit",
        dispatch_queued: "Queued dispatch",
        dispatch_settled: "Settled dispatch",
        review_split_called_off: "Split review called off",
        review_submitted: "Submitted review",
        finding_resolved: "Resolved finding",
        fix_verified: "Verified fix",
        same_maker_allowed: "Approved reviewer exception",
        review_carried: "Kept review",
        ci_updated: "Updated checks",
        merge_approved: "Approved merge",
        merged: "Merged",
        closed: "Closed",
        reopened: "Reopened",
        regression: "Reopened for a regression",
      },
      raisedToOwner: "No response: you were told",
      system: appName,
      taskArchived: "Archived task",
      notDoneSeen: "You saw what is not done",
      taskMoved: "Moved task",
      reordered: "Changed position",
      chooseAssignee: "Choose an assignee",
      removeAssignee: (name: string) => `Remove ${name}`,
      moveTask: (key: string) => `Move ${key}`,
      commentsCount: (n: number) =>
        counted(n, {
          one: "comment",
          few: "comments",
          many: "comments",
          other: "comments",
        }),
      subtasksCount: (done: number, total: number) =>
        `${numbers.format(done)}/${numbers.format(total)} subtasks`,
      person: (id: string) => `Person ${id}`,
    },
    sprint: {
      picker: "Sprint",
      allTasks: "All tasks",
      new: "New sprint",
      edit: "Edit sprint",
      create: "Create sprint",
      name: "Sprint name",
      startDate: "Start date",
      endDate: "End date",
      goal: "Goal",
      dateOrder: "End date must be on or after the start date.",
      states: { planned: "Planned", active: "Active", completed: "Completed" },
      startsIn: (days: number) =>
        `Starts in ${counted(days, { one: "day", few: "days", many: "days", other: "days" })}`,
      daysLeft: (days: number) =>
        `${counted(days, { one: "day", few: "days", many: "days", other: "days" })} left`,
      endsToday: "Ends today",
      ended: "End date passed",
      progress: (done: number, total: number) =>
        `${numbers.format(done)} of ${numbers.format(total)} done`,
      start: "Start sprint",
      activeAlready: (name: string) =>
        `You can start this after “${name}” is completed`,
      started: "Sprint started.",
      complete: "Complete sprint",
      destination: "Move unfinished tasks to",
      moving: "Tasks that will move",
      noneMoving: "No tasks will move.",
      staying: "Done and archived tasks stay here.",
      changed: "The list changed. Check it before completing the sprint.",
      destinationChanged: "Choose a planned sprint or the backlog.",
      finished: "Sprint completed.",
      completedElsewhere:
        "This sprint was completed elsewhere. Its saved outcome is shown below.",
      unassigned: "Not in a sprint",
      addNamed: (name: string) => `Add to ${name}`,
      remove: "Remove from sprint",
      assigned: "Task’s sprint updated.",
      noUnassigned: "No tasks without a sprint.",
      noTasks: "No tasks in this sprint.",
      loadFailed: "Couldn’t load sprints.",
      outcomeFailed: "Couldn’t load the sprint outcome.",
      previewFailed: "Couldn’t load the move list.",
      outcome: "Sprint outcome",
      movedTo: (name: string) => `Moved to ${name}`,
      missingSprint: "Another sprint",
    },
    task: {
      strictness: {
        title: "Task strictness",
        none: "not chosen",
        source: {
          task: "Set for this task",
          parent: "From the parent task",
          branch: "From the branch",
          project: "From the project",
          mixed: "From the parent task and the branch",
        },
        inherit: {
          parent: "Inherit from the parent task",
          branch: "Inherit from the branch",
          project: "Inherit from the project",
          mixed: "Inherit from the parent task and the branch",
        },
        inherited: (from: string, step: string) => `${from} (${step})`,
        destination: (branch: string, checks: string) =>
          `The ${branch} branch still needs its checks: ${checks}.`,
        ci: "CI",
        tests: {
          none: "No tests.",
          write: "Tests for the change, which need not be run.",
          own_change: "Tests for the change.",
          all: "Tests for the change, and the whole set passes before the merge.",
          first: "The test first, then the code.",
        },
        review: {
          none: "Nobody reviews the code.",
          session: (rounds: string) =>
            `Another agent reads the code, ${rounds}.`,
          vendor: (rounds: string) =>
            `A model of another provider reviews the code, ${rounds}.`,
          several: (rounds: string) =>
            `Models of two providers review the code separately, ${rounds}.`,
        },
        rounds: (count: number) =>
          count === 1 ? "one review round" : `up to ${count} review rounds`,
        waitsCi: "The merge waits for CI.",
        noCi: "The merge does not wait for CI.",
        noStep: "The project's merge settings apply.",
        apply: "Apply",
        cancel: "Cancel",
        said: (key: string, step: string) =>
          `Strictness of task ${key}: ${step}.`,
      },
      branch: "Branch",
      holder: "Currently with",
      folder: "Folder",
      noFolder: "No separate folder",
      folderDeleted: "Folder deleted",
      updated: "Updated",
      path: "Task path",
      history: "Handoffs",
      handoff: {
        assign: "assigned",
        return: "returned",
        replace: "agent replaced",
        merge: "merged",
        recall: "recalled",
        close: "closed",
        reopen: "reopened",
      } satisfies Record<HandoffKind, string>,
      cause: {
        restart: "restart",
        resume: "session resumed",
        move: "another account",
        handover: "handed to an agent in a different program",
        limit: "usage limit reached",
        exited: "process exited",
        replaced: "agent replaced",
        no_planner: "No PM or lead was left on the task.",
      } satisfies Record<ReplaceCause, string>,
      tookOver: (to: string, from: string) => `${to} took over from ${from}`,
      dispatchAuthorRunning:
        "Dispatch queued until the current generation stops",
      dispatchApprovalPending: "Dispatch waiting for owner approval",
      dispatchStoppedByPerson:
        "Dispatch waiting because a person stopped the agent",
      dispatchRefused: "Dispatch refused",
      historyNone: "No handoffs yet.",
      loading: "Loading the task…",
      stackedOn: "Stacked on",
      notDone: (item: string) => `Not done: ${item}`,
      /** An older client returned the task without a word on it. */
      notDoneUnsaid: "The agent did not say whether everything is done",
      pathLine: (holder: string, step: string) => `now: ${holder} · ${step}`,
      request: "Request",
      requestNone: "No request recorded.",
      words: "As said",
      said: (at: string | null, source: string | null) =>
        [at, source].filter(Boolean).join(", ") || "time not recorded",
      brief: "Brief",
      briefNone: "No brief.",
      briefMore: "Show the whole brief",
      briefLess: "Collapse the brief",
      messageKind: {
        question: "question",
        answer: "answer",
        notice: "event",
      } satisfies Record<Exclude<MessageKind, "note">, string>,
      delivery: {
        queued: {
          waiting: "waiting in the queue",
          nudge: "waiting for the agent to pause",
          on_read: "will read it when it checks mail",
          stopped: "agent stopped, will read it after start",
          owner: "for you",
        } satisfies Record<Delivery["reach"], string>,
        kept: {
          key: "waiting: the agent’s work may be billed to an API key",
          unknown: "waiting: it is not known who pays for the agent’s work",
          asking: "waiting: adehq is asking who pays for the agent’s work",
        },
        delivered: "delivered",
        acked: "read",
        failed: "not delivered",
      },
      askedYou: "question for you",
      messagesLine: (count: number, from: string) =>
        `${counted(count, {
          one: "message",
          few: "messages",
          many: "messages",
          other: "messages",
        })} · last from ${from}`,
      answer: {
        label: (asker: string) => `Your answer to ${asker}`,
        send: "Answer",
        sent: (asker: string) => `Answer to ${asker} sent.`,
        // While the text is still being written, and once it was sent
        // (tasks.md 3.6).
        closed: "This question is already closed. Your text has not been sent.",
        keep: "Save as a note",
        noted:
          "This question is already closed. Your text is kept in the task as a note.",
        notedWithoutTask:
          "This question is already closed. Your text was sent as a note.",
        // Beside the button while the client does not say who is signed in, and
        // once the answer is stored and waits (tasks.md 3.3).
        silent:
          "It is not known who is signed in to the agent's account. The turn after your answer may cost money.",
        waits: {
          saved: "Your answer is saved.",
          given: "The agent has your answer.",
          /** For an agent that was only brought back with its window. */
          rests:
            "Your answer is saved. The agent will read it when you write to it. That turn may cost money.",
          /** `goOn`: the name of that button. */
          payer: (goOn: string) =>
            `Your answer is saved. The agent gets it when you press “${goOn}” on its tab.`,
          /** `state`: what `delivery.kept` says of the letter. */
          and: (state: string) => `Your answer is saved and ${state}.`,
        },
      },
      write: {
        label: (holder: string) => `Write to ${holder}`,
        send: "Send",
        sent: (holder: string) => `Message to ${holder} saved.`,
        offline:
          "No connection to the core, or the task is still being read again: nothing was sent. The text stays in the field; send it again once the task is updated.",
        waiting:
          "The tasks are being read again after reconnecting. You can send once they are updated; the text stays in the field.",
      },
      rounds: "Review rounds",
      roundOf: (round: number) => `Round ${numbers.format(round)}`,
      roundWithParts: (round: number, max: number, parts: number) =>
        `Round ${numbers.format(round)} of ${numbers.format(max)}, ${numbers.format(parts)} ${parts === 1 ? "part" : "parts"}`,
      reviewPart: (round: number, part: number, total: number, scope: string) =>
        `Round ${numbers.format(round)}, part ${numbers.format(part)} of ${numbers.format(total)} · ${scope}`,
      reviewHold: {
        whole: (name: string) =>
          `${name} is still reviewing this task. Wait for their answer or recall the reviewer.`,
        part: (name: string) =>
          `${name} is reviewing this part. Wait for their answer or recall the reviewer.`,
        count: (count: number) =>
          count === 1
            ? "1 part left to review."
            : `${numbers.format(count)} parts left to review.`,
        unassigned:
          "Nobody is reviewing the remaining parts yet. Wait until a reviewer gets them, or call off the split review.",
        recall: "Recall reviewer",
        callOff: "Call off split review",
        keepReview: "Keep the review",
        calledOff: "Split review called off",
        consequence:
          "The answers stay in the history. If this same commit was approved as a whole before, that approval counts again. If not, the task needs a new review.",
        needsReview:
          "The answers stay in the history. The task needs a new review.",
      },
      reviewAttempt: "Review attempt",
      reviewNoAnswer: "no answer",
      roundLimit: (used: number, max: number) =>
        `Review rounds: ${numbers.format(used)}, limit ${numbers.format(max)}. Another one needs your permission.`,
      allowRound: "Allow one more round",
      roundAllowed: "One more round allowed.",
      partPlan: (
        {
          round,
          declared,
          submitted,
        }: { round: number; declared: number; submitted: number },
        max: number,
      ) =>
        [
          `Round ${numbers.format(round)} of ${numbers.format(max)}, ${numbers.format(declared)} ${declared === 1 ? "part" : "parts"}`,
          ...(submitted < declared
            ? [`${numbers.format(declared - submitted)} left to review`]
            : []),
        ].join(" · "),
      roundsUsed: (used: number, max: number) =>
        `rounds in this opening: ${numbers.format(used)} of ${numbers.format(max)}`,
      reviewLine: (
        rounds: number,
        verdict: string,
        open: number,
        plan?: string,
      ) =>
        [
          plan ?? `rounds: ${numbers.format(rounds)}`,
          verdict,
          ...(open > 0 ? [`open blocking: ${numbers.format(open)}`] : []),
        ]
          .filter(Boolean)
          .join(" · "),
      verdictOf: {
        approve: "approved",
        changes: "changes requested",
      },
      maker: {
        anthropic: "Anthropic",
        openai: "OpenAI",
        google: "Google",
        alibaba: "Alibaba",
        deepseek: "DeepSeek",
        zhipu: "Zhipu",
        unknown: "unknown provider",
      } satisfies Record<Maker, string>,
      makers: (names: string) => `model: ${names}`,
      stale: (commit: string) => `for the older commit ${commit}`,
      staleReport: "for the earlier report",
      carried: (commit: string) => `review carried from ${commit}, same change`,
      fixCheck: "fix checked by the lead",
      fixCause: {
        findings: "for findings",
        ci: "after failed checks",
        conflict: "after a rebase conflict",
      },
      outside: (files: string) => `files outside the reviewed change: ${files}`,
      whyBounded: (why: string) => `why the fix is still bounded: ${why}`,
      sameMaker: (why: string) => `same model provider: ${why}`,
      reported: (ids: string) => `findings: ${ids}`,
      filesNamed: "every changed file named in the report",
      filesUnnamed: (files: string) => `not named in the report: ${files}`,
      report: "Report",
      reportOf: (what: string) => `Report: ${what}`,
      reportFailed: "The report did not load.",
      reportGone: "The report is no longer kept.",
      severities: "Severity by round",
      findingAction: {
        fixed: (ref: string) => `fixed: ${ref}`,
        backlog: (ref: string) => `deferred to ${ref}`,
        dropped: (ref: string) => `dropped: ${ref}`,
      } satisfies Record<FindingAction, (ref: string) => string>,
      findingOpen: "not settled",
      attempts: "Attempts",
      attempt: (run: string, attempt: number) =>
        `run ${run}, attempt ${numbers.format(attempt)}`,
      superseded: "superseded by a rerun",
      pullRequest:
        "this run was for a pull request; merging needs a run of the branch",
      pullRequestOnly:
        "needs a run of the branch; the pull request run does not count",
      doesNotCount: (why: string) => `does not count: ${why}`,
      refused: {
        conclusion: "did not pass",
        app: "not a GitHub Actions job",
        run_head: "a run of another commit",
        repository: "a run from a fork",
        workflow: "another workflow file",
        event: "the event does not match",
        ref: "the branch does not match",
        runner: "the wrong runner",
        malformed: "GitHub's answer is incomplete",
      } satisfies Record<CheckRefusal, string>,
      ciState: {
        none: "The project's rules need no checks.",
        missing: "Not every required check has a result on this commit.",
        running: "Checks are running.",
        passed: "Checks passed.",
        failed: "Checks failed.",
        unavailable: "GitHub is not answering now.",
      } satisfies Record<NonNullable<Task["ci"]>, string>,
      ciShort: {
        none: "not needed",
        missing: "no result",
        running: "running",
        passed: "passed",
        failed: "failed",
        unavailable: "GitHub not answering",
      } satisfies Record<NonNullable<Task["ci"]>, string>,
      /** Beside the CI state while a check stands still (tasks.md 5.3). */
      standing: {
        short: {
          not_started: "not started",
          no_change: "no change",
          approval: "waiting for approval",
        } satisfies Record<NonNullable<Task["ciStanding"]>["state"], string>,
        not_started: (check: string, at: string) =>
          `The check ${check} has not started. Nothing has changed since ${at}.`,
        no_change: (check: string, at: string) =>
          `The check ${check} started, but nothing has changed since ${at}.`,
        approval: (check: string, at: string, yours: boolean) =>
          yours
            ? `GitHub holds ${check} until you approve it, since ${at}.`
            : `GitHub holds ${check} until a person approves it, since ${at}.`,
        open: "Open on GitHub",
      },
      noChecks: "This repository has no checks",
      mergeItems: "Merge conditions",
      mergeWhole: "Conditions for the whole merge",
      memberItems: (key: string) => `Conditions of task ${key}`,
      stack: (keys: string) => `Stack: ${keys}`,
      mergeItem: {
        base_contained: "branch has the latest target branch",
        ci_passed: "checks passed",
        head_is_tip: "commit is the branch tip",
        worktree_clean: "everything saved in the working folder",
        review_approved: "review approved",
        review_independent: "a model from another provider",
        findings_settled: "all findings settled",
        files_named: "files named in the report",
        no_attribution: "no AI signature in commits",
      } satisfies Record<MergeItemName, string>,
      itemState: {
        pass: "yes",
        fail: "no",
        pending: "waiting",
        not_required: "not needed",
      },
      mergeReason: {
        behind: "the target branch moved ahead",
        stack_order: "the stack's tasks are out of order",
        nothing_to_merge: "nothing to merge",
        target_unknown: "target branch not found",
        missing: "the check has no result on this commit",
        running: "checks still running",
        unavailable: "GitHub did not answer",
        conclusion: "a check did not pass",
        app: "not a GitHub Actions job",
        run_head: "a run of another commit",
        repository: "a run from a fork",
        workflow: "another workflow file",
        event: "the event does not match",
        ref: "the branch does not match",
        runner: "the wrong runner",
        malformed: "GitHub's answer is incomplete",
        moved: "the branch has a newer commit",
        no_branch: "no branch",
        dirty: "unsaved changes in the working folder",
        none: "no review yet",
        review_in_progress: "review still in progress",
        parts_pending: "review parts still pending",
        stale: "review for an older commit",
        changes: "review requests changes",
        other_content: "what merged is not what was approved",
        same_role: "the reviewer did the task, another one is needed",
        same_vendor:
          "the reviewer is from the same provider, one from another is needed",
        unknown_vendor:
          "the reviewer's provider is unknown, one from a known, different provider is needed",
        open: "findings not settled",
        unnamed: "not every file named in the report",
        found: "an AI signature in a commit",
      },
      failing: (count: number) => `not met: ${numbers.format(count)}`,
      approvedBy: (by: string, at: string) => `merge approved by ${by}, ${at}`,
      notApproved: "The merge is not approved yet.",
      noApproval: "Nobody approved the merge.",
      unapproved: "merged without a check",
      method: (method: string) => `method: ${method}`,
      methods: {
        ff: "fast-forward",
        merge: "merge commit",
        squash: "one commit",
        none: "no commit",
        other: "by hand, not as approved",
      } satisfies Record<MergeMethod, string>,
      mergeCommits: (commits: string) => `commits: ${commits}`,
      closeTitle: "How it closed",
      outcome: {
        merged: "merged",
        abandoned: "cancelled",
        superseded: "superseded",
        unknown: "outcome unknown",
      } satisfies Record<TaskOutcome, string>,
      supersededBy: (key: string) => `superseded by task ${key}`,
      closedBy: (by: string, at: string) => `closed by ${by}, ${at}`,
      notRecorded: "not recorded",
      typed: "typed by hand",
      closeField: {
        gate: "Checks at merge",
        first_gate: "First checks",
        reviews: "Independent reviews",
        verdict: "Last verdict",
        accepted: "Accepted by",
        serious: "Blocking findings",
        findings: "What became of findings",
        rollback: "Rollbacks",
        commits: "Commits",
        size: "Size",
      } satisfies Record<CloseField, string>,
      closeValue: {
        gate: { pass: "passed", fail: "failed", none: "not required" },
        accepted: { review: "review", lead: "lead" },
        findings: (f: {
          fixed: number | null;
          backlog: number | null;
          dropped: number | null;
          open: number | null;
        }) =>
          [
            `fixed ${f.fixed === null ? "not recorded" : numbers.format(f.fixed)}`,
            `deferred ${f.backlog === null ? "not recorded" : numbers.format(f.backlog)}`,
            `dropped ${f.dropped === null ? "not recorded" : numbers.format(f.dropped)}`,
            `open ${f.open === null ? "not recorded" : numbers.format(f.open)}`,
          ].join(", "),
        noCommits: "none: the task handed in a report",
        size: (files: number, added: number, deleted: number) =>
          `${counted(files, {
            one: "file",
            few: "files",
            many: "files",
            other: "files",
          })}, +${numbers.format(added)} −${numbers.format(deleted)}`,
      },
      actions: {
        label: "What to do with the task",
        recall: "Recall",
        close: "Close task",
        reopen: "Reopen",
        cancel: "Cancel",
        title: {
          recall: (key: string) => `Recall ${key}`,
          close: (key: string) => `Close ${key}`,
          reopen: (key: string) => `Reopen ${key}`,
        },
        hint: {
          recall:
            "The agent stops holding the task, and it goes back to whoever handed it over. The agent gets a notice.",
          close:
            "Unfinished work under the task is withdrawn. The task can be reopened.",
          reopen:
            "The task goes back to the last lead or PM. Earlier reviews and checks stay in the history.",
        },
        confirm: {
          recall: "Recall",
          close: "Close",
          reopen: "Reopen",
        },
        outcome: "How it ended",
        replacedBy: "Key of the task that replaced it",
        reason: "Reason",
        note: "Note, optional",
        regression: "The merged work broke something",
        recalled: (key: string) => `Task ${key} recalled.`,
        closed: (key: string) => `Task ${key} closed.`,
        reopened: (key: string) => `Task ${key} reopened.`,
      },
      mergedInto: "into the default branch",
      /** A replacement: the same role goes on in a new session. */
      newSession: (name: string) => `${name}: new session`,
      replaced: (from: string, to: string) => `${from} → ${to}`,
      messages: "Agent messages",
      messagesEmpty: "No messages about this task yet.",
      review: "Review",
      reviewNone: "No review yet.",
      reviewRound: (name: string, round: number) =>
        `${name}, round ${numbers.format(round)}`,
      verdict: {
        in_progress: "in progress",
        approved: "approved",
        changes: "changes requested",
      } satisfies Record<ReviewVerdict, string>,
      findings: "Findings",
      noFindings: "No findings.",
      severity: {
        blocking: "blocking",
        minor: "minor",
      } satisfies Record<FindingSeverity, string>,
      checks: "Checks",
      requiredChecks: "Required checks",
      checksHistory: "All runs on this commit",
      checksNone: "Checks have not run yet.",
      checksRun: (run: string, head: string) => `run ${run}, commit ${head}`,
      checkStatus: {
        queued: "queued",
        running: "running",
        passed: "passed",
        failed: "failed",
        missing: "no result",
        unavailable: "GitHub not answering",
      } satisfies Record<TaskCheckStatus, string>,
      checkItem: {
        queued: "queued",
        running: "in progress",
        passed: "passed",
        failed: "failed",
        missing: "no result",
        unavailable: "GitHub not answering",
      } satisfies Record<TaskCheckStatus, string>,
      checksHead: (head: string) => `commit ${head}`,
      targetItem: (target: string) => `branch has the latest ${target}`,
      targetReason: {
        behind: (target: string) => `${target} moved ahead`,
        target_unknown: (target: string) => `${target} not found`,
      },
      merge: "Merge",
      mergeStatus: {
        not_ready: "not ready",
        ready: "ready to merge",
        merged: "merged",
      } satisfies Record<MergeStatus, string>,
      mergeNote: {
        not_ready:
          "The latest commit needs an approved review and passing checks.",
        ready:
          "Review approved and checks passed. The lead will merge the task.",
        merged: "Merged after this commit passed its checks.",
      } satisfies Record<MergeStatus, string>,
      mergeCommit: (commit: string) => `commit ${commit}`,
    },
    roster: {
      title: "Agents",
      limits: "These agents' limits",
      count: (count: number) =>
        counted(count, {
          one: "agent",
          few: "agents",
          many: "agents",
          other: "agents",
        }),
      columns: {
        agent: "Agent",
        model: "Program and model",
        account: "Account",
        state: "Status",
        task: "Task",
      },
      live: {
        folder: "Folder",
        empty: "No roles are running",
        emptyText: "Add a role to start an agent for this project.",
        starting: "Starting role",
        makeRole: "Make a role",
        makeRoleReason:
          "We couldn’t find a conversation to continue from this plain terminal.",
        makeRoleAlternative: (program: string | undefined) =>
          `You can start a new role in ${program ?? "the same agent program"}.`,
        resumeAsRole: "Resume as a role",
        adoptionHint:
          "The terminal will stop, and the role will resume the conversation.",
        adoptionFreshHint: (program: string | undefined) =>
          `adehq found no conversation it can continue in this terminal. The terminal will stop and the role will start a new ${program ?? "agent program"} session with the same account and folder.`,
        confirmStop: "Stop the terminal even if the agent is still working",
        confirmStopHint:
          "Leave this unchecked to keep the terminal running. You can confirm after the reply finishes.",
        adoptionErrors: {
          adoption_source_changed:
            "The terminal's session changed. Reopen this form from the agent's row.",
          adoption_account_unknown:
            "adehq couldn’t match this agent to a registered account.",
          adoption_foreground_unavailable:
            "Could not identify the foreground agent in this plain terminal.",
          adoption_windows:
            "Windows does not yet support identifying the foreground agent for adoption.",
          adoption_checkout_root:
            "The agent must be running at the root of this project or one of its worktrees.",
          adoption_account_outside_plan:
            "This agent’s account is not among the project’s accounts.",
          adoption_transcript_unavailable:
            "Could not read the session files for this agent.",
          adoption_session_ambiguous:
            "Another open plain terminal on the same account and folder could own this conversation.",
          adoption_hooks_unavailable:
            "This Codex installation cannot verify the resumed session.",
          adoption_survivors:
            "The old process may still be running. The conversation is saved on disk.",
          lease_held: "Another role already holds this session.",
          session_busy: "Another role is using this session. Try again later.",
          outside_authority:
            "This session is managed by a launcher outside adehq.",
        } as Record<string, string>,
        startNew: "Start a new role",
        firstTaskNow:
          "The agent reads this first task at startup and uses the account's limit to answer. You can edit or clear it.",
        firstTaskNone:
          "The agent starts without a message and waits for you to write.",
        launchUnavailable: (client: string) =>
          `Starting a role in ${client} is currently unavailable.`,
        enableTeam: "Switch to team mode and add a role",
        enableTeamAdoption: "Switch to team mode and make a role",
        enableTeamHint: "Team mode lets this project keep more than one role.",
        waiting: "Waiting to start",
        /** A role in the sentences below; its own title can be any word. */
        agentNamed: (title: string) => `Agent “${title}”`,
        /** None of the project's accounts starts the role's program. */
        nobody: (title: string, client: string) =>
          `${title} is not started: none of the project's accounts is available for ${client}. Choose an account.`,
        /** The project's accounts are only full, so the role waits for a person. */
        full: (title: string, until?: string) =>
          `${title} is not started: the project's accounts have run out of limit.${until ? ` You can start it after ${moment(until)}.` : ""}`,
        accountAtLaunch: "Chosen at launch",
        start: (title: string) => `Start “${title}”`,
        startFresh: (title: string) => `Start “${title}” with a new session`,
        startShort: "Start",
        remove: (title: string) => `Remove the “${title}” role`,
        removeShort: "Remove",
        loading: "Reading the project’s roles…",
        failed: "The roles did not load.",
        /** The agents a role started, folded under its row. */
        branch: {
          of: (title: string) => `Under “${title}”:`,
          none: "No agents",
          working: (count: number) =>
            `${numbers.format(count)} ${roleState.running.toLowerCase()}`,
          free: (count: number) =>
            `${numbers.format(count)} ${roleState.idle.toLowerCase()}`,
          stopped: (count: number) =>
            `${numbers.format(count)} ${roleState.ended.toLowerCase()}`,
          attention: (count: number) =>
            `${numbers.format(count)} ${count === 1 ? "needs" : "need"} attention`,
          removed: "Removed",
        },
      },
      noTask: "no task",
      moreTasks: (count: number) => `and ${numbers.format(count)} more`,
      add: "Add role",
      missingPm: "The team has no PM",
      addPm: "Add a PM",
      manage: (name: string) => `Manage ${name}`,
      pausedAt: (time: string) => `paused since ${time}`,
      pauseHint:
        "Pausing stops supervision and closes the terminal. The brief and history are kept.",
      pausedHint:
        "This role is idle and uses no quota. Resume it when you need it again.",
      leadStays:
        "The development lead assigns tasks and stays on the team. You can pause the role.",
      removed: "Removed roles",
      removedAt: (time: string) => `removed at ${time}`,
    },
    /** ADE-182: «Агенты» in the rail, the roles of every project. */
    global: {
      nextAccount: (account: string) => `Next: ${account}`,
      loading: "Reading the projects' roles…",
      summary: (roles: number, projects: number) =>
        `${counted(roles, {
          one: "role",
          few: "roles",
          many: "roles",
          other: "roles",
        })} in ${counted(projects, {
          one: "project",
          few: "projects",
          many: "projects",
          other: "projects",
        })}`,
      empty: "No roles yet",
      agentsNotStarted: "No agents have started",
      emptyText: "Start an agent in a project to see it here.",
      teamless: "Projects without roles",
      withoutConfiguredAgents: "Projects without configured agents",
      noRoles: "no roles",
      agentNotStarted: "Agent not started",
      openProject: "Open project",
      outsideRole: "outside a role",
      handStarted: "Started by hand",
      makeAgent: "Make it the project agent",
      startNewAgent: "Start a new agent",
      makeAgentReason:
        "We couldn’t find a conversation to continue from this plain terminal.",
      makeAgentAlternative: (program: string | undefined) =>
        `You can start a new session in ${program ?? "the same agent program"}.`,
      adoptionHint:
        "The terminal will stop, and the project agent will resume the conversation.",
      adoptionFreshHint: (program: string | undefined) =>
        `The terminal will stop and the project agent will start a new ${program ?? "agent program"} session with the same account and folder.`,
      handSummary: (agents: number, single = false) =>
        `${counted(agents, { one: "agent", few: "agents", many: "agents", other: "agents" })} ${single ? "started by hand" : "outside roles"}`,
      failed: "The roles could not be read",
      retry: "Try again",
    },
    roles: {
      pm: "PM",
      lead: "Lead",
      worker: "Worker",
      reviewer: "Reviewer",
      standing: "Standing role",
    } satisfies Record<AgentRole, string>,
    clients: {
      claude: "Claude",
      codex: "Codex",
      antigravity: "Antigravity",
      qwen: "Qwen",
    } satisfies Record<ClientId, string>,
    clientModel: (client: string, model: string) => `${client} · ${model}`,
    agentState: {
      working: "working",
      reviewing: "reviewing",
      waiting: "waiting",
      idle: "idle",
      restarting: "restarting",
      stuck: "stalled",
      stopped: "stopped",
      limit: "limit reached",
      no_account: "no account",
      starting: "starting",
      paused: "paused",
    } satisfies Record<AgentState, string>,
    noAccount: "no account",
    stateDetail: (state: string, detail: string) => `${state} · ${detail}`,
    stuckFor: (minutes: number) =>
      `no output for ${numbers.format(minutes)} min`,
    limitUntil: (time: string) => `resets ${atReady(time)}`,
    agent: {
      role: "Role",
      model: "Model",
      account: "Account",
      task: "Task",
      noTask: "no task",
      hint: {
        stuck: (minutes: number) =>
          `No output for ${numbers.format(minutes)} min. Restarting usually helps and keeps the same session and tab.`,
        limit: (account: string, reset: string | null) =>
          reset
            ? `Account ${account} reached its limit. It resets ${atReady(reset)}. You can switch accounts.`
            : `Account ${account} reached its limit. You can switch accounts.`,
        no_account: "Choose an account to let this agent work.",
        stopped:
          "This agent is stopped. Its task will wait until you start or replace it.",
        starting:
          "The role is starting and reading its brief and first assignment.",
        paused: (time: string) =>
          `Paused since ${time}. This role uses no quota. Resume it from the agent list.`,
        removed: (time: string) =>
          `Removed at ${time}. Its terminal recording and conversation are here. Add a role with the same name to resume its history.`,
      },
      controls: "Manage agent",
      stop: "Stop",
      start: "Start",
      restart: "Restart",
      replace: "Replace",
      changeModel: "Change model",
      changeAccount: "Switch account",
      chooseAccount: "Choose account",
      views: "Agent view",
      terminal: "Terminal",
      dialogue: "Conversation",
      screen: "Terminal screen",
      replay: "Replay",
      replayLabel: "Replay the terminal recording from the start",
      recording: "demo recording",
      busy: "working…",
      dialogueEmpty: "No messages yet.",
      composer: (name: string) => `Message ${name}`,
      send: "Send",
    },
    confirm: {
      note: "This demo updates sample data only.",
      cancel: "Cancel",
      stop: {
        title: (name: string) => `Stop ${name}?`,
        text: (task: string | null) =>
          task
            ? `The agent will stop working on ${task}. The task stays assigned until you start or replace the agent.`
            : "The agent will stop its current work.",
        confirm: "Stop",
      },
      restart: {
        title: (name: string) => `Restart ${name}?`,
        text: "The current step will stop. The agent will keep its session, tab, history, and task.",
        confirm: "Restart",
      },
      replace: {
        title: (name: string) => `Replace ${name}?`,
        text: (task: string | null) =>
          task
            ? `A new session will take over the role, task ${task}, its messages, and branch. This session will stop.`
            : "A new session will take over the role. This session will stop.",
        choice: "Replace with",
        confirm: "Replace",
      },
      model: {
        title: (name: string) => `Model for ${name}`,
        text: "The new model will be used for the next reply.",
        choice: "Model",
        current: "current",
        confirm: "Change model",
      },
      account: {
        title: (name: string) => `Account for ${name}`,
        text: "The agent will restart with this account in the same tab.",
        choice: "Account",
        usage: roleQuotaUsage,
        none: "There are no accounts for this agent’s program.",
        exhausted: (reset: string | null) =>
          reset ? `limit reached, resets ${atReady(reset)}` : "limit reached",
        confirm: "Switch account",
      },
    },
    done: {
      stop: (name: string) => `${name} stopped.`,
      start: (name: string) =>
        `${name} is starting in the same session and tab.`,
      started: (name: string) => `${name} started in the same session and tab.`,
      restart: (name: string) =>
        `${name} is restarting in the same session and tab.`,
      restarted: (name: string) =>
        `${name} restarted in the same session and tab.`,
      replace: (name: string, from: string, to: string) =>
        `${name}: new session, ${from} → ${to}.`,
      limit: (name: string, account: string) =>
        `${name} stopped because account ${account} reached its limit.`,
      noAccount: (name: string) =>
        `${name} could not start without an account.`,
      model: (name: string, model: string) => `Model for ${name}: ${model}.`,
      account: (name: string, account: string) =>
        `Account for ${name}: ${account}.`,
      sent: (name: string) => `Message sent to ${name}.`,
      queued: (name: string) => `${name} is offline. Your message is queued.`,
      roleAdded: (name: string) => `${name} is starting.`,
      roleStarted: (name: string) => `${name} is running.`,
      rolePaused: (name: string) => `${name} is paused.`,
      roleResumed: (name: string) => `${name} resumed and is starting.`,
      roleRemoved: (name: string) =>
        `${name} was removed. Its history is under Removed roles.`,
    },
    events: {
      stop: "■ Stopped by owner",
      start: "▶ Starting the same session",
      restart: "↻ Restarting the same session in the same tab",
      resumed: "✓ Session resumed",
      replace: (from: string, to: string) => `⇄ Replacing ${from} with ${to}`,
      replaced: "✓ New session took over the task and messages",
      limit: (account: string, reset: string | null) =>
        reset
          ? `Account ${account} reached its limit. Resets at ${reset}.`
          : `Account ${account} reached its limit.`,
      noAccount: "Could not sign in. Choose an account for this agent.",
      model: (from: string, to: string) => `Model: ${from} → ${to}`,
      account: (from: string, to: string) => `Account: ${from} → ${to}`,
      message: (text: string) => `› Message from owner: ${text}`,
      roleStart: (model: string) => `▶ Starting role: ${model}, brief read`,
      roleBack: "▶ Role restored with its history",
      rolePause: "■ Role paused: supervision ended and terminal closed",
      roleResume: "▶ Role resumed from its restart file",
      roleRemove: "■ Role removed from the team and terminal closed",
      started: "✓ Role running",
    },

    roleForm: {
      title: "Add role",
      who: "Who this is in the team",
      intro:
        "A standing role works continuously in its own area. The lead starts workers as tasks come up.",
      area: "Area",
      areas: {
        development: "Development",
        design: "Design",
        marketing: "Marketing",
        content: "Content",
        outreach: "Communications",
        devops: "DevOps",
        other: "Other",
      } satisfies Record<RoleArea, string>,
      areaHints: {
        development: "code, fixes, and features",
        design: "screen designs and approvals",
        marketing: "ads, campaigns, and results",
        content: "copy, images, and posts",
        outreach: "conversations with people outside the team",
        devops: "servers, deployments, and checks",
        other: "enter a custom area below",
      } satisfies Record<RoleArea, string>,
      name: "Role name",
      nameHint: "Up to 40 characters, such as Support.",
      model: "Program and model",
      modelHint:
        "adehq uses Claude Opus for standing roles unless you choose another model.",
      account: "Account",
      accountHint: "Usage matches the Limits page.",
      accountHintPlanned:
        "Usage matches Limits and includes the roles already planned for this project.",
      usage: roleQuotaUsage,
      spent: (reset: string | null) =>
        reset ? `limit reached, resets ${atReady(reset)}` : "limit reached",
      noAccounts: (program: string) =>
        `There are no accounts for ${program}. Choose a different model.`,
      reason: "Why this role is ongoing",
      reasons: {
        account: "Its own account, such as an ad platform, store, or service",
        channel: "Its own chat, inbox, or social channel",
        schedule: "Scheduled work, such as reports, posts, or checks",
        queue: "A work queue from other roles",
        approval: "Your approval for designs, copy, or budgets",
      } satisfies Record<StandingReason, string>,
      reasonNote:
        "If none apply, the lead can assign the work to a worker when it comes up.",
      instruction: "First assignment",
      instructionHint:
        "Optional. The role gets this assignment as soon as it starts.",
      plan: "What happens next",
      by: {
        pm: "Project PM",
        newPm: "New project PM",
        ade: "adehq",
      },
      steps: {
        brief: "Role brief: area, reason, and first assignment",
        launch: (model: string, account: string | null) =>
          account ? `Start: ${model}, account ${account}` : `Start: ${model}`,
        roster: "Add the role to the team",
        watch: "adehq restarts the role after a crash or reboot",
      },
      withProject:
        "This role starts with the project when you select Yes, create.",
      cost: "Estimated cost",
      week: (account: string, before: number, after: number) => {
        const now = quotaRemaining(before);
        const next = quota.amount(quotaRemaining(after));
        return `${account}: ${now > 0 ? weeklyQuotaLeft(now) : "weekly limit reached"}, ${next === null ? "this role is expected to use it up" : `about ${next} left with this role`}`;
      },
      weekUnknown: (account: string) =>
        `${account}: no weekly usage estimate for this role yet`,
      reset: (time: string) => `resets ${atReady(time)}`,
      money: (usd: number) =>
        `About ${dollars.format(usd)} per 7 days at API prices, based on median usage for standing roles on this model.`,
      moneyUnknown:
        "No cost estimate for this model yet. There is no usage data.",
      idle: "A standing session uses tokens even when idle.",
      noRoom: (account: string, reset: string | null) =>
        reset
          ? `No room on ${account} until it resets ${atReady(reset)}. Choose another account.`
          : `${account} has too little weekly quota left. Choose another account.`,
      tight: (account: string) =>
        `${account} is near its limit and may run out before the week ends.`,
      revive: (name: string, time: string) =>
        `${name} was removed at ${time}. A new session will reuse its folder and history.`,
      errors: {
        empty: "Enter a role name.",
        long: "The name must be 40 characters or fewer.",
        taken: (name: string) => `The team already has a role named ${name}.`,
        paused: (name: string) =>
          `${name} is paused. Resume it from the agent list.`,
        reason: "Choose why this role is ongoing.",
        account: "Choose an account with quota available.",
      },
      confirm: "Yes, add role",
      cancel: "Cancel",
      note: "This demo only adds the role to sample data.",
    },

    roleActions: {
      pause: "Pause role",
      resume: "Resume role",
      remove: "Remove role",
      steps: "In order",
      pauseTitle: (name: string) => `Pause ${name}?`,
      pauseText:
        "The role will stop working and using quota. Its brief, restart file, and history will be kept.",
      holdsTask: (task: string) =>
        `Task ${task} will wait until you resume the role.`,
      leadPause:
        "Workers will get no new assignments while the lead is paused.",
      resumeTitle: (name: string) => `Resume ${name}?`,
      resumeText:
        "A new session will start from the role's restart file and continue its history.",
      removeTitle: (name: string) => `Remove ${name}?`,
      removeText:
        "The role will leave the team. Its folder and history will stay under Removed roles.",
      removeBack: "Add a role with the same name to continue its history.",
      unwatch: "Stop supervising the role so adehq does not restart it",
      mark: "Mark the role paused on the team roster with the check date",
      close: "Close the role's terminal and keep the restart file",
      unlist: "Remove the role from the team and keep its folder",
      restore: "Start the role from its restart file",
      unmark: "Clear the paused status on the team roster",
      watch: "Restore supervision",
      order:
        "Supervision stops before the terminal closes so adehq does not treat it as a crash and restart it.",
      notMember:
        "This pauses the role. To stop only the current agent, use its agent card.",
      confirmPause: "Pause",
      confirmResume: "Resume role",
      confirmRemove: "Remove role",
    },
  },

  wizard: {
    title: "New project",
    stepOf: (step: number, total: number) =>
      `Step ${numbers.format(step)} of ${numbers.format(total)}`,
    stepsLabel: "New project steps",
    steps: {
      name: "Name",
      code: "Code",
      agents: "Agents",
      plan: "Plan",
    },
    stepDone: (name: string) => `${name}: done`,
    cancel: "Cancel",
    back: "Back",
    next: "Next",
    fix: "Check the highlighted field.",
    name: {
      question: "What is the project called?",
      field: "Project name",
      folder: "Folder name in Latin characters",
      folderHint: (path: string) => `Project folder: ${path}`,
      errors: {
        empty: "Enter a project name.",
        folder:
          "Use up to 40 letters, digits, and hyphens. Use Latin letters only.",
        taken: (folder: string) =>
          `The folder ${folder} belongs to another project.`,
      },
      existing: (name: string) =>
        `This is the folder for ${name}. Add roles and agents in that project's Agents tab.`,
      openAgents: (name: string) => `Open the Agents tab for ${name}`,
    },
    code: {
      question: "Where is the code?",
      new: "New repository",
      newHint: "adehq will create the folder and repository",
      existing: "Existing repository",
      existingHint: "Enter a local folder or repository URL",
      folder: "Project folder",
      worktrees: "Task worktrees",
      source: "Folder or URL",
      layout: "Projects share one folder, with worktrees beside them.",
      errors: {
        source: "Enter a folder or repository URL.",
      },
    },
    agents: {
      question: "Who is on the team?",
      team: "Team",
      always: "always on the team",
      pm: "PM",
      pmHint: "runs the project and talks to you",
      development: "Development",
      developmentHint: "gives tasks to workers and checks their work",
      added: "starts after you confirm",
      remove: (name: string) => `Remove ${name} from the team`,
      removeShort: "Remove",
      removed: (name: string) => `${name} was removed from the team.`,
      joined: (name: string) => `${name} was added to the team.`,
      workers: "The lead starts workers when tasks come up.",
      cost: (usd: number) => `about ${dollars.format(usd)} per 7 days`,
      total: (roles: number, usd: number) =>
        `${counted(roles, {
          one: "standing role",
          few: "standing roles",
          many: "standing roles",
          other: "standing roles",
        })} · about ${dollars.format(usd)} per 7 days`,
      loading: "Loading your accounts…",
      loadFailed: "Could not load accounts.",
      retry: "Retry",
    },
    plan: {
      question: (name: string) => `Create ${name}?`,
      answers: "Your choices",
      edit: "Edit",
      change: (step: string) => `Edit ${step}`,
      repoNew: (path: string) => `New repository in ${path}`,
      repoExisting: (source: string) => `Code from ${source}`,
      plan: "Plan",
      folder: "Folder and repository",
      pm: "Start the project PM and prepare its files",
      roles: (names: string) => `Roles: ${names}`,
      ready: "Readiness check",
      cost: (usd: number) =>
        `Cost: about ${dollars.format(usd)} per 7 days for the team. Standing sessions use tokens even when idle.`,
      create: "Yes, create",
      demo: "This demo does not create a project.",
    },
    introductions,
    core: {
      existingHint: "A folder with a Git repository on this computer",
      path: "Repository folder",
      pathError: "Enter the repository folder.",
      deferStart: {
        button: "Create without starting the agent",
        hint: "Start the agent later, once you have added an account.",
        /** Without a title it is the project's one agent. */
        hintFull: (title?: string, until?: string) =>
          `Start ${title ?? "the agent"} on the project's page${until ? ` after ${moment(until)}` : " once the limit resets"}.`,
        hintCharged: (title?: string) =>
          `Start ${title ?? "the agent"} on the project's page.`,
      },
      clone: "Clone from a URL",
      cloneHint: "Git repository over HTTPS or SSH",
      url: "Repository URL",
      urlEmpty: "Enter a repository URL.",
      cloneInTerminal:
        "Clone the repository in a terminal tab, then choose its folder.",
      mode: "How to work",
      team: "Team",
      teamHint: "The PM starts at once, Development waits for you to start it",
      single: "One agent",
      singleHint: "One agent without a team",
      nobody: "Start nobody for now",
      nobodyHint: "The project joins the list; you can add agents later.",
      agent: "Agent",
      agentHint: "works in the project folder",
      startsNow: "starts at once",
      waits: "waits to start",
      configure: (name: string) => `Set up: ${name}`,
      configureShort: "Set up",
      client: "Agent CLI",
      account: "Account",
      model: "Model",
      modelDefault: "default",
      launchOrder: "by launch order",
      /** ADE-664: a missing account or client is solved in the wizard itself. */
      setup: {
        add: "Add an account",
        open: "Open the accounts",
        other: "Choose another agent",
        title: (client: string) => `${client} accounts`,
        kept: "Your answers are kept. When everything is ready, the plan checks itself again.",
        /** On a device other than the computer running adehq. */
        remote:
          "The sign-in runs on the computer where adehq runs, and its browser opens there. If you are away from it, choose another agent or come back later; your answers are kept.",
        byHand: (program: string | undefined) =>
          `adehq cannot install ${program ?? "the agent program"} here. Open “How to install”, then return to this window.`,
        solved: "Done. The plan was checked again.",
      },
      resumed: "Continuing where you left off. Cancel starts over.",
      linkNotKept:
        "Type the link again: adehq does not keep it, because it can hold a password.",
      planLoading: "Checking the plan…",
      planFailed: "The core returned no plan.",
      writes: "What adehq will do",
      write: {
        root: (path: string) => `Create the projects folder ${path}`,
        dir: (path: string) => `Create the folder ${path}`,
        takeEmpty: (path: string) => `Use the empty folder ${path}`,
        git_init: "Create a Git repository on branch main",
        clone: (url: string | undefined, path: string) =>
          url
            ? `Clone ${url} into ${path}`
            : `Clone the repository into ${path}`,
        commit: (who?: string) =>
          who
            ? `Make an empty first commit as ${who}`
            : "Make an empty first commit",
        register: "Add the project to the list",
        registerFolder: (path: string) =>
          `Add the folder ${path} to the list without changing it`,
        role: (title: string, detail: string) => `${title}: ${detail}`,
        modelDefault: "default model",
        accountAtStart: "account chosen at the start",
        start: (title: string) => `Start “${title}”`,
      },
      done: "done",
      problems: "What stops it",
      problem: {
        gitConfigChecking: "Checking…",
        gitConfigRetry: "Check again",
        gitConfig: (file: string | null, line?: number) => {
          if (!file)
            return "Could not read your Git settings. Fix the file and try again.";
          const where = line === undefined ? file : `${file}, line ${line}`;
          return `Git cannot read your settings: ${where}. Fix the file and try again.`;
        },
        cloneUrl:
          "Use an HTTPS or SSH URL without a password, query, or fragment. Only SSH URLs can include a username.",
        key: (reason: string) => `The folder name does not fit: ${reason}`,
        noAccount: (client: string) => `${client} has no account`,
        /** The accounts that the new project will work on have none for the role. */
        listNone: (title: string, client: string) =>
          `${title} will not start: none of the accounts for new projects is available for ${client}. Choose an account for it, or start it later.`,
        listFull: (title: string) =>
          `${title} will not start now: the accounts for new projects have run out of limit.`,
      },
      blocked: "Resolve what stops it first.",
      changed: "The plan changed. Check the new plan and approve it again.",
      continue: "Yes, continue",
      startOn: "Yes, start",
      sending: "Sending…",
      progress: "Creating the project",
      steps: {
        folder: "Folder",
        repository: "Repository and first commit",
        clone: "Clone repository",
        register: "Project in the list",
        roles: "Roles",
        startPm: "PM start",
        startAgent: "Agent start",
      },
      stepState: {
        pending: "waiting",
        running: "running",
        done: "done",
        skipped: "skipped",
        failed: "failed",
      } as Record<string, string>,
      itemState: {
        pending: "waiting",
        done: "created, not started",
        kept: "kept",
        started: "started",
        started_lost: "start interrupted",
        failed: "not started",
      } as Record<string, string>,
      failed: {
        folder: "Could not create the folder",
        repository: "The repository was not created",
        clone: "Could not clone the repository",
        register: "The project was not added to the list",
        roles: "Creation unfinished: roles",
        start: (title: string) => `“${title}” did not start`,
      },
      next: {
        retry: "Retry",
        choose_another_name: "Another name",
        open_as_folder: "Open as an existing folder",
        open_project: "Open the project",
        choose_account: "Choose an account",
        restart: "Open the project",
      } as Partial<Record<string, string>>,
      signIn: "Sign in to the account in Settings, then retry.",
      install: "Install the agent program in Settings and try again.",
      cancel: "Cancel the creation",
      cancelled: "The creation was cancelled.",
      left: "Left on disk:",
      leftHint:
        "You can delete the folder by hand or open it again as an existing one.",
      dismiss: "Hide",
      pickAccount: "Choose an account",
      chooseFor: (title: string) => `Account for “${title}”`,
      rows: "New projects",
      row: {
        running: (step: string) => `Creating: ${step}`,
        failed: (step: string) => `Stopped: ${step}`,
        cancelling: "Cancelling",
        cancelled: "Cancelled, the folder stays",
      },
      unfinished: (step: string) => `Creation unfinished: ${step}`,
      standing: (reason: string) => `ongoing: ${reason}`,
      reasons: {
        account: "its own account",
        channel: "its own channel",
        schedule: "scheduled work",
        queue: "a work queue",
        approval: "approvals with you",
      } satisfies Record<StandingReason, string>,
      firstPrompt: "with a first task",
      introduction: "Introduction",
      introductionHint:
        "It only chooses the text below. The role keeps the same rights.",
      firstTaskHint:
        "The agent receives this as its first task. You can edit or clear it.",
      firstTaskNow: (name: string) =>
        `The ${name} reads this text and answers it as soon as the project is created. This uses the account's limit. You can edit the text or clear it.`,
      firstTaskNone: (name: string) =>
        `The ${name} starts without a message and waits for you to write.`,
      agentIntroduction: "Introduction for the agent",
      agentIntroductionHint:
        "The agent reads this text with your first message. Until then it does nothing and uses none of your limit. You can edit the text or clear it.",
      agentIntroductionUnchecked:
        "We have not yet checked whether Antigravity reads this introduction. Put anything important in your first message.",
      repository: {
        branch: (branch: string, head: string) =>
          `Repository: branch ${branch}, commit ${head}`,
        detached: (head: string) =>
          `Repository: no branch (detached HEAD), commit ${head}`,
        unborn: (branch: string) =>
          `Repository: branch ${branch}, no commits yet`,
        empty: "Repository: no branch and no commits",
      },
      changes: {
        title: "What changed",
        line: (what: string, from: string, to: string) =>
          `${what}: ${from} → ${to}`,
        target: "Folder",
        found: "In the folder",
        foundKind: {
          none: "nothing",
          empty_dir: "an empty folder",
          own_leftover: "what this creation left",
          repository: "a repository",
        },
        branch: "Branch",
        head: "Commit",
        noBranch: "no branch",
        noCommit: "no commits",
        identity: "First commit author",
        account: (title: string) => `${title} account`,
      },
      addRole: "Add role",
      addedHint: (area: string) => `ongoing role: ${area}`,
      removeRole: (name: string) => `Remove ${name}`,
      removeShort: "Remove",
      pickReason: "Choose a reason",
      cancelling: "Cancelling…",
      lost: "The connection to the core dropped. When it is back, adehq will find out how your approval ended and show it here.",
    },
  },

  speech: {
    megabytes: "MB",
    stop: "Stop",
    listen: "Listen",
    speed: "Speed",
    preparing: "Preparing audio…",
    playFailed: "Could not play audio.",
    downloadOnComputer: "Download the voice on the computer.",
    downloadVoice: "Download the voice",
    unavailable: "Unavailable on this computer",
    missing: "Available to download",
    downloading: "Downloading…",
    verifying: "Verifying…",
    installing: "Installing…",
    cancelling: "Cancelling…",
    installed: "Installed",
    cancelled: "Download cancelled",
    failed: "Download failed. Try again.",
    title: "Speech",
    acceptLicence: "I accept the voice licence",
    settingsFailed: "Could not update speech settings.",
    loading: "Loading voices…",
    russian: "Russian",
    english: "English",
    model: "Supertonic 3 M1",
    voiceDownload: "Voice download",
    cancelDownload: "Cancel download",
    deleteVoice: "Delete voice",
    deleteQuestion: "Delete this voice?",
    deleteSharedQuestion: "Delete the voice for both Russian and English?",
    sharedSize: (size: string) => `${size}, one voice for both languages`,
    download: "Download",
    hint: "Voices for agent replies",
    rate: (rate: number) => `${rate}×`,
  },
  shell: {
    skipToSection: "Skip to the section",
    sectionsLabel: "Sections",
    sections: {
      projects: "Projects",
      agents: "Agents",
      overview: "Overview",
      limits: "Limits",
      resources: "Resources",
      localModels: "Local models",
      settings: "Settings",
    },
    sectionText: {
      overview:
        "Plans, questions, reviews, and permissions waiting for you across all projects.",
      settings: "Change the language for this device.",
    },
    settings: {
      cancel: "Cancel",
      navLabel: "Settings sections",
      back: "All settings",
      sections: {
        general: "General",
        accounts: "Accounts",
        catalogue: "Skills and MCP",
        notifications: "Notifications",
        access: "Access",
        folder: "Projects folder",
        developer: "Developer",
      },
      sectionText: {
        general: "Language, screen reader and folder trust",
        accounts: "Agent programs and their accounts",
        catalogue: "Skills, rules, MCP and memory",
        notifications: "Where agents' questions arrive",
        access: "A browser on your home network and your phone",
        folder: "Where projects and their worktrees live",
        developer: "Demo data, long names, terminal",
      },
      needsCore:
        "These settings are in the desktop app while it is connected to its core.",
      developerMode: "Developer section",
      skipFolderTrust: "Skip folder trust prompts for adehq projects",
      skipFolderTrustHint:
        "adehq skips this question when starting agents in projects and worktrees. Agent programs keep the folder trust they have already saved.",
      startAtLogin: {
        label: "Start at login",
        hint: "The adehq core starts at the next login, even if you stopped it when closing the window.",
        needsUserApproval:
          "Allow adehq to start at login in your system settings.",
        unavailable: "Start at login is unavailable on this computer.",
        readError: "Could not check start at login.",
        writeError: "Could not change start at login.",
        wouldStopCore:
          "Turning off start at login would make macOS stop the running adehq core. When you’re ready, turn off adehq in the background apps list under System Settings › General › Login Items (Login Items & Extensions on macOS 15 or later). The core won’t start at the next login.",
        retry: "Check again",
      },
      developerModeHint: "Shows demo data and the demo terminal in Settings.",
    },
    language: { label: "Language", names: { ru: "Русский", en: "English" } },
    theme: {
      names: { dark: "Dark", light: "Light", system: "Same as the system" },
    },
    sectionLater: "No data yet",
    system: "System online",
    user: "Owner",
    userHint: "this computer",
    menu: "Menu",
    window: {
      label: "Window",
      minimize: "Minimize",
      maximize: "Maximize",
      restore: "Restore",
      close: "Close",
    },
    search: {
      label: "Search and commands",
    },
    palette: {
      title: "Command palette",
      search: "Search and commands",
      close: "Close",
      actions: {
        newProject: "New project",
        existingProject: "Add an existing project",
        launchClaude: "Start Claude",
        launchCodex: "Start Codex",
      },
    },
    voice: "Voice input",
    notifications: "Notifications",
    notificationsNew: "Notifications: unread",
    later: {
      voice: "Voice input is coming later.",
      profile: "Profiles and accounts are coming later.",
      run: "Start is coming later.",
      more: "More project actions are coming later.",
      remove: "Removing projects from the list is coming later.",
    },
    filter: {
      label: "Filter projects",
      all: "All",
      active: "Active",
      archive: "Archive",
      noneActive: "No active projects",
      noneActiveText: "Projects are active while they have a running terminal.",
      archiveEmpty: "Archive is empty",
      archiveText: "Projects removed from the list will appear here.",
    },
    card: {
      counts: (worktrees: string, terminals: string) =>
        `${worktrees} · ${terminals}`,
      noTerminals: "no running terminals",
      tooltip: (name: string, path: string) => `${name}\n${path}`,
      noAgent: "no agent running",
      firstMessage: "waiting for the first message",
      /** The turn is over, and work of the agent's own goes on (tasks.md 9.2). */
      background: {
        command: "waiting for its background command",
        unknown: "background work is running",
      },
      agentState: {
        starting: "starting",
        running: "working",
        waiting_input: "idle",
        waiting_approval: "waiting for approval",
        at_limit: "limit reached",
        ended: "stopped",
        unknown: "status unknown",
      },
      /** What a role waits for the owner with (docs/contracts/waiting.md). */
      waits: {
        permission: "waiting for approval",
        question: "waiting for an answer",
        hooks_question: "waiting for an answer",
        limit: "limit reached",
        move_blocked: "limit reached",
        account_held: "account on hold",
        model_overloaded: "model overloaded",
        plan_stop: "agent stopped",
        hold_ended: "start again",
        start_unconfirmed: "start not confirmed",
        resumed_idle: "session resumed, needs a message",
        limit_reset: "limit reset, needs a message",
        limit_room: "the limit has room again, needs a message",
        limit_reset_payer: "limit reset, waiting for you",
        limit_room_payer: "limit has room again, waiting for you",
        limit_refused: "the limit refused again, needs a message",
        try_failed: "the try failed, start the agent",
        payer_changed: "work may not be on the subscription",
        key_sign_in: "API key rejected",
        unread: "has unread messages",
      },
    },
    badge: {
      active: "Active",
      idle: "Idle",
      paused: "Paused",
      away: "No connection",
    },
    /** What a project's main folder is on (ADE-851). */
    folder: {
      branch: (name: string) => `branch ${name}`,
      detached: (commit: string | null) =>
        commit ? `detached commit ${commit}` : "detached commit",
      commit: (commit: string) => `commit ${commit}`,
      unread: "branch not read",
      gone: "folder gone",
    },
    header: {
      openIde: "Open in IDE",
      details: "About the project",
      run: "Start",
      more: "More actions",
    },
    tabs: {
      label: "Project tabs",
      overview: "Overview",
      tasks: "Tasks",
      agents: "Agents",
      code: "Code",
      worktree: "Worktree",
      ci: "CI",
      settings: "Settings",
    },
    teamTab: {
      empty: "Team activity will appear here",
      text: "Find tasks and agents in their tabs.",
    },
  },

  overview: {
    label: "Project overview",
    loading: "Loading overview…",
    loadFailed: "Could not load the project overview.",
    retry: "Retry",
    noData: "no data",
    more: (count: number) => `${numbers.format(count)} more`,
    ago,
    when,
    pm: {
      title: "PM",
      qualifier: "(agent)",
      noTeam: "This project has no team yet.",
      noPm: "No agent has the PM role.",
      model: "PM model",
      modelLabel: (current: string) => `PM model: ${current}`,
      dialog: "Conversation",
      team: (count: number) => `Team ${numbers.format(count)}`,
      flags: "Agents keeping work moving",
      modelChanged: (model: string) => `PM model: ${model}.`,
    },
    waiting: {
      title: "Waiting for you",
      all: "See all items waiting for you in Tasks",
      empty: "Nothing waiting",
      noTeam: "This project has no team yet.",
      emptyText: "Items will appear here when the team needs a decision.",
      kind: {
        plan: "Approve plan",
        question: "PM question",
        review: "Review",
        permission: "Grant permission",
      } satisfies Record<WaitingKind, string>,
      questions: "Questions for you",
      openTerminal: "Open terminal",
      openTask: (key: string) => `Open task ${key}`,
    },
    // ADE-694: how strictly agents work (strictness.md 2 and 4).
    strictness: {
      title: "Strictness",
      loose:
        "Data can be lost: agents do what you named without a question, with money too. adehq does not know which database and which payment keys are used here.",
      short: {
        draft: "No tests and no code review: built and started means done.",
        fast: "No tests. Another agent reads the code once.",
        usual:
          "Tests and a review by another agent, for money and data by a model from another provider. Up to two rounds for ordinary work and four for money and data.",
        usualOneMaker:
          "Tests and a review by another agent. Money and data are reviewed by the same model that wrote the code. Up to two rounds for ordinary work and four for money and data.",
        careful:
          "A model from another provider reviews the task. Up to two rounds, or four for money and data.",
        maximum:
          "Careful's rules for money and data. Up to four rounds, with one reviewer from another provider.",
        own: "You set up the review yourself in “Merging”.",
      },
      long: {
        draft:
          "No tests, and nobody reviews the code. Built and started means done.",
        fast: "No tests. One other agent reads the code once, and the author opens the result.",
        usual:
          "Tests for its own change. Another agent reads the code, and where it touches money or data, a model from another provider. Asks before what cannot be undone. Up to two rounds for ordinary work and four for money and data.",
        usualOneMaker:
          "Tests for its own change. Another agent reads the code. Money and data are reviewed by the same model that wrote the code: the project has no other. Asks before what cannot be undone. Up to two rounds for ordinary work and four for money and data.",
        careful:
          "The agent runs tests for the change. For money and data, it writes the test first and compares checksums. CI runs the whole suite. Without CI, the agent runs it once. A model from another provider reviews each task. Up to two rounds, or four for money and data. Large changes start with a plan.",
        maximum:
          "Every task follows Careful's rules for money and data. One reviewer from another provider, up to four rounds.",
        own: "You set up the review yourself in “Merging”.",
      },
      /** A project with one agent: nobody reviews its work. */
      alone: {
        draft: "No tests: built and started means done.",
        fast: "No tests. The agent opens the result itself.",
        usual: "Tests for its own change. Asks before what cannot be undone.",
        careful:
          "The agent runs tests for the change. For money and data, it writes the test first and compares checksums. CI runs the whole suite. Without CI, the agent runs it once. Large changes start with a plan.",
        maximum: "Every task follows Careful's rules for money and data.",
        own: "You set up the review yourself in “Merging”.",
      },
      needsMakerAlone: "Needs an account from another provider",
      onlyMaker: (maker: string) => `The project has only ${maker} models now.`,
      blocked: (step: string, why: string) =>
        `“${step}” cannot be chosen yet. ${why}`,
      notChosen: "Not chosen",
      notChosenText: "Agents go by the rules of “Merging” in Settings.",
      chosen: (iso: string) => `You chose it ${at(iso)}`,
      chosenShort: (iso: string) => `you chose it ${at(iso)}`,
      fromStart: "Every new project starts this way",
      fromStartShort: "every new project starts this way",
      changeAfterTurn: (names: string, count: number) =>
        `${names} ${count === 1 ? "is" : "are"} working by the previous strictness. The new one applies after the current turn.`,
      changeWhenWorking: (names: string, count: number) =>
        `${names} will learn about the new strictness when ${count === 1 ? "it starts" : "they start"} working again.`,
      changeAfterRestart: (name: string) =>
        `${name} still works by the previous strictness. Restart the agent or tell it about the new one.`,
      noCi: "CI is not connected, so the agent runs all tests itself.",
      lost: "Nobody can review: the project no longer has a model from another provider. Tasks are not merged.",
      lostShort: "needs another provider",
      setUsual: "Set to Usual",
      saidProject: (step: string) => `Project strictness: ${step}.`,
      branches: "Branches",
      allBranchesLabel: "Strictness for all branches",
      branchPicker: {
        add: "+ Set strictness for a branch",
        remove: "Remove",
        alone:
          "In a project with one agent there is no merge. All strictness rules are instructions to the agent.",
        draft:
          "Before a merge adehq requires neither another agent’s review nor CI.",
        fast: "Before a merge adehq checks for another agent’s review. CI is optional.",
        ci: "Before a merge adehq checks the CI requirements. Another agent’s review is optional.",
        team: "Before a merge adehq checks the review by another agent and CI.",
        instructions:
          "Tests, questions and care with data are instructions to the agent.",
      },
      noBranches: "Every branch goes by the project's strictness.",
      branchScope: (exceptions: number) =>
        exceptions
          ? `for all branches except ${numbers.format(exceptions)}`
          : "for all branches",
      asProject: (step: string) => `As the project (${step})`,
      choose: "Choose the strictness",
      add: "Add",
      addLabel: "A branch with its own strictness",
      addHint:
        "For example, a test server's branch. It counts for tasks merged into this branch.",
      noBranch: (branch: string) => `The project has no branch “${branch}”.`,
      noTypedBranch: (branch: string) =>
        `The project has no branch “${branch}”. Check the name.`,
      gitSilent: (branch: string) =>
        `Git did not answer, so the branch “${branch}” could not be checked. The strictness stays as it was; try again.`,
      readFailed: "Could not read the strictness.",
      away: "No connection to the adehq core. This is what was read last.",
    },
    ci: {
      title: "CI",
      none: "CI is not connected",
      noneText: "The latest CI run on the default branch will appear here.",
      open: "Open CI",
      currentBranch: "Current branch runs",
      empty: {
        loading: { title: "Loading workflow runs", detail: "" },
        not_github: {
          title: "CI is not connected",
          detail:
            "Set origin to a GitHub repository to see GitHub Actions runs.",
        },
        connect_github: {
          title: "Connect GitHub",
          detail:
            "Install GitHub CLI (gh) and run gh auth login --hostname github.com on the computer running the adehq core.",
        },
        unavailable: {
          title: "CI is unavailable",
          detail: "Could not read GitHub Actions runs.",
        },
        ready: {
          title: "No runs yet",
          detail:
            "GitHub Actions returned no runs for the default or current branch.",
        },
      },
      status: {
        queued: "Queued",
        running: "Running",
        passed: "Passed",
        failed: "Failed",
        skipped: "Skipped",
        cancelled: "Cancelled",
        neutral: "Neutral",
        unknown: "Unknown",
      } satisfies Record<CiStatus, string>,
      stagesLabel: "Run stages",
      jobsEmpty: "No jobs reported yet.",
      jobsUnavailable: "Job details are unavailable.",
      state: {
        queued: "queued",
        running: "in progress",
        passed: "passed",
        failed: "failed",
        skipped: "skipped",
        cancelled: "cancelled",
        neutral: "neutral",
        unknown: "unknown",
      } satisfies Record<CiStatus, string>,
      step: (stage: string, step: number, total: number) =>
        `${stage}, step ${numbers.format(step)} of ${numbers.format(total)}`,
      failedAt: (stage: string) => `failed at ${stage}`,
      duration: (seconds: number) => {
        const minutes = Math.floor(seconds / 60);
        const remainder = seconds % 60;
        return minutes
          ? `${numbers.format(minutes)} min ${String(remainder).padStart(2, "0")} sec`
          : `${numbers.format(remainder)} sec`;
      },
      noErrors: "0 errors",
      notRun: "not run",
      packages: (count: number) =>
        counted(count, {
          one: "package",
          few: "packages",
          many: "packages",
          other: "packages",
        }),
      failedTests: (count: number, total: number) =>
        `${numbers.format(count)} of ${numbers.format(total)} failed`,
      took: (duration: string) => `in ${duration}`,
      moreLive: (count: number) => `${numbers.format(count)} more running`,
      manual: "started manually",
      old: "old, not counted",
      more: (count: number) => `${numbers.format(count)} more`,
      sameState: (count: number) =>
        `${counted(count, { one: "more run", few: "more runs", many: "more runs", other: "more runs" })} in this state`,
      liveTitle: "Running now",
      allRuns: "All runs",
    },
    limits: {
      title: "Project limits",
      periods: { fiveHour: "5h", week: "week", month: "month" },
      projectAccounts: "Project accounts",
      readingPlan: "Reading project accounts…",
      planReadFailed: "Could not read the project accounts.",
      defaultAccount:
        "If no account is chosen for the role, adehq uses the default account of each program. You can choose another at the start.",
      newAgentDefault: "A new agent uses the default account.",
      defaultAccountMark: "Default",
      outsidePlan: "Not a project account",
      workingNow: "Working now",
      otherAccounts: "Other accounts",
      working: (names: string, _count: number) => `Working: ${names}`,
      leftLabel: "left",
      noProjectUsage: "This project has not worked on it in the last 30 days",
      noGroupUsage:
        "This project has not worked on these accounts in the last 30 days",
      agentReports: "Fresh numbers appear when the agent reports new limits.",
      none: "No accounts",
      noneText: "Connect an account or add one in Project accounts.",
      reset: (time: string) => `resets ${time}`,
      goesOn: (role: string, from: string, to: string) =>
        `${role}: the limit of “${from}” is used up, work goes on with “${to}”`,
    },
    deploy: {
      title: "Deploy",
      qualifier: "(server)",
      text: "The latest version and deployment time will appear once adehq deploys.",
      hide: "Hide block",
      hideLabel: "Hide the Deploy block",
      hidden: "Deploy is hidden. You can show it again in Settings.",
    },
    worktree: {
      title: "Worktree",
      all: (count: number) => `All ${numbers.format(count)}`,
      main: "Main",
      noBranch: "no branch",
      changes: (count: number) =>
        count === 0
          ? "no changes"
          : counted(count, {
              one: "change",
              few: "changes",
              many: "changes",
              other: "changes",
            }),
    },
    load: {
      title: "System load",
      qualifier: "(computer)",
      cpu: "CPU",
      ram: "RAM",
      gpu: "GPU",
      disk: "Free disk space",
      average: "One-minute load average",
      sampling: "Collecting system load.",
      unsupported: "System load is currently available on Linux and macOS.",
      unavailable: "Could not read system load.",
      pendingCpu: "Measuring",
      project: "(project)",
      machine: "Computer load",
      machineBrief: "Computer",
      projects: "Projects",
      noTerminals: "No running terminals in this project.",
      terminal: "Terminal",
      attributionUnavailable: "Process load is unavailable.",
      unassigned: "adehq terminals without a project",
      adehq: "adehq",
      other: "Other processes",
      close: "Close",
      processCpu: (hundredths: number) =>
        percentOf(hundredths / 100, {
          minimumFractionDigits: 2,
          maximumFractionDigits: 2,
        }),
      processRam: (bytes: number) =>
        `${numbers.format(Math.round(bytes / 1024 ** 2))} MiB`,
      averageValue: (value: number) => averageLoad.format(value),
      noGpu: "none",
      noDataText: "adehq does not read system load yet.",
      ramValue: (used: number, total: number) =>
        `${gigabytes.format(used)} / ${gigabytes.format(total)} GB`,
      capacityValue: (bytes: number, totalBytes: number) =>
        `${gibibytes(bytes)} / ${gibibytes(totalBytes)} GiB`,
      machineMeasurements: {
        cpu: "Processor",
        ram: "RAM",
        disk: "Projects disk",
        occupied: (value: string) => `Used ${value}`,
        capacity: (used: number, total: number) =>
          `Used ${gibibytes(used)} of ${gibibytes(total)} GiB`,
        free: (bytes: number) => `${gibibytes(bytes)} GiB free`,
        cpuColumn: "Processor, %",
        ramColumn: "RAM, GiB",
        breakdown: "Load by project",
        itemColumn: "Projects and processes",
        rest: "System and other",
        total: "Total used",
        idle: (count: number) =>
          `Projects without load (${numbers.format(count)})`,
        approximate: "RAM use by project and process is approximate.",
        cpuAmount: (hundredths: number) =>
          hundredths > 0 && hundredths < 100
            ? "<1"
            : numbers.format(Math.round(hundredths / 100)),
        ramAmount: (tenths: number) => numbers.format(tenths / 10),
      },
    },
    spend: {
      title: "Usage",
      period: "last 7 days",
      modelShare: "Model / share",
      moreModels: (count: number) => `${numbers.format(count)} more`,
      apiPrices: "At API prices",
      priceHelp:
        "What this work would cost at API prices. This is not a bill: a subscription is paid separately.",
      unpriced: (share: string) => `${share} of tokens have no price.`,
      details: "Details",
      total: "Total",
      cacheNote: "The token total excludes cache reads.",
      tokens: (count: number) =>
        count < 1000
          ? counted(count, {
              one: "token",
              few: "tokens",
              many: "tokens",
              other: "tokens",
            })
          : `${compact.format(count)} tokens`,
    },
    code: {
      title: "Project code",
      path: "Folder",
      branch: "Main branch",
      worktrees: "Worktrees beside the project",
      later: "File browsing and changes are coming later.",
    },
    worktreeTab: {
      title: "Project worktrees",
      text: "The main checkout and nearby worktrees, with changes for each.",
      ahead: (count: number) => `${numbers.format(count)} ahead`,
      behind: (count: number) => `${numbers.format(count)} behind`,
      external: "outside the projects folder",
    },
    ciTab: {
      title: "CI runs",
      latest: "Branch status",
      history: "Default branch runs",
      duration: (value: string | null) => value ?? "in progress",
    },
    settings: {
      title: "Project settings",
      name: "Project name",
      key: "Folder key",
      path: "Folder",
      branch: "Main branch",
      overview: "Overview",
      showDeploy: "Show Deploy on the overview",
      showDeployHint:
        "Deploy appears once the project has a deployment configured.",
      layout: "Block layout",
      resetLayout: "Reset layout",
      unsavedOffline: `No connection to ${appName}. Your unsaved changes are still here. You can save them once it is back.`,
      resetLayoutHint:
        "Restore the default order, size, and visibility of overview blocks.",
      layoutReset: "Overview layout reset.",
      /** core-ipc 24.1: the terminal history of the project's terminals. */
      terminals: "Terminals",
      historyHint: (fallback: number, most: number) =>
        `Default ${numbers.format(fallback)}, at most ${numbers.format(most)}: the core keeps each terminal's history in memory. A new value applies to terminals opened after the change.`,
      historySave: "Save",
      historySaved: "Terminal history length saved.",
      historyLines: (lines: number) => numbers.format(lines),
      historyOwnerOnly: "Only adehq on the computer changes it.",
      remove: "Remove the project from adehq",
      removeTitle: "The project in adehq",
      removeHint:
        "The project leaves the adehq list. Its folder, branches and worktrees stay on disk.",
      removeSandboxHint:
        "Its roles stop, and the sandbox folder is deleted with its working copies.",
      merge: {
        title: "Merging",
        intro:
          "What a task needs before the lead merges it. Only you change this; a change applies from the next check.",
        saved: "Merge rules saved.",
        save: "Save",
        review: "Who reviews",
        independence: {
          vendor: "A model from another provider",
          role: "Another role",
          none: "Review not required",
        } satisfies Record<Independence, string>,
        reviewHint: {
          vendor:
            "The reviewer did not write the task, and its model comes from another provider.",
          role: "The reviewer did not write the task; the model's provider does not matter.",
          none: "The lead may merge a task without an independent review.",
        } satisfies Record<Independence, string>,
        rounds: "Review rounds",
        roundsHint: "Independent reviews per opening of a task.",
        roundsValue: (count: number) =>
          counted(count, {
            one: "round",
            few: "rounds",
            many: "rounds",
            other: "rounds",
          }),
        checks: "Which checks are needed",
        ci: {
          required: "Only the named ones",
          all: "All checks of the commit",
          none: "None",
        } satisfies Record<MergePolicy["ci"]["mode"], string>,
        ciHint: {
          required: "Checks with these names must pass.",
          all: "Every check that ran on the commit must pass.",
          none: "Tasks merge without CI checks.",
        } satisfies Record<MergePolicy["ci"]["mode"], string>,
        checkNames: "Check names",
        checkNamesHint: "Comma-separated, as GitHub names them: gate, quick.",
        target: "Target branch",
        targetHint: "Where the project's tasks merge.",
      },
    },
  },
  localModels: {
    simpleEngines: "Simple engines",
    engines: {
      title: "Engines",
      intro: "Programs that run models on this computer.",
      devices: "GPUs",
      noDevices: "No GPUs found",
      device: (name: string, memory: string) => `${name} · ${memory}`,
      cards: (count: number, name: string) => `${count} × ${name}`,
      unified: "Memory shared with the system",
      names: {
        strata: "Strata",
        vllm: "vLLM",
        llama_server: "llama-server",
        ollama: "Ollama",
      },
      platforms: {
        "linux-x86_64": "Linux x86-64",
        "linux-arm64": "Linux ARM64",
        "macos-arm64": "macOS on Apple Silicon",
        "windows-x86_64": "Windows x86-64",
      },
      backends: {
        cpu: "CPU",
        cuda13: "CUDA 13",
        hip: "HIP",
        metal: "Metal",
        rocm: "ROCm",
        vulkan: "Vulkan",
      },
      install: {
        not_installed: "Not installed",
        installing: "Installing…",
        staged: "New version ready to start",
        installed: "Installed",
      },
      process: {
        stopped: "Stopped",
        running: "Running",
        crashed: "Stopped unexpectedly",
        failed: "Failed to start",
      },
      transitions: {
        starting: "Starting…",
        stopping: "Stopping…",
        rolling_back: "Starting the previous version…",
      },
      version: (version: string) => `Version ${version}`,
      model: (model: string) => `Model ${model}`,
      cpuFallback: "Can run on the CPU",
      noCpuFallback: "GPU only",
      cpuOnly: "CPU only",
      gpu: {
        none: "No GPU",
        verification_pending: "Not yet tested on this card",
        verified: "Verified on the GPU",
      },
      refusals: {
        no_adapter: "adehq can’t run this engine yet",
        unsupported_system: "No build for this system",
        no_package: "No reviewed package for this build yet",
        incompatible_glibc: "This computer’s glibc doesn’t match the package",
        amdgpu_unavailable: "The amdgpu driver isn’t loaded",
        kfd_access: "No access to the GPU: /dev/kfd",
        render_node_access: "No access to the GPU: /dev/dri",
      },
      placementRefusals: {
        unknown_device: "A chosen GPU isn’t here now",
        backend_unsupported: "The chosen GPUs don’t fit this build",
        tensor_parallel_unsupported:
          "This engine doesn’t split a model across GPUs",
        device_count: "The GPU count doesn’t match the model parts",
        no_cpu_path: "This build has no CPU mode",
        shards: "The model can’t be split into that many parts",
      },
      onCpu: "CPU",
      tensorParallel: (count: number) => `model parts: ${count}`,
      requested: (placement: string) => `Chosen: ${placement}`,
      effective: (placement: string) => `Now: ${placement}`,
      placement: (placement: string) => `Device: ${placement}`,
      modelLabel: "Model",
      noModelOnDisk: "No model for this engine is on this disk yet.",
      updateFailed: "The new version did not start",
      retryUpdate: "Try the new version",
      readyToStart: "Ready to start",
      updateNotStarted: "The update failed to start.",
      previousRunning: (version: string) =>
        `Previous version ${version} is running again.`,
      pendingReadinessFailed:
        "The engine did not start on this card. Free its memory and try again, or try another engine.",
      install_accelerated: "Install",
      install_cpu: "Install for the CPU",
      cancel: "Cancel install",
      run_accelerated: "Run on the GPU",
      run_cpu: "Run on the CPU",
      stop: "Stop",
      phases: {
        downloading: "Downloading…",
        verifying: "Verifying the download…",
        extracting: "Unpacking…",
        cancelling: "Cancelling the install…",
        publishing: "Saving the install…",
        installed: "Install complete",
        cancelled: "Install cancelled",
        failed: "Could not install the engine",
      },
      failures: {
        unqualified: "There is no reviewed package for this system.",
        invalid_pin: "The reviewed package data is invalid.",
        busy: "The engine is busy. Try again when the operation ends.",
        storage: "Could not read or write the engine files.",
        download:
          "Could not download the package. Check the connection and install again.",
        cancelled: "Install cancelled.",
        digest_mismatch:
          "The package checksum did not match. The engine is not installed.",
        invalid_archive: "Could not unpack the reviewed package.",
        package_missing: "The chosen engine version is missing.",
        process: "Could not start or stop the engine.",
        readiness: "The engine exited or failed its start check.",
        recovery_required:
          "Could not confirm that the previous engine process stopped. Restart the computer and try again.",
      },
      diskShortage: (need: string, available: string) =>
        `The install needs ${need} of free space. The disk has ${available}.`,
      /** A card without a name in `devices` (local-engines.md 11.6). */
      card: (id: string) => `card ${id}`,
      gpuMemoryShortage: (memory: {
        card: string;
        required: string;
        available: string;
        total: string;
        estimate: boolean;
        aboveTotal: boolean;
      }) =>
        `Could not start: ${memory.card} needs ${memory.estimate ? "about " : ""}${memory.required} free, the reserve included, and ${memory.available} of ${memory.total} is free. ${memory.aboveTotal ? "Choose a smaller model." : "Close the programs that use it or choose a smaller model."}`,
      gpuMemoryUnknown: (card: string) =>
        `Could not read the free memory of ${card}, so the model does not start on it.`,
    },
    runtimeName: "Ollama",
    external: "External Ollama",
    llama: {
      title: "llama-server",
      missing: "Available to install",
      ready: "Engine installed",
      running: "Running",
      crashed: "llama-server exited unexpectedly",
      failed: "Engine operation failed",
      install: (size: string) => `Install llama-server · ${size}`,
      retryInstall: "Retry installation",
      installToRun: "Install llama-server to run",
      start: "Run model",
      restart: "Restart model",
      stop: "Stop model",
      stopRow: "Stop",
      localAddress: "Local address",
      placementUnknown: "Placement unavailable",
      freeDisk: (size: string) => `Free disk for models · ${size}`,
      installingEngine: "Downloading engine…",
      downloadingModel: "Downloading model…",
      enginePart: "Engine",
      modelPart: "Model",
      partStatus: (part: string, status: string) => `${part}: ${status}`,
      modelNext: (size: string) => `Model next: ${size}`,
      downloadTotal: (size: string) => `Total: ${size}`,
      engineDownloadError:
        "The engine file downloaded incorrectly. The engine wasn’t installed.",
      modelDownloadError:
        "The model file downloaded incorrectly. The model wasn’t installed.",
      confirmDownload: (model: string) => `Download ${model}?`,
      vramConsequence:
        "There isn’t enough GPU memory for this model. It may run slowly on the CPU or fail to start.",
      downloadAnyway: (size: string) => `Download ${size} anyway`,
      unavailable: "llama-server downloads are unavailable on this computer",
      transitions: {
        starting: "Starting model…",
        stopping: "Stopping model…",
        rolling_back: "Starting the previous engine version…",
      },
      installPhases: {
        downloading: "Downloading llama-server…",
        verifying: "Verifying download…",
        extracting: "Unpacking llama-server…",
        cancelling: "Cancelling installation…",
        publishing: "Saving installation…",
        cancelled: "Installation cancelled",
        failed: "Installation failed",
      },
      failures: {
        unqualified: "llama-server is unavailable on this platform.",
        invalid_pin: "The reviewed download details are invalid.",
        busy: "llama-server is busy. Try again when the current operation finishes.",
        storage: "adehq couldn’t read or write the package store.",
        download:
          "Couldn’t complete the download. Check your connection and retry.",
        cancelled: "Download cancelled.",
        invalid_archive: "adehq couldn’t unpack the verified package.",
        package_missing:
          "The selected engine version or model weights are missing.",
        process: "Couldn’t start or stop llama-server.",
        readiness: "llama-server exited or failed its startup check.",
        recovery_required:
          "adehq couldn’t verify that its old llama-server process stopped. Restart the computer before trying again.",
      },
    },
    managed: {
      title: "Ollama managed by adehq",
      missing: "Available to install",
      ready: "Ready to start",
      running: "Running",
      crashed: "Ollama exited unexpectedly",
      starting: "Starting Ollama… The first start can take a minute",
      stopping: "Stopping Ollama…",
      rolling_back: "Starting the previous version…",
      install: (size: string) => `Install Ollama · ${size}`,
      start: "Start Ollama",
      restart: "Restart Ollama",
      activate: "Start new version",
      stop: "Stop Ollama",
      rollback: "Restore previous version",
      updateReady: (version: string) => `Version ${version} is ready to start.`,
      updateFailed: (version: string) => `Version ${version} failed to start.`,
      updateRestored: (version: string) =>
        `The update failed to start. Previous version ${version} is running again.`,
      storage: "Ollama storage and removal",
      removeHint:
        "To remove managed Ollama and its downloaded models, stop it and remove this folder on the computer running adehq.",
      phases: {
        downloading: "Downloading Ollama…",
        verifying: "Verifying download…",
        extracting: "Unpacking Ollama…",
        cancelling: "Cancelling installation…",
        publishing: "Saving installation…",
        cancelled: "Installation cancelled",
        failed: "Installation failed",
      },
      failures: {
        unqualified: "This platform has no managed Ollama package.",
        invalid_pin: "The Ollama package details are invalid.",
        busy: "Ollama is busy. Stop it before installing.",
        storage: "adehq couldn’t read or write the Ollama installation.",
        download:
          "Couldn’t download the Ollama package. Check your connection and retry.",
        cancelled: "Installation cancelled.",
        digest_mismatch:
          "The download failed the checksum check. Select “Install Ollama” to download it again.",
        invalid_archive: "adehq couldn’t unpack the verified Ollama package.",
        package_missing: "The selected Ollama version is missing.",
        process: "Couldn’t start or stop managed Ollama.",
        readiness: "Ollama exited or failed its startup check.",
        recovery_required:
          "adehq couldn’t verify that its old Ollama process stopped. Restart the computer before trying again.",
      },
      diskShortage: (need: string, available: string) =>
        `The installation needs ${need} free. The disk has ${available}.`,
    },
    demo: "Open adehq on your computer to check whether Ollama is there.",
    offline: "Waiting for the adehq core.",
    unchecked: "Checking Ollama…",
    unavailable: "Ollama isn’t running",
    install:
      "Install or start Ollama on the computer running adehq, then check again.",
    linuxGuide: "Ollama for Linux",
    available: "Ready to connect",
    connected: "Connected",
    error: "Couldn’t connect to Ollama",
    connect: "Connect",
    disconnect: "Stop using in adehq",
    refresh: "Check again",
    installed: "Installed models",
    empty: "No local models installed. Choose one from the catalogue.",
    catalogue: "Model catalogue",
    reviewedEngine: (engine: string) => `Engine: ${engine}`,
    reviewedFit: {
      unknown: "Hardware compatibility unknown",
      fits: "Fits this computer",
      tight: "Tight fit",
      insufficient: "Not enough video memory",
    },
    gpuMemory: (card: number, free: string, total: string) =>
      `GPU ${card} · ${free} of ${total} free`,
    fitAlternative: "or",
    catalogueMore: (count: number) => `Show all ${count} models`,
    catalogueFewer: "Show fewer models",
    catalogueExcluded: "Not included by licence",
    ollamaCatalogue: "Ollama library",
    variantSize: (size: string) => `${size} of weights`,
    maxContext: (tokens: string) => `Model context up to ${tokens} tokens`,
    fitContext: (tokens: string) => `Launch estimate at ${tokens} tokens`,
    fitEstimate:
      "Hardware estimates assume one request. Actual fit depends on the engine and its settings.",
    fitOrder: "Models that fit this computer come first.",
    recommended: "Recommended for this computer",
    oneGpu: (memory: string) => `Needs 1 GPU with ${memory}`,
    severalGpus: (cards: number, memory: string) =>
      `Needs ${cards} GPUs with ${memory} each`,
    needsRam: (memory: string) => `Needs ${memory} RAM`,
    needsUnified: (memory: string) => `Needs ${memory} unified memory`,
    serverRam: (memory: string) => `Server class · ${memory} RAM`,
    gpuSplit: (card: number, percent: number) =>
      `GPU ${card} ${percentOf(percent)}`,
    modelCard: "Publisher model card",
    pinnedFiles: "Pinned weight files",
    optionalFiles: (size: string) => `Optional weights · ${size}`,
    catalogueInstalled: "Installed",
    download: "Download",
    context: "Context",
    memoryUnknown: "unknown",
    availableRam: (value: string) => `Available RAM · ${value}`,
    availableVram: (value: string) => `Available GPU memory · ${value}`,
    memoryHint:
      "Estimates use a 4,096-token context and compare RAM and GPU memory separately.",
    memoryNeed: (ram: string, vram: string) =>
      `About ${ram} of RAM or ${vram} of GPU memory`,
    fit: {
      unknown: "Fit unknown",
      fits: "Fits",
      tight: "Tight fit",
      insufficient: "Not enough memory",
    },
    toolsNo: "Doesn’t support tools",
    toolsUnverified:
      "Can call tools (reported by the author, unverified by us)",
    toolsVerified: "Can call tools (verified in adehq)",
    store: "Ollama model folder",
    storeHint:
      "Enter the full host path to Ollama’s model folder. For a container, use the host path of its mounted volume. The standard Linux installer uses /usr/share/ollama/.ollama/models.",
    try: "Try",
    prompt: "Prompt",
    send: "Send prompt",
    delete: "Delete",
    confirmDelete: "Delete this model from Ollama?",
    cancel: "Cancel",
    retry: "Retry download",
    checking: "Checking disk space and starting download…",
    phases: {
      pull: "Downloading",
      try: "Generating reply",
      delete: "Deleting",
      cancelling: "Cancelling…",
      cancelled: "Cancelled",
      failed: "Operation failed",
      downloaded: "Download complete",
      generated: "Reply complete",
      deleted: "Model deleted",
    },
    problems: {
      runtime:
        "Ollama couldn’t complete the request. Check that it’s running and try again.",
      deadline: "Ollama took too long to respond.",
      invalid_response: "Ollama sent an incomplete or unexpected response.",
      store_unknown:
        "adehq couldn’t check free space in the Ollama model folder. Enter the folder below and retry.",
      model_missing: "This model is no longer installed.",
      already_installed: "This model is already installed.",
      cloud_model: "Try requires a model with local weights.",
      catalogue_changed:
        "Ollama installed a revision that differs from the reviewed catalogue entry.",
      reply_limit: "The reply reached the preview size limit.",
    },
    diskShortage: (need: string, available: string) =>
      `The model disk needs ${need} free. It has ${available}.`,
    storeUnreadable: (path: string) => `No permission to read ${path}.`,
    progress: (completed: string, total: string) => `${completed} of ${total}`,
  },
  usage: {
    loading: "Loading…",
    retry: "Try again",
    problems: {
      unsupported: "This device did not get access to limits and usage.",
      older_core:
        "The running adehq core does not provide limits and usage. Update or restart it.",
      offline: "No connection to the adehq core.",
      too_large: "Too much data for one response",
      not_found: "adehq has no such project.",
      failed: "Could not get this data from the adehq core.",
    } satisfies Record<UsageProblem, string>,
    narrow: "choose a project or a shorter period",
    partsLabel: "What to show",
    parts: {
      spend: "Usage",
      models: "Model ranking",
      load: "System load",
    } satisfies Record<ResourcePart, string>,
    periodLabel: "Period",
    calendarMonth: "Month",
    monthName: (month: string) =>
      utcMonth.format(new Date(`${month}-01T00:00:00Z`)),
    matrix: {
      option: "Matrix",
      title: "Projects × accounts",
      project: "Project",
      total: "Total",
      unavailable:
        "This core does not provide the project and account breakdown.",
      accounts: "Account columns",
      previous: "Previous accounts",
      next: "Next accounts",
      order: "Account order",
      client: "By program",
      api: "Sort with API accounts first",
      emptyCell: "No recorded usage",
      more: "Show more projects",
      scroll: "Project and account table",
      scrollHint: "Scroll the table right to see the remaining accounts.",
      legend:
        "Counted tokens and API list-price equivalents. Select a column title to sort projects.",
    },
    local: {
      title: "Local models",
      costNotCounted: "Cost is not counted",
    },
    taskKindSpend: {
      title: "Task kinds",
      allTime: "All time",
      kind: "Task kind",
      tasks: "Tasks",
      empty: "No usage recorded for tasks.",
      unavailable: "This core does not provide usage by task kind.",
      priceHint:
        "API list-price totals are unavailable because adehq stores task totals without request dates.",
      scopeHint:
        "Usage outside task assignments, including PM, lead and standing-role work, is excluded.",
    },
    monthCoverage: {
      launchHistory:
        "Launch history covers 90 days. Older gaps may be missing from the count.",
      outsideRetention: "This month is outside the usage retention period.",
      retainedFrom: (start: string) =>
        `Usage retained from ${localHour.format(new Date(start))}.`,
      observed: (first: string, last: string) =>
        `First and last recorded hours: ${localHour.formatRange(new Date(first), new Date(last))}.`,
      empty: "No usage recorded for this month.",
    },
    periods: {
      "24h": "24h",
      "7d": "7d",
      "30d": "30d",
    } satisfies Record<Period, string>,
    byLabel: "Breakdown",
    by: {
      project: "By project",
      account: "By account",
      model: "By model",
      role: "By role",
    } satisfies Record<Dimension, string>,
    scope: "Project",
    allProjects: "All projects",
    list: (parts: readonly string[]) => parts.join(", "),
    moment: (time: string) => moment(time),
    limits: {
      screen: {
        now: "Now",
        week: "Week remaining",
        five_hour: "5 hours remaining",
        absent: "none",
        noData: "No data",
        unknownLimit: "Limit unknown",
        ready: "Ready to work",
        count: (ready: number, total: number) =>
          `${numbers.format(ready)} of ${numbers.format(total)}`,
        next: (account: string) => `“${account}” will be available`,
        canWork: "Can work",
        low: "Low",
        lowFor: (duration: string) => `Low. About ${duration} left`,
        almostUsedUp: "Almost used up",
        usedUp: "Used up",
        usedUpUntil: (time: string) => `Used up until ${time}`,
        noStarts: "New agents do not start",
        until: (time: string) => `Until ${moment(time)}`,
        important: "Important tasks do not start here",
        otherAccount: "adehq tries another account first",
        otherModel: "adehq tries another model first",
        someModels: "New agents do not start on some models",
        models: "Model limits",
        modelUnavailable: "Unavailable",
        modelUnavailableUntil: (time: string) => `Unavailable until ${time}`,
        forecast: "Forecast",
        noDetails: "No additional details",
      },
      accountsTitle: "Accounts",
      periodSpend: "Spend for the period",
      liveForecast: "Current limits and forecast",
      currentWithMonth:
        "Limits and forecasts are current. The period only changes spend.",
      countedThroughAde: "Spend counts only work through adehq.",
      noRecordedSpend: "No spend recorded for this period",
      spendDetails: "Spend by model, role and task kind",
      matrixTotalsNote:
        "The matrix total can also include spend from removed accounts and spend without an account.",
      observations: {
        codexCredits: "Codex credits",
        fullResets: "Full resets",
        resetExpiry: "Full resets expire",
        unlimited: "unlimited",
        budget: "Budget:",
        noData: "No data",
        remaining: "Remaining",
        spent: "Spent",
        grantExpiry: "Credits expire",
        spendPace: "Daily spend",
        recorded: (time: string) => `Updated ${time}`,
      },
      budget: {
        balance: "Provider balance",
        cycle: "Billing cycle",
        balanceAndCycleUnavailable:
          "The provider does not report the balance or billing cycle.",
        unavailable: "unavailable (the provider does not report it)",
        noCaps: "No project budgets set for this account.",
        informational: "Displayed budgets do not stop work.",
        cap: (amount: string, period: string) => `Budget ${amount} · ${period}`,
        period: {
          day: "rolling 24 hours",
          week: "rolling 7 days",
          month: "rolling 30 days",
        },
      },
      forecast: {
        lasts_until_reset: "Lasts until reset",
        runs_out_before_reset: "Runs out before reset",
        not_enough_data: "Forecast: not enough data",
        short: {
          lasts_until_reset: "Lasts until reset",
          runs_out_before_reset: "Runs out early",
          not_enough_data: "Not enough data",
        },
        riskShort: (time: string | null) =>
          time ? `runs out ${at(time)}` : "runs out before reset",
        pace: (rate: number, minutes: number) =>
          `${rate === 0 ? "usage barely rises" : `pace ${percentOf(rate, { maximumSignificantDigits: 3 })} per hour`}, based on ${numbers.format(minutes)} min of readings`,
        runsOutAt: (time: string, reset?: string | null) =>
          `Runs out ${at(time)}, before reset${reset ? ` (${moment(reset)})` : ""}`,
        approximate: "Estimate based on recent usage",
        variable: "Usage varied during these readings",
        reset: "Reset between readings",
        gap: "Gap between readings",
        discontinuity: "Readings changed",
      },
      updated: (time: string) => `updated ${moment(time)}`,
      listLabel: "Account limits",
      columns: {
        account: "Account",
        other: "Other limits",
        read: "Last read",
        projects: "Projects",
      },
      none: "No accounts",
      noneText: "Limits will appear once adehq has an agent account.",
      noneInProject: "The project has no accounts.",
      more: (count: number) =>
        `${counted(count, {
          one: "more account",
          few: "more accounts",
          many: "more accounts",
          other: "more accounts",
        })}`,
      moreInProject: (count: number) =>
        `${counted(count, {
          one: "more project account",
          few: "more project accounts",
          many: "more project accounts",
          other: "more project accounts",
        })}`,
      others: (count: number) => `Other accounts · ${numbers.format(count)}`,
      othersTitle: "Other accounts",
      stale: "outdated",
      reading: "reading…",
      read: "Refresh",
      readLabel: (account: string) => `Refresh limits: ${account}`,
      renewalFailed: (time: string) =>
        `Could not read the limit since ${moment(time)}`,
      renewalWorking:
        "Waiting for the agent to finish working before checking limits",
      renewalWhy: {
        claude_client_missing: "Install Claude Code.",
        claude_auth_unverified: "Sign in again to this account in Claude Code.",
        claude_output_unrecognised:
          "Claude Code returned limits in an unrecognized format. Update adehq or Claude Code.",
        claude_probe_failed: "Claude Code did not answer the limits request.",
        codex_no_windows:
          "Codex returned no usable limits. Check your Codex sign-in.",
        agy_no_windows: "Check that agy is installed and signed in.",
        no_reading: "The program returned no limits.",
      } as Partial<Record<Common_UsageNoneWhy, string>>,
      agyOpenForRefresh:
        "No limits. Check that agy is installed and signed in. Open the account, then select Refresh.",
      readFailed: "Could not read this account's limits.",
      qwenOpen: "Open Qwen window",
      qwenTitle: (account: string) => `Qwen: ${account}`,
      qwenHint:
        "Sign in and leave the window open so your limits keep updating.",
      qwenRetry: "Open the Qwen window to try reading again.",
      qwenPhone:
        "Open the Qwen window in adehq on your computer. Sign in and leave it open so your limits keep updating.",
      qwenBackground:
        "After you sign in, the window moves to the dedicated Qwen desktop or is hidden. It comes back if you need to sign in again.",
      qwenOpenFailed: "Could not open the Qwen window. Try again.",
      qwenMac: "The Qwen window requires macOS 14 or later.",
      /** Beside "Refresh" that can bring nothing. */
      readBar: {
        quota_only: "Qwen Code does not report its limit on request",
        home: "The account folder is unavailable",
        signed_out: "Sign in to this account first",
        probe_blocked: "Start a session on this account first",
        probe_not_eligible: "Start a session on this account first",
        claude_platform_unsupported:
          "Reading without a session is unavailable on Windows",
      },
      source: (name: string) => `Source: ${name}`,
      sources: {
        claude_statusline: "Claude Code status line",
        claude_usage_command: "Claude Code /usage command",
        claude_usage_control: "Claude Code usage control",
        codex_app_server: "Codex",
        agy_usage: "agy usage",
        qwen_quota_error: "Qwen Code quota error",
        qwen_console: "Qwen console",
        open_code2_console: "OpenCode Console",
      } satisfies Record<Common_AccountLimitSource, string>,
      /** The sources after "through". */
      through: {
        claude_statusline: "the Claude Code status line",
        claude_usage_command: "the Claude Code /usage command",
        claude_usage_control: "the Claude Code usage control request",
        codex_app_server: "Codex",
        agy_usage: "agy usage",
        qwen_quota_error: "the Qwen Code quota error",
        qwen_console: "the Qwen console",
        open_code2_console: "OpenCode Console",
      } satisfies Record<Common_AccountLimitSource, string>,
      readAt: (time: string) => `Read ${at(time)}`,
      noNewData: (time: string) => `Read ${moment(time)}, no new data`,
      empty: (time: string, source: string) =>
        `Checked ${at(time)} through ${source}: no limits received`,
      emptyDetail:
        "adehq does not keep why: the read failed, the reply was out of bounds, or it had no limits",
      why: {
        signed_out: "Not signed in: limits will appear after sign-in",
        quota_only: "Qwen Code reports a limit only once the quota is used up",
        probe_blocked:
          "Limits check paused. Start a session or update Claude Code.",
        probe_not_eligible:
          "Limits need a running session. Start one on this account.",
        claude_platform_unsupported:
          "adehq cannot read Claude Code limits without a session on Windows yet. Use adehq on Linux or macOS to read limits without a session.",
        claude_client_missing: "Install Claude Code, then select Refresh.",
        claude_version_unsupported: "Update Claude Code to 2.1.318 or later.",
        claude_auth_unverified:
          "Sign in again to this account in Claude Code, then select Refresh.",
        claude_plan_unsupported:
          "Claude Code does not show limits for this plan. You can keep your current plan.",
        claude_output_unrecognised:
          "Claude Code returned limits in an unrecognized format. Update adehq or Claude Code, then select Refresh.",
        claude_probe_failed:
          "Could not read Claude Code limits. Wait a moment, then select Refresh.",
        claude_no_answer: "No new data: Claude Code has not answered yet",
        claude_model_call:
          "The check stopped after a model call was attempted. Start a session on this account or update Claude Code.",
        claude_capture_incomplete:
          "Claude Code returned an incomplete response. Start a session on this account or update Claude Code.",
        codex_no_windows:
          "Codex returned no usable limits. Check your Codex sign-in, then select Refresh.",
        agy_no_windows:
          "No limits. Check that agy is installed and signed in, then select Refresh.",
        no_reading: "Waiting for the first limits reading",
        qwen_console_closed: "Qwen window closed",
        qwen_console_loading: "Qwen window loading",
        qwen_console_sign_in: "Sign in to Qwen",
        qwen_console_unavailable: "Could not read the Qwen limit",
        opencode_no_windows: "OpenCode reports no limits for this account.",
      } satisfies Record<Common_UsageNoneWhy, string>,
      home: {
        missing: "The account folder is missing: limits are not read",
        not_a_directory:
          "A file is in place of the account folder: limits are not read",
        changed: "The account folder was replaced: limits are not read",
      } satisfies Record<
        NonNullable<Common_UsageLimitsAccount["home"]>,
        string
      >,
      openAccount: "Open in Accounts",
      agyChecked: (time: string) =>
        `Checked ${at(time)} through agy usage: no limits received`,
      agyDetail:
        "Antigravity is missing or outdated, the account folder is unsuitable, the launch failed, or the report is incomplete. adehq cannot tell which occurred.",
      openCode: {
        waiting: "Limits appear after an agent starts",
        awaitingLimits: "No limit data from OpenCode yet.",
        noWindowsDetail:
          "That happens when it is paid from a balance, the model is free, or the sign-in is with another provider.",
        unread: "Could not read OpenCode's limits",
      },
      incomplete: "Not all limits were read",
      classes: { five_hour: "5h", week: "Week" },
      /** The model groups Antigravity limits together, by its own names. */
      groups: {
        "Gemini Models": "Gemini",
        "Claude and GPT models": "Claude and GPT",
      } as Partial<Record<string, string>>,
      names: {
        quota: "Quota",
        spend_limit: "Spend limit",
        month: "Month",
        other: "Other limit",
      },
      /** In place of `names.other`, where several have no known length. */
      otherLimit: (place: number) => `Other limit ${place}`,
      /** Beside the length, where another window is as long. */
      mainLimit: "main limit",
      separateLimit: (place: number | null) =>
        place === null ? "separate limit" : `separate limit ${place}`,
      resets: (time: string) => `resets ${moment(time)}`,
      notLater: (time: string) => `resets by ${moment(time)}`,
      wasReset: (time: string) => `limit reset ${at(time)}, no new data`,
      ended: (time: string) => `limit reset by ${moment(time)}, no new data`,
      reached: "used up",
      quotaReached: "Quota used up",
      resetUnknown: "reset time unknown",
      noPercent: "percentage not reported",
      noWindow: "no such limit",
      note: "The limit counts everything the account spent, including outside adehq.",
      moreProjects: (count: number) => `${numbers.format(count)} more`,
      relations: {
        allowed: "on the project's list",
        bound: "running now",
        saved: "saved for a role or selected by default",
        used: "usage in 30d",
      },
      ceiling: (limit: string, state: string) =>
        `adehq ceiling ${limit}: ${state}`,
      ceilingZero: `adehq ceiling ${percentOf(0)}: roles do not start on this account`,
      share: (limit: string, state: string) =>
        `Project limit ${limit}: ${state}`,
      shareReached: (limit: string, state: string) =>
        `Project limit ${limit} used up: ${state}`,
      shareReset: "the limit has reset, no new data",
      shareZero: `Project limit ${percentOf(0)}: the project's roles do not start on this account`,
      /** Under the projects, where one of them has a limit. */
      shareNote:
        "The account's use is divided between projects by what adehq recorded. If nothing was recorded in this period, each project is counted all of it.",
      windowReached: "limit used up",
      quotaReachedCeiling: "quota used up, reset time unknown",
      noCurrentWindow: "limits have reset, no new data",
      unknown: "no data",
      qwenShare:
        "the project's use cannot be counted: the start of the Qwen Code quota period is not known",
      pace: {
        slowed: "Slowed down",
        room: (percent: string) => `${percent} left for new agents`,
        noRoom: "No room for new agents",
        here: "here",
        onTheseModels: "on these models",
        until: (time: string | null) =>
          time ? `until ${moment(time)}` : "until the limit resets",
        no_room: (window: string, left: string, until: string, place: string) =>
          `${window}: ${left}. New agents do not start ${place} ${until}.`,
        reserve_reached: (
          window: string,
          left: string,
          until: string,
          place: string,
        ) =>
          `${window}: ${left}, and you keep it in reserve. New agents do not start ${place} ${until}.`,
        new_worker_room: (
          window: string,
          left: string,
          until: string,
          place: string,
        ) =>
          `${window}: ${left}, and it is kept for work already started. New agents do not start ${place} ${until}.`,
        high_risk_margin: (
          window: string,
          left: string,
          until: string,
          place: string,
        ) =>
          `${window}: ${left}. Important tasks do not start ${place} ${until}: the limit may not be enough to finish them.`,
        claude_week_spare: (left: string, until: string) =>
          `Week: ${left}. If another Claude account has more than ${percentOf(50)} left, new agents take that one first ${until}.`,
        weekly_pace: (end: string, reset: string) =>
          `At this rate the weekly limit runs out at about ${moment(end)}, before its reset ${at(reset)}. New agents take another suitable model first if there is one.`,
      },
      until: (time: string) => `until ${moment(time)}`,
    },
    spend: {
      listLabel: "Token usage",
      amount: (count: number) =>
        count < 1000 ? numbers.format(count) : compact.format(count),
      noCache: "without cache reads",
      cacheNote:
        "Without cache reads: they reread context that was already sent.",
      kinds: {
        input: "Input",
        cache_write: "Cache writes",
        cache_read: "Cache reads",
        output: "Output",
      },
      columns: {
        name: "Name",
        tokens: "Tokens",
        price: "≈ at API prices",
        sessions: "Sessions",
      },
      sessions: (count: number) =>
        counted(count, {
          one: "session",
          few: "sessions",
          many: "sessions",
          other: "sessions",
        }),
      sessionsWith: (count: number) =>
        `Sessions with usage: ${numbers.format(count)}`,
      priced: (amount: string) => `≈ ${amount} at API prices`,
      pricedFrom: (amount: string) => `from ${amount} at API prices`,
      partial: (amount: string, share: string) =>
        `at least ${amount} at API prices, ${share} of tokens without a price`,
      cell: {
        priced: (amount: string) => `≈ ${amount}`,
        pricedFrom: (amount: string) => `from ${amount}`,
        partial: (amount: string, share: string) =>
          `at least ${amount}, ${share} of tokens without a price`,
      },
      /** A phone's row; its legend and its detail say the whole. */
      short: {
        priced: (amount: string) => `≈ ${amount} API`,
        pricedFrom: (amount: string) => `from ${amount} API`,
        partial: (amount: string) => `from ${amount} API`,
      },
      legend: "tokens · at API prices",
      unpriced: "no price",
      unpricedDetail:
        "Only models with one public price from their maker have a price",
      rate: (site: string, date: string) => `API prices: ${site}, from ${date}`,
      charges: "Charges: the provider does not let adehq read them",
      removed: "removed",
      noAccount: (client: string) => `${client}: no account`,
      noModel: (client: string) => `${client}: unknown model`,
      unallocated: (tokens: string) => `Unassigned · ${tokens}`,
      rest: (count: number) => `Others · ${numbers.format(count)}`,
      restNarrow: "Shorten the period or choose a project",
      breakdown: {
        project: "By project",
        account: "By account",
        model: "By model",
        role: "By role",
      } satisfies Record<Dimension, string>,
      missing: (count: number) =>
        `Not recorded: ${counted(count, {
          one: "launch",
          few: "launches",
          many: "launches",
          other: "launches",
        })}`,
      notBuilt: (client: string, count: number) =>
        `${client}: adehq does not record usage yet (${counted(count, {
          one: "launch",
          few: "launches",
          many: "launches",
          other: "launches",
        })})`,
      withoutUsage: (client: string, missing: number, launches: number) =>
        `${client}: ${numbers.format(missing)} of ${counted(launches, {
          one: "launch",
          few: "launches",
          many: "launches",
          other: "launches",
        })} without recorded usage`,
      causes:
        "Usage is missing when a launch spent no tokens or adehq could not read its usage.",
      modelIgnored: "launches regardless of model",
      footnote:
        "Only sessions of adehq roles are counted. The API price is not a bill: the subscription is paid separately.",
      empty: "No usage",
      emptyText: "adehq recorded no tokens in this period.",
    },
    modelOutcomes: {
      title: "First-review rating",
      detailTitle: "Task outcomes for this model",
      kind: "Task kind",
      kindHint: "The rating compares models on tasks of the selected kind.",
      closed: "Merged",
      reviewed: "Reviewed",
      passed: "On first review",
      sentBack: "Sent back",
      reopened: "Reopened",
      regressions: "Regressions",
      tokens: "Tokens per task",
      mixed: "Mixed",
      mixedHint:
        "Merged tasks whose main work cannot be credited to one model.",
      unattributed: "Without a model",
      unattributedHint: "Merged tasks whose model is unknown.",
      noUsage: "No data",
      empty: "No tasks credited to a model in this period.",
      minimum: (tasks: number, coverage: string) =>
        `From ${numbers.format(tasks)} merged tasks, with at least ${coverage} reviewed.`,
      score: "Rating",
      scoreMeaning: "Share of reviewed tasks approved on the first review",
      kinds: {
        implementation: "Implementation",
        critical: "Critical",
        design: "Design",
        research: "Research",
        routine: "Routine",
      },
      rating: {
        too_few: "Too few tasks",
        low_coverage: "Too few reviewed",
      },
    },
    models: {
      listLabel: "Models by number of sessions",
      legend: "sessions · tokens · at API prices",
      noRating:
        "No rating yet: adehq does not track tasks and does not know which ones a model completed.",
      columns: {
        model: "Model",
        client: "Agent program",
        hours: "Hours with usage",
        roles: "Roles",
        projects: "Projects",
      },
      more: (count: number) =>
        `${counted(count, {
          one: "more model",
          few: "more models",
          many: "more models",
          other: "more models",
        })}`,
      moreKinds: (count: number) => `${numbers.format(count)} more`,
      hours: (count: number) => `Hours with usage: ${numbers.format(count)}`,
      hoursNote: "Each hour with recorded token usage is counted once.",
      priceGuide: "≈ marks an API price estimate. “From” gives the minimum.",
      roles: (count: number) => `Roles: ${numbers.format(count)}`,
      projects: (count: number) => `Projects: ${numbers.format(count)}`,
      kinds: "By role",
      unknown: "Unknown model",
      empty: "No models",
    },
    card: {
      allLimits: "All limits",
      allSpend: "All usage",
    },
  },
  notifications: {
    title: "Agent notifications",
    desktop: "Desktop notifications",
    telegram: "Telegram notifications",
    connect: "Connect Telegram",
    disconnect: "Disconnect chat",
    connected: "Chat connected",
    connecting: "Getting your connection link…",
    openTelegram: "Open Telegram",
    start: "and press Start.",
    failure: {
      unavailable: "The bot is unavailable. Try connecting again later.",
      rejected: "Telegram rejected the connection. Try again.",
      expired: "The link expired. Get a new link.",
    },
  },
  lan: {
    title: "Browser access on the home network",
    hint: "adehq with your projects opens in the browser of a phone or another computer on the same network.",
    plainHttp:
      "The connection is plain HTTP without encryption. Turn it on only on your own home network, not in a café or an office.",
    port: "Port",
    savePort: "Save port",
    confirmChange: "Confirm browser access change",
    confirmEffect: (port: number) =>
      `Allow paired browsers to connect on port ${port}.`,
    portHint: "From 1024 to 65535, 8740 by default.",
    off: "Currently off.",
    open: "Open in a browser:",
    failure: (code: string, port: number) =>
      (
        ({
          no_private_address:
            "This computer has no home network address. adehq never opens access on public addresses.",
          port_in_use: `Port ${port} is used by another program. Choose another port.`,
          unsupported: "Browser access does not work on this system yet.",
          os_error: "The system did not let adehq open the port.",
        }) as Partial<Record<string, string>>
      )[code] ?? `Access did not open: ${code}.`,
    retry: "adehq tries again every 30 seconds.",
    showCode: "Show code",
    newCode: "New code",
    codeLabel: "Pairing code",
    codeHint: (until: string, attempts: number) =>
      `Enter it on the adehq page in the browser. The code works until ${until}, attempts: ${attempts}.`,
    devices: "Devices",
    noDevices: "No devices are paired.",
    pairedAt: (date: string) => `paired: ${date}`,
    lastSeen: (date: string) => `last seen: ${date}`,
    neverSeen: "not connected yet",
    online: "online now",
    revoke: "Disconnect",
    revokeLabel: (name: string) => `Disconnect “${name}”`,
    elsewhere:
      "Browser access is turned on and off on the computer where adehq runs.",
    when: (iso: string) => when(iso),
    clock: (iso: string) => clock.format(new Date(iso)),
    pairing: {
      title: "adehq in the browser",
      lead: "Pair this browser with adehq on your computer.",
      steps:
        "On the computer, open Settings, turn on “Browser access on the home network” and press “Show code”.",
      code: "Code from the adehq window",
      name: "Name of this device",
      submit: "Pair",
      submitting: "Pairing…",
      revoked:
        "This device was disconnected in adehq settings. Pair it again to come back.",
      plainHttp:
        "The connection is not encrypted: use it on your home network only.",
      wrong: (left: number) =>
        left > 0
          ? `The code did not match. Attempts left: ${left}.`
          : "The code did not match and no attempts are left. Show a new code on the computer.",
      expired: "The code has expired. Show a new one on the computer.",
      none: "The code was used or not shown. Show a new one on the computer.",
      unreachable: "Could not reach adehq on the computer.",
      tryAgain: "Try again",
      names: { phone: "Phone", tablet: "Tablet", computer: "Browser" },
    },
  },
  remote: {
    title: "Phone access over the internet",
    hint: "Your phone reaches adehq through our relay server from any network. The connection is encrypted between the phone and this computer; the relay cannot read it.",
    state: (state: string, relay: string) =>
      (
        ({
          off: "Off. It turns on when you show a QR code.",
          connecting: `Connecting to the relay ${relay}…`,
          online: `Connected through ${relay}.`,
          failed: "The connection did not start.",
        }) as Partial<Record<string, string>>
      )[state] ?? state,
    failure: (code: string) =>
      (
        ({
          key_unavailable:
            "adehq cannot read or write its key, remote.key in its state folder. Show a QR code to try again.",
          os_error:
            "The system did not let adehq open the connection. Show a QR code to try again.",
        }) as Partial<Record<string, string>>
      )[code] ?? `The connection did not start: ${code}.`,
    showQr: "Show QR code",
    newQr: "New QR code",
    qrLabel: "QR code to pair a phone",
    scan: (until: string) =>
      `Point the phone's camera at the code. It works until ${until} and pairs one device.`,
    link: "Pairing link",
    copy: "Copy link",
    copied: "Copied",
    linkHint:
      "You can send the link to yourself and open it on the phone. Do not share it: anyone with it can pair while it works.",
    codeLabel: "Code to type on the phone",
    codeHint: (until: string, attempts: number) =>
      `Type it when the adehq page on the phone asks for a code. It works until ${until}, attempts: ${attempts}.`,
    codeSpent:
      "The code no longer works. The QR code and the link work until they expire.",
    access: { lan: "home network", remote: "over the internet" },
    clock: (iso: string) => clock.format(new Date(iso)),
  },
  /** S10-c: the accounts screen in Settings (accounts.md). */
  accounts: {
    limitPolicy: {
      scope:
        "At this threshold, adehq stops the agent and won’t start new agents on the account. If you chose the account yourself, the agent keeps working until it reaches the provider’s limit.",
      action: "What to do",
      commonValue: (percent: number, moves: boolean) =>
        `Use the common setting (${percentOf(percent)}, ${moves ? "switch" : "wait for reset"})`,
      reload: "Reload values",
      save: "Save",
      loading: "Loading limit settings…",
      saved: "Limit settings saved.",
      loadFailed: "Could not load limit settings.",
      saveFailed:
        "Could not verify whether the setting was saved. Reload the values and try again.",
      refusedAt: (used: number, threshold: number) =>
        `The account has used ${percentOf(used)}. The project threshold is ${percentOf(threshold)}.`,
      title: "When usage reaches the limit",
      percent: "Used (%)",
      move: "Switch to another subscription if one has room",
      waitForReset: "Stop and wait for reset",
      useCommon: "Use the common setting",
      custom: "Set for this project",
      help: "Both the five-hour and the weekly limit count. The agent finishes its current turn, so use can go slightly over.",
      unmeasured: "Qwen Code and OpenCode run until the provider’s limit.",
      openSettings: "Limit settings",
      noAccounts: "No project accounts selected. There is nowhere to switch.",
      chooseAccounts: "Choose project accounts",
      continueAfterReset: "After the reset, choose Continue.",
      waitingForEvidence:
        "Agent stopped. Waiting for an updated usage reading.",
      unknownReset: "Agent stopped. The reset time is unknown.",
      invalidPercent: "Enter a whole number from 1 to 100.",
      conflict: "The setting changed. Reload the values before saving.",
      refused: "The project’s subscription usage threshold has been reached.",
    },
    keys: {
      add: "Add API key",
      stepOne: "Step 1 of 2",
      stepTwo: "Step 2 of 2",
      key: "Key",
      consoleHint: (vendor: string) =>
        `You create the key in the ${vendor} console.`,
      openKeys: "Open the keys page",
      billing: "Work on a key is billed separately from your subscription.",
      storage:
        "adehq keeps the key in the system key store. It is never in adehq’s logs or backups.",
      check: "Check",
      checkAgain: "Check again",
      checkStatus: "Check status",
      pendingAdd: "The key is still being saved.",
      pendingReplacement:
        "The previous key could not be deleted and is still stored on this computer. adehq will try again.",
      pendingAddCleanup:
        "A key that was not added could not be deleted and is still stored on this computer. adehq will try again.",
      revokeKey: (vendor: string) => `Revoke the key at ${vendor}`,
      revokePreviousKey: (vendor: string) =>
        `Revoke the previous key at ${vendor}`,
      retryCleanup: "Try again",
      recovering: "Check whether the key was saved before trying again.",
      saved: "Key saved",
      chip: {
        stored: "Key checked",
        missing: "Key missing",
        locked: "Key store locked",
        rejected: "Key rejected",
      },
      state: {
        stored: "Key checked",
        missing: "No key here. Paste it again.",
        locked: "The key store is locked.",
        rejected: "The vendor rejected the key.",
      },
      checkedAt: (time: string) => `Key checked, ${moment(time)}`,
      pasteAgain: "Paste the key again",
      replace: "Replace key",
      replaceHint: (vendor: string) =>
        `Replace the key with one from the ${vendor} console.`,
      remove: "Delete key",
      removeAccount: "Remove account",
      removeAccountNote: (vendor: string) =>
        `Remove the account and its key from adehq? The history stays, but adehq cannot bring the key back. With the vendor the key goes on working until you delete it in the ${vendor} console.`,
      removing: "Deleting the key…",
      removeNote: (vendor: string) =>
        `This deletes the key from adehq. The key still works until you delete it in the ${vendor} console.`,
      checking: "Checking the key…",
      unlockPrompt: "Unlock the key store in the system’s window.",
      readOnlyCheck:
        "The check only reads the list of models and starts no agent.",
      cancel: "Cancel",
      ok: "OK",
      closed: "Done",
      working: "The key works",
      payer: "Who pays",
      namedPayer: (vendor: string, ref: string) =>
        `${vendor} organization …${ref}, from its API account`,
      apiPayer: (vendor: string) => `${vendor} API account`,
      subscription: "Subscription",
      unused: "Not used",
      balance: "Balance",
      balanceUnavailable: (vendor: string) =>
        `${vendor} does not tell it for this key.`,
      seeBalance: "See it in the console",
      models: "Models",
      showModels: "Show models",
      modelsUnavailable: "The installed program could not return its models.",
      listedModels: (count: number, vendor: string) =>
        `${count} ${count === 1 ? "model" : "models"}, listed by ${vendor}`,
      spendingOff:
        "adehq cannot start agents on this key yet. You can add and check the key now.",
      previousKeyInUse:
        "Agents already running switch to the new key within a minute. Until then the previous key pays.",
      retry: "Retry",
      rejected: (vendor: string) =>
        `${vendor} did not accept this key. Check that you copied all of it and that it was not deleted in the console.`,
      checkRejected: (vendor: string) =>
        `${vendor} rejected the key. Check whether it is still active in the console.`,
      noPermission:
        "This key does not have permission to list models. Allow it in the console or use another key.",
      silent: (vendor: string) =>
        `${vendor} did not answer within 10 seconds. The key is not saved and is still in the field.`,
      checkSilent: (vendor: string) =>
        `${vendor} did not respond. Check the key again.`,
      notRead: "The key was not read: the key store is locked.",
      notSaved: "The key was not saved: the key store is locked.",
      notDeleted: "The key was not deleted: the key store is locked.",
      inUse:
        "This key is in use. Stop the agent or close the terminal and try again.",
      inUseRole: (role: string, project: string, others: number) =>
        others
          ? `${role}, ${project} is working on this key, along with ${numbers.format(others)} more. Stop the agents or close the terminals and try again.`
          : `${role}, ${project} is working on this key. Stop it and try again.`,
      inUseTerminal: (tab: string, others: number) =>
        others
          ? `The key is open in the ${tab} tab and in ${counted(others, {
              one: "more session",
              few: "more sessions",
              many: "more sessions",
              other: "more sessions",
            })}. Stop the agents or close the terminals and try again.`
          : `The key is open in the ${tab} tab. Close the terminal and try again.`,
      unavailable: {
        check: "The key was not read: the key store is unavailable.",
        save: "The key was not saved: the key store is unavailable.",
        remove: "The key was not deleted: the key store is unavailable.",
      },
      checkStore: (linux: boolean) =>
        `Check that it is running on your system${linux ? " (for example, KWallet or GNOME Keyring)" : ""}.`,
      useDesktop: "Open adehq on your computer to perform this key action.",
      insecure:
        "Add the key in adehq on your computer. Over the home network it would travel unencrypted.",
      interrupted:
        "The connection was interrupted. Check the account list or try again.",
    },
    /** ADE-946: whether a subscription can charge extra after its limit, asked for all at once. */
    extraCharges: {
      checked: (iso: string) => `No extra charges. Checked ${at(iso)}.`,
      checkedEnabled: (iso: string) =>
        `Extra charges are on. Checked ${at(iso)}.`,
      creditsMayBeSpent: (iso: string) =>
        `There are credits on the balance, and work may spend them. Checked ${at(iso)}.`,
      byYourAnswer: "No extra charges, by your answer.",
      checkFailed: "It could not be checked just now.",
      checkAgain: "Check again",
      enabled: "Extra charges are on: usage after the limit costs money",
      automaticTopUp: (name: string) =>
        `Is automatic top-up on for “${name}”? It has no credits now, but with top-up on OpenAI can buy them by itself.`,
      topUpWhere: "Settings, Usage",
      topUp: { off: "Off", on: "On", dont_know: "I don't know" },
      /** The whole sentence of a form with a list of accounts; `charged` stands beside buttons. */
      leftToPerson,
      /** The same two of accounts that are signed in with a token. */
      leftByToken,
      byToken: (accounts: readonly string[]) =>
        `${leftByToken(accounts)}. ${accounts.length === 1 ? "You can start on it" : "You can start on one of them"}.`,
      /** At the account field of a form that was sent without one. */
      unchosen: "Choose an account.",
      charged: (accounts: readonly string[]) =>
        `${leftToPerson(accounts)}. ${accounts.length === 1 ? "You can start on it" : "You can start on one of them"} or check the charges first.`,
      mark: "extra charges are possible",
      unchecked:
        "Nobody has checked whether this account can charge extra after the limit.",
      startOn: (account: string) => `Start on “${account}”`,
      check: "Check",
      title: "Can it charge extra after the limit?",
      lead: "It could not be checked, please answer yourself. Look in the settings of each account.",
      noAutoMove: "adehq will not move here by itself.",
      /** Not for a program that never shows who pays. */
      promise:
        "Where nothing extra can be charged, adehq can start agents by itself. Where it can, or you are not sure, it starts them only when you ask.",
      signedIn: "Signed in as",
      inBrowser: "Sign in to this account in the browser.",
      where: {
        claude_code:
          "if the Usage credits section is off, nothing extra can be charged.",
        codex:
          "Settings, Usage: if there are no credits on the balance and automatic reload is off, nothing extra can be charged.",
        antigravity:
          "In Antigravity, type /settings: if Use AI Credits is off, nothing extra can be charged.",
      },
      answers: {
        none: "No extra charge",
        possible: "It can",
        unknown: "Not checked",
      },
      save: "Save the answers",
      saving: "Saving…",
      later: "Not now",
      close: "Close",
    },
    /** ADE-946: which accounts a project works on. */
    choice: {
      title: "Accounts this project works on",
      template: "Accounts new projects work on",
      lead: "adehq starts this project's agents on these accounts only.",
      nowLead:
        "This is where the project's agents start and how much is left there.",
      templateLead:
        "A new project starts with this choice. Projects you already have do not change.",
      all: "All connected subscriptions",
      allHint:
        "Including ones you connect later. Paid keys are not part of this.",
      allAppliesNow: "Applies at once, also to agents already at work.",
      chosen: "Only the ones I choose",
      chosenHint: "Tick the ones you want and put them in order.",
      pick: "adehq picks a model for the task, then the first account from the top that has that model and some limit left.",
      move: "When a limit runs out, continue on another subscription",
      moveHint:
        "Only onto subscriptions you marked as having no extra charges. If only a subscription of another program is free, the agent starts a new session there and gets the notes of the old one.",
      moveOff: "Off now: the agent stops and waits for the reset.",
      moveUnsaved: "Off now. It turns on when you save.",
      nowhere:
        "There is nowhere to continue yet: no other account has been checked. When the limit runs out, the agent stops and waits for the reset.",
      nowhereWithDatedAnswer:
        "There is nowhere to continue yet: adehq does not pick any other account by itself at the moment.",
      now: "Now an agent starts on the account it used last time, and a new one on the default account of its program. When the limit runs out, the agent waits for the reset.",
      nowListed: (accounts: readonly string[], moves: boolean) =>
        accounts.length === 1
          ? `The project's account: ${namedAccounts(accounts)}. An agent starts where it worked last time, and a new one on this account if it works in the same program. When the limit runs out, the agent waits for the reset.`
          : `Order of the accounts: ${orderedAccounts(accounts)}. An agent starts where it worked last time, and a new one on the first of them for its program. When the limit runs out, the agent ${moves ? "moves to another of them" : "waits for the reset"}.`,
      nowLimit: (percent: number) =>
        `Now the project uses at most ${percentOf(percent)} of every account.`,
      toAll: "Switch to all subscriptions",
      toChosen: "Choose accounts",
      claudeCopyAsk: (accounts: readonly string[]) =>
        `When moving between accounts, Claude copies the conversation. Its whole history and the files Claude has read will be visible on the new account. Allow this for ${namedAccounts(accounts)}?`,
      claudeCopyAllow: "Allow",
      claudeCopyAllowed:
        "You allowed Claude conversations to be copied between accounts in this project.",
      claudeCopyDecline: "Don't allow",
      toAllNote:
        "After the switch adehq itself picks the program, the model and an account with some limit left for starts where you name none, and continues on another subscription when a limit runs out.",
      /** The accounts that adehq does not pick by itself, each sort with its own reason. */
      few: (
        checked: number,
        of: number,
        token: readonly string[] = [],
        /** The programs that never show who pays, one for each such account. */
        unseen: readonly string[] = [],
        /** Left out for a reason that only their own rows tell. */
        others = 0,
      ) => {
        const unchecked = of - checked - token.length - unseen.length - others;
        const count = unchecked === 1 ? "one" : numbers.format(unchecked);
        return [
          checked === 0
            ? "Agents can start on these accounts, but adehq does not pick them by itself yet."
            : `adehq picks only ${numbers.format(checked)} of ${numbers.format(of)} accounts by itself.`,
          ...(unchecked > 0
            ? [
                checked === 0
                  ? `Nobody has checked whether ${count} of them can charge extra after the limit.`
                  : `On ${count} more it is not checked whether extra charges are possible after the limit.`,
              ]
            : []),
          ...(token.length > 0 ? [`${onToken(token)}.`] : []),
          ...unseen.map(unseenPayer),
        ].join(" ");
      },
      unseen: unseenPayer,
      noneChecked:
        "Nobody has checked whether the accounts can charge extra after the limit. Agents can start on them, but adehq does not pick them by itself yet.",
      recheckCharges: (count: number) =>
        count === 1
          ? "One more account needs a check for extra charges after the limit."
          : `${numbers.format(count)} more accounts need a check for extra charges after the limit.`,
      checkAgainAtStart: (iso: string) =>
        `No extra charges ${at(iso)}, adehq checks again before a start.`,
      needsNewCheck: (iso: string) =>
        `No extra charges ${at(iso)}, needs a new check.`,
      oneUnchecked:
        "Nobody has checked whether this account can charge extra after the limit. Agents can start on it, but adehq does not pick it by itself yet.",
      unchecked:
        "adehq does not pick it by itself: nobody has checked whether it can charge extra after the limit.",
      possible:
        "adehq does not pick it by itself: extra charges beyond the subscription are possible here.",
      byToken:
        "adehq does not pick it by itself: it is connected by a token, and adehq cannot tell whose subscription it is.",
      payerUnseen: (program: string) =>
        program === "Antigravity"
          ? antigravityProof.missing
          : `adehq does not pick it by itself: ${program} does not show who pays for the work.`,
      signedByKey:
        "adehq does not pick it by itself: it is signed in with a paid key.",
      held: (until: string) =>
        `On hold until ${moment(until)}. adehq does not use it before then.`,
      unmeasured:
        "adehq cannot see what is left here and does not pick this account by itself.",
      key: "Paid key. Every request here costs money, so it is not part of “all subscriptions”.",
      keys: "Paid keys",
      spare: "Spare",
      spareNote: "Used when the other ticked accounts have no room.",
      makeSpare: "Make it a spare",
      makeMain: "Do not keep it as a spare",
      setLimit: "Set a limit",
      limitWeek: "In a week this project may use here at most",
      limitFive: "In 5 hours at most",
      limitSpare: "Use it while the account has used at most",
      limitNote:
        "At the limit no new agents start here, and working ones finish their turn. Other projects go on.",
      dropLimit: "Remove the limit",
      limitIs: (percent: number, period: string) =>
        `Project limit: ${percentOf(percent)} (${period})`,
      spareIs: (percent: number, period: string) =>
        `Used while the account has used at most ${percentOf(percent)} (${period})`,
      spareOver: (percent: number, period: string, reset: string | null) =>
        `More than ${percentOf(percent)} of the account is used (${period}), so adehq does not use it now${reset ? `. Resets ${moment(reset)}` : ""}.`,
      showAll: (count: number) => `Show all (${numbers.format(count)})`,
      showLess: "Show only the ones that matter now",
      moves: (names: readonly string[]) =>
        `${names.length === 1 ? "This agent will finish its turn" : "These agents will finish their turn"} and move to another ticked account, or stop if there is no room: ${firstNames(names)}.`,
      movesAll: (names: readonly string[]) =>
        `${names.length === 1 ? "This agent will finish its turn" : "These agents will finish their turn"} and move to another subscription, or stop if there is no room: ${firstNames(names)}.`,
      stops: (names: readonly string[]) =>
        `Will stop at the end of ${names.length === 1 ? "its" : "their"} turn: ${firstNames(names)}.`,
      unticked: (accounts: readonly string[]) =>
        accounts.length === 1
          ? `The account ${namedAccounts(accounts)} is no longer ticked.`
          : `The accounts ${namedAccounts(accounts)} are no longer ticked.`,
      keyLeft: (accounts: readonly string[]) =>
        accounts.length === 1
          ? `The account ${namedAccounts(accounts)} is not part of “all subscriptions”.`
          : `The accounts ${namedAccounts(accounts)} are not part of “all subscriptions”.`,
      unstopped: (client: string) =>
        `${appName} does not stop a running ${client} agent. Stop it yourself.`,
      limitEnds: (percent: number) =>
        `The ${percentOf(percent)} limit on every account will stop working. To keep it, choose “Only the ones I choose”.`,
      limitsEnd:
        "The limits on the accounts will stop working. To keep them, choose “Only the ones I choose”.",
      nobody: "Tick at least one account to save.",
      save: "Save",
      saving: "Saving…",
      again: "Try again",
      cancel: "Cancel",
      saved: "Saved.",
      savedAll: "Saved. The project works on all connected subscriptions.",
      failed:
        "Could not save. Nothing has changed, and your edits are still here.",
      conflict:
        "The choice was changed in another window. We will show the new one, and your edits will not be saved.",
      showNew: "Show the new one",
    },
    plan: {
      primaryAvailable: "Primary accounts have room",
      reviewVendor: "The review requires a different model provider",
      reviewSubject: "The review still needs a subject",
      handoverFailed: "Account handover failed",
      switched: (to: string, from: string) => `Switched from ${from} to ${to}`,
      /** ADE-985: back before the reset that was announced for that account. */
      returnedEarly: "Back early: the account's limit has room again",
      /** ADE-519: the plan would have taken `from`, which slows down near its limit. */
      slowedFrom: (to: string, from: string, until?: string) =>
        `The agent runs on “${to}”: account “${from}” is slowed down until ${until ? moment(until) : "the limit resets"}.`,
      claudeReserve:
        "Little of the limit is left on the Claude accounts, and it is kept for other tasks. The agent runs on another model.",
      /** ADE-683: a new session that ADE opened by itself on another model. */
      modelChanged: (from: string, to: string, reason?: string) =>
        `Changed the model from ${from} to ${to}${reason ? `: ${reason}` : ""}.`,
      modelReasons: {
        not_allowed: "new sessions on the old one are off in settings",
        paused: "the old one is paused",
        not_on_account: "the old one is not on this account",
        no_room: "too little limit was left for the old one",
        overloaded: "the old one was overloaded",
      },
      title: "adehq picks the account",
      edit: "Change the project’s accounts",
      automatic: "Switch when the project limit or account limit is reached",
      handover:
        "Switching programs starts a new session with the role’s context.",
      staysWithClient:
        "If a Claude Code agent hits its account limit mid-task, it stays in Claude Code and waits for the reset or an available Claude account.",
      weekly: "Weekly project limit",
      short: "5-hour project limit",
      window: "Limit period",
      weekWindow: "Week",
      shortWindow: "5 hours",
      unlimited: "No limit",
      current: "Current",
      /** After the account in that row: the person picked it for this agent. */
      youChose: "you chose it",
      next: "Next",
      up: "Move up",
      down: "Move down",
      drag: "Drag to reorder",
      actions: "Account actions",
      reload: "Load again",
      loading: "Loading the project’s accounts…",
      emptySave: "Tick at least one account to save.",
      noProjectAccount:
        "This project's agents have no available account. Add one for them to work on.",
      retrying: "Loading the project’s accounts again…",
      readTooLarge:
        "The list of the project’s accounts is too long for adehq to show.",
      readRefused: "Could not load the project’s accounts.",
      /** The same lines where the list is the one that new projects start with. */
      forNew: {
        loading: "Loading the accounts for new projects…",
        retrying: "Loading the accounts for new projects again…",
        readTooLarge:
          "The list of the accounts for new projects is too long for adehq to show.",
        readRefused: "Could not load the accounts for new projects.",
      },
      checking: "Checking account eligibility…",
      unknown: "No data",
      unavailable: "Account unavailable",
      removed: "Account removed",
      signedOut: "Sign-in required",
      signIn: "Sign in",
      metered: "Subscription required",
      spent: "Project limit or account limit reached",
      noWindow: "No usable reading for this period",
      noModel: "Required model or effort unavailable",
      clientUnavailable: "Program or action unavailable on this platform",
      clientNotChosen: (client: string) =>
        `${appName} does not choose ${client} by itself: it does not know its cost or what is left`,
      billing: "Subscription route unverified",
      held: "Account on hold",
      overloaded: "The provider's model is overloaded right now",
      paused: "The project is paused",
      limitsUnknown: "Limits have not been checked",
      noRoom: "Not enough limit left",
      reserveReached: "Only this account's reserve is left",
      newWorkerRoom: "The rest of the limit is kept for agents already at work",
      burstCap:
        "Many agents were started here within 20 minutes, a new one a little later",
      homeMissing: "Account folder is missing",
      homeChanged: "The account's folder was replaced",
      noEligibleOption: "None of this account's models fits right now",
      noCandidate: "No eligible account",
      resume: (program: string | undefined) =>
        program
          ? `The session continues if ${program} verifies the move`
          : "The session continues if the agent program verifies the move",
      fresh: "Starts a new session with handover",
      start: "Starts a new session",
      total: (value: number, period = "week", reached = false) =>
        accountQuotaLeft(quotaRemaining(value, reached), period),
      use: (name: string, value: number, cap: number | null) =>
        projectUsed(value, cap, name || null),
      reset: (when: string) => `Reset: ${when}`,
      blocked: (role: string, why: string) => `${role}: ${why}`,
      worker: (number: string) => `Worker ${number}`,
    },
    importRouter: {
      title: "Import router settings",
      intro:
        "Choose accounts.json and compact.json from the same setup. Review the proposed changes before importing.",
      selectFile: (file: string) => `Choose ${file}`,
      homePolicy:
        "Accounts use their existing folders. Keep those folders available after switching. Check sign-in separately.",
      deferred:
        "The import does not carry over API budgets, account weights, credit rules, or recovery. Sessions are kept for future recovery. The import does not launch agent programs.",
      notImported: "Not imported",
      withoutEffect: `These rules have no effect in ${appName}`,
      withoutEffectHelp: `The files set budgets, limits or prohibitions that ${appName} does not apply. Set the ones you need before you switch.`,
      refreshed: "Preview refreshed. Choices for unchanged rows were kept.",
      removed: (rows: string) => `Removed from the preview: ${rows}`,
      rowChanged: "New or changed since the previous preview. Review this row.",
      holds:
        "I reviewed active timed holds in the router. They require separate handling.",
      preview: "Preview",
      refresh: "Review choices",
      reviewHint:
        "“Review choices” updates the preview. Only “Confirm import” saves changes.",
      confirm: "Confirm import",
      cancel: "Cancel",
      close: "Close",
      accounts: "Accounts",
      pins: "Project account lists",
      roles: "Standing roles",
      skip: "Skip this row",
      choose: "Choose",
      keep: "Keep setting",
      label: "Account label",
      kind: "Account kind",
      overage: "Overage",
      kinds: {
        subscription: "Subscription",
        api_key: "API key",
        prepaid: "Prepaid",
      },
      overages: {
        none: "No overage",
        possible: "Overage possible",
        unknown: "Overage unknown",
      },
      replacement: "Use an existing Qwen account",
      reviewPolicy: "I reviewed the deferred credit, quota or key settings.",
      makeDefault: (program: string | undefined) =>
        `Use as the first default account for ${program ?? "the agent program"}`,
      default: (program: string | undefined) =>
        `Default account for ${program ?? "the agent program"}`,
      ceiling: "Subscription ceiling (%)",
      ceilingHint: (cap: number) =>
        `Suggested ${percentOf(cap)}: at this usage the router switches Claude accounts.`,
      paused:
        "A zero ceiling is a persistent hold. Change it in Accounts to resume use.",
      change: (before: string, after: string) => `Preview ${before} → ${after}`,
      pinPolicy:
        "Applying this order makes it the project's list of accounts. adehq starts roles by itself only on accounts in this list. A ceiling can stop a running generation. The import skips overflow rules, credit rules and timed holds.",
      adoptPlan: "Applying this order sets the project's list of accounts",
      keepPlan: "Applying this order replaces the project's list of accounts",
      proposedPlan: "Proposed list of accounts",
      oldShare: (share: string) =>
        `The old project limit (${share}) also covered other periods. Check the separate 5-hour limit.`,
      switchChange: (before: boolean, after: boolean): string =>
        before === after
          ? after
            ? "Automatic switching stays on."
            : "Automatic switching stays off."
          : after
            ? "Automatic switching will turn on."
            : "Automatic switching will turn off.",
      switchPreview: (enabled: boolean): string =>
        enabled
          ? "Automatic switching is on in this proposal."
          : "Automatic switching is off in this proposal.",
      byKind: "First choices by task",
      candidateNote:
        "Accounts are listed in order for the first matching model. At launch, adehq checks model access, sign-in and available quota. Reviews also depend on the author.",
      noCandidate: "No matching account",
      standingHelp: (clients: string, willSave = true) =>
        `${willSave ? "Confirmation saves the selected list even without a match. " : ""}To start these roles automatically, add an available account for ${clients} to the list.`,
      standingFallback: (willSave: boolean) =>
        `${willSave ? "You can save the list. " : ""}Check which program the model rules pick and add an available account for it to the list.`,
      pinUpdate: "The import will save this list of accounts for the project.",
      pinKeep:
        "The import will leave this project's account settings unchanged.",
      pinUnchanged: "This project's list of accounts already matches.",
      pinPendingReview: (review: string) =>
        `Draft changed. Select “${review}”.`,
      pinSkip: "The import will skip this project's list of accounts.",
      skipPlan: "Skip this project's list of accounts",
      sourceOrder: "Source order",
      currentOrder: "Current order",
      proposedOrder: "Available in source order",
      noPlan: "this project has no list of accounts yet",
      noAccounts: "no accounts",
      missingAccount: "Missing from the file's account list.",
      deferredAccount: "This import skips API accounts.",
      skippedAccount: "You skipped this account.",
      zeroCeiling: `A ${percentOf(0)} ceiling pauses this account.`,
      keptInOverflow: "This account stays in the project’s overflow list.",
      duplicateAccount: "This account is already in the list.",
      applyWithout: (names: string) => `Save without ${names}`,
      applyOnce: "Save each account only once",
      applyPin: "Apply this order",
      applyReduced: "Apply this reduced list",
      share: "Project limit (%)",
      project: "Project",
      session: "Pending session",
      take: "Take from the router",
      keepOwn: "Keep",
      left: (count: number) => `Left to choose: ${count}`,
      rules: {
        title: "Model selection rules",
        intro:
          "The router has different rules. For each one, take the router's or keep yours.",
        now: (value: string) => `In ${appName} now: ${value}`,
        router: (value: string) => `In the router: ${value}`,
        fable: "Fable models",
        allowed: "allowed",
        notAllowed: "not allowed",
        effort: "Highest effort",
        noLevel: (level: string) =>
          `${appName} rules have no ${level} level; max is used instead.`,
        claudeReserve: "Save the weekly Claude limit",
        reserveOn: (kinds: string) =>
          kinds ? `yes, staying on Claude: ${kinds}` : "yes",
        reserveOff: "no",
        burst: "New sessions per account in 20 minutes",
        burstHelp: "If the number was changed for a while, keep yours.",
        burstNone: `The router has 0, no new sessions. The lowest value in ${appName} is 1, so the rule is not imported.`,
        accountReserve: (account: string) => `Reserve of “${account}”`,
        reserveAmount: (percent: number) =>
          percent === 0 ? "no reserve" : `${percentOf(percent)} reserved`,
        accountReserveHelp: (percent: number) =>
          `With ${percentOf(percent)} or less left, no new work starts and started work goes on.`,
        project: (project: string) => `Project “${project}”`,
        paused: "paused",
        active: "active",
        pauseHelp: `While paused, ${appName} starts no agents by itself.`,
        damaged:
          "The selection rules file is damaged, so rules cannot be imported. Fix it in Settings.",
        saved: (count: number) => `Selection rules saved: ${count}.`,
        notSaved: `The selection rules are not saved. ${appName} still uses the old rules.`,
        saveAgain: "Save the rules again",
        changed:
          "The selection rules changed during the import. Open the import again and compare them.",
        expired: "Open the import again and compare the selection rules.",
      },
      /** What a rule without effect is about, beside its place in the files. */
      fields: {
        noClaudeReviews: "Claude does no reviews",
        standingAstra: "Separate effort for standing roles on Astra",
        grantOnly: "The API key spends its grant only",
        ceiling: "Spending ceiling",
        exclude: "Who gets no grant work",
        dutyNotes: "Notes for the duty agent",
      },
      reread: {
        notChosen: "Not chosen",
        left: "Not reread:",
        enabled: (setting: string) =>
          `After the conversation is summarized, the agent gets excerpts from these files. The import turns on “${setting}”.`,
        incomplete: "Choose both files to turn on memory for this role.",
        kept: "This role already has both files chosen. The import does not change them.",
        client: (client: string) =>
          `In ${client}, ${appName} does not bring the selected files back after a conversation is summarized.`,
        standingOnly: "This memory is available only to standing roles.",
        tooLong: (limit: number) =>
          `More than ${limit} files to reread. The import leaves them out.`,
        project: (project: string) => `Project “${project}”: rule files`,
        none: "none",
        decisions: "decisions",
        noDecisions: "no decisions file",
        projectHelp: (setting: string) =>
          `Claude Code roles with “${setting}” turned on get these files.`,
        whole:
          "The import saves the file path. After the summary, adehq passes along an excerpt and says where to read the rest if the text does not fit.",
        outside: "outside the project folder, not imported.",
        native: "Claude Code reloads this file on its own.",
        missing: "the file is missing, not imported.",
        notMarkdown: (file: string) =>
          `The decisions file ${file} is not imported: ${appName} reads only .md.`,
      },
      model: {
        question: (role: string) => `Model and effort of “${role}”`,
        row: (model: string | null, effort: string | null) =>
          model
            ? `Model: ${model}${effort ? `, effort ${effort}` : ""}`
            : `Effort: ${effort ?? "default"}`,
        pair: (model: string | null, effort: string | null) =>
          `${model ?? "default model"}${effort ? `, effort ${effort}` : ""}`,
        now: (pair: string) => `Now: ${pair}`,
        router: (pair: string) => `In the router: ${pair}`,
        notListed: (client: string) =>
          `${client} does not list this model for the account.`,
        notChecked:
          "The import did not check whether the account has this model.",
        effortUnsupported: (client: string, effort: string) =>
          `${client} has no ${effort} effort level; the default is used.`,
        startWith: "Start with it",
        clientDefault: (client: string) => `Default model of ${client}`,
      },
      byPlan: "Automatic",
      byPlanHelp: "adehq picks the program, model and effort.",
      ownAccount: (plan: boolean) =>
        `The role will start on this account.${plan ? " You can return to the automatic choice when you start it." : ""}`,
      roleKey: "Role key (pm, lead or a worker slug)",
      useKey: "Confirm this role key",
      standing: "Standing role",
      standingRoleHelp:
        "A standing role keeps running after it returns a task.",
      roleAccount: "Role account",
      suggested: "Suggested",
      seats: {
        pm: "PM",
        lead: "Lead",
        worker: "Worker",
        duty: "Duty",
        reviewer: "Reviewer",
        agent: "Agent",
      },
      language: {
        copied: (language: string) => `Answer language: ${language}`,
        kept: (language: string) =>
          `Answer language: ${language}. The role already has it, and the import keeps it.`,
        unknown: (role: string) =>
          `compact.json, sessions[].language, role “${role}”: ${appName} does not know this language. The role's answer language stays as it is.`,
        clientUnavailable: (program: string | undefined) =>
          `Reply language selection is currently unavailable for ${program ?? "the agent program"}. The import will not save this language.`,
        saved: "Answer language saved for these roles:",
      },
      permission: {
        row: (permission: string) => `Permissions: ${permission}`,
        saved: "Permissions of these roles:",
      },
      /** Names what was saved; an import that changed nothing names all three. */
      receipt: (accounts: number, pins: number, roles: number) => {
        const nothing = accounts + pins + roles === 0;
        const saved = [
          ...(nothing || accounts > 0
            ? [`${accounts} ${accounts === 1 ? "account" : "accounts"}`]
            : []),
          ...(nothing || pins > 0
            ? [`${pins} ${pins === 1 ? "project setting" : "project settings"}`]
            : []),
          ...(nothing || roles > 0
            ? [`${roles} ${roles === 1 ? "role" : "roles"}`]
            : []),
        ];
        return `Saved ${[saved.slice(0, -1).join(", "), saved.at(-1)]
          .filter(Boolean)
          .join(" and ")}.`;
      },
      dispositions: {
        new: "New",
        reuse: "Reuse",
        keep: "Keep current",
        update: "Update",
        skipped: "Skipped",
        deferred: "Deferred",
        unchanged: "Unchanged",
      },
      reasons: {
        failed: "The import request failed.",
        expected_readable_regular_file:
          "Choose the regular file with this exact name.",
        file_too_large: "The file exceeds the import size limit.",
        malformed_json: "Invalid JSON.",
        unsupported_version: "This source version is unsupported.",
        duplicate_key: "Duplicate key.",
        duplicate_id: "Empty or duplicate source ID.",
        empty_or_duplicate_id: "Empty or duplicate source ID.",
        unknown_client: "Unknown agent program in the import.",
        invalid_account_label:
          "Use an account ID of at most 80 characters without control characters.",
        required_field: "Required field is missing.",
        expected_string: "Expected a string.",
        expected_boolean: "Expected a boolean.",
        expected_number: "Expected a number.",
        expected_safe_integer: "Expected an integer in the safe range.",
        expected_positive_integer: "Expected a positive integer.",
        expected_array: "Expected an array.",
        expected_nonempty_array: "Expected a nonempty array.",
        expected_object: "Expected an object.",
        expected_string_or_null: "Expected a string or null.",
        expected_string_or_false: "Expected a string or false.",
        expected_string_null_or_false: "Expected a string, null or false.",
        expected_string_or_array: "Expected a string or array.",
        expected_path_string_or_object: "Expected a path string or object.",
        source_changed: "The selected files changed. Preview them again.",
        destination_changed: `${appName} settings or folder identities changed. Review a new preview.`,
        rules_not_written:
          "The rules file could not be written. Nothing was saved.",
        preview_expired: "This preview expired. Review it again.",
        choices_required:
          "Complete the required choices and review them again.",
        home_unavailable: "The account home is missing or unavailable.",
        home_taken: "A different agent program uses this folder.",
        home_changed: "The saved home identity changed.",
        duplicate_home: "More than one source account claims this home.",
        removed_account: `${appName} previously removed this account. Resolve it in Accounts or skip it.`,
        fixed_home: "Antigravity supports one account in its fixed home.",
        choose_kind_overage: "Confirm the kind and overage policy.",
        choose_client_default: (program: string | undefined) =>
          `Choose one default account for ${program ?? "the agent program"}.`,
        keep_existing_default: (program: string | undefined) =>
          `The current default account for ${program ?? "the agent program"} is kept.`,
        replacement_required:
          "Choose an independently configured Qwen account.",
        review_deferred_policy: "Review the deferred policy for this account.",
        hold_requires_zero_or_skip:
          "Choose a zero subscription ceiling or skip this held account.",
        invalid_ceiling:
          "Use a whole-number subscription ceiling from 0 to 100.",
        duplicate_project: "Multiple pins match this project.",
        project_unavailable: `Register or repair the project in ${appName}, then preview again.`,
        pin_empty:
          "No usable account in this pin. Skip it or resolve an account.",
        confirm_reduced_pin: "Approve the reduced list or skip this pin.",
        invalid_pick_policy:
          "Check the model selection rules or skip this list.",
        invalid_share: "Use a whole-number project limit from 0 to 100.",
        choose_role_project: "Choose the role’s project.",
        source_project_unavailable: `Register the role’s source project in ${appName}, then review again.`,
        choose_role_account: "Explicitly select the role’s account.",
        choose_role_model: "Choose which model the role starts with.",
        invalid_model: "The model name is not valid.",
        duplicate_role_key: "Multiple roles claim this project key.",
        ambiguous_seat: "Choose PM, lead or a worker key.",
        invalid_role_key: "Use pm, lead or a valid worker slug.",
        confirm_role_key:
          "Confirm the role key. The title must contain 1 to 80 characters.",
        role_client_or_set_conflict:
          "The existing role uses a different agent program or control set.",
        role_session_conflict:
          "The existing role has a different session binding.",
        role_occupied: `The native role is occupied. Resolve it in ${appName} or skip this row.`,
        session_already_pending:
          "A different role already has this pending session.",
        read_path_not_absolute:
          "Role read paths must be absolute or start with the home shorthand.",
      },
    },
    own: {
      title: "Your skills and rules",
      lead: `Choose one folder, and ${appName} copies its skills and rules into every Claude Code and Codex account it created. You confirm once for all of them. ${appName} never changes your folder.`,
      unavailable:
        "Copying your own skills and rules into accounts is not available on Windows yet.",
      dialog: "Folder with your skills and rules",
      choose: "Choose a folder",
      chooseOther: "Choose another folder",
      inUse: (skills: number, rules: number) =>
        `Confirmed: ${skillsAndRules(skills, rules)} from`,
      off: "Switched off. Last folder:",
      folder: {
        same: "The folder has not changed since you confirmed it.",
        changed:
          "The folder now differs from the version you confirmed. That version stays in force for the accounts until you look at the changes and confirm them.",
        gone: "The folder is not there any more. The version you confirmed stays in force for the accounts.",
        unusable:
          "The folder cannot be read now. The version you confirmed stays in force for the accounts.",
      },
      review: "Look at the changes",
      back: "Go back to the version before",
      again: "Switch on again",
      turnOff: "Switch off",
      askBack: (version: Common_OwnSkillsVersion) =>
        `All accounts go back to the version you confirmed on ${ownVersion(version)}. You can return to the present one the same way.`,
      askAgain: (version: Common_OwnSkillsVersion) =>
        `All accounts get the version you confirmed on ${ownVersion(version)}.`,
      askOff: `${appName} removes only what it copied into the accounts. Your folder stays as it is.`,
      waits:
        "An account with open agents gets the change after all of its agents are closed.",
      working: "Working…",
      unread: "Could not read which skills and rules the accounts have.",
      reviewTitle: "What will be copied from the folder",
      changesTitle: "What will change in the accounts",
      moved:
        "The folder changed while you were looking. This is what it holds now.",
      nothing: "There is nothing here that can be copied.",
      noChanges:
        "The skills and rules are the same as in the version you confirmed.",
      copied: (count: number) => `Will be copied (${count})`,
      change: {
        added: (count: number) => `Added (${count})`,
        changed: (count: number) => `Changed (${count})`,
        removed: (count: number) => `Removed (${count})`,
      },
      same: (count: number) => `Without changes (${count})`,
      leftOut: (count: number) => `Not copied (${count})`,
      kinds: {
        skill: (count: number) => `Skills (${count})`,
        rule: (count: number) => `Rules (${count})`,
      },
      only: (client: string) => `only for ${client}`,
      everywhere: {
        all: "It was limited to some files. In the accounts it applies everywhere.",
        codex:
          "It is limited to some files. In Codex it applies everywhere, because Codex has no such limit.",
      },
      dropped: "These settings do not reach the copy:",
      file: { added: "new file", changed: "changed", removed: "removed" },
      inside: "File:",
      setting: "Look at:",
      stays: "Copied instead is the skill in the folder",
      why: {
        credential: "Has a file with the name of a key, a token or a sign-in.",
        hooks: `Holds hooks. ${appName} does not copy hooks.`,
        mcp: `Holds MCP servers. ${appName} does not copy them.`,
        link: `Is a link to another place. ${appName} does not follow links.`,
        no_skill_file: "Has no SKILL.md file.",
        no_description: "SKILL.md has no name or no description at the top.",
        same_name:
          "Another skill has the same name, and an account can hold only one of them.",
        unreadable: "The settings at the top of the file cannot be read.",
        too_large: "Is too large.",
        unsupported: `Asks for something ${appName} does not set up in accounts.`,
        other_client: "Is meant for programs other than Claude Code and Codex.",
        other: "Is neither a skill nor a rule.",
      },
      never:
        "Hooks and MCP servers are never copied, and neither are keys, tokens and sign-in files.",
      checked: `${appName} knows such files by their names. It does not find a key pasted into ordinary text, so look through your files yourself.`,
      goesTo: (accounts: readonly string[]) =>
        `The copy goes to every account ${appName} created: ${accounts.join(", ")}. Accounts you create later get it too.`,
      noAccounts: `There is no Claude Code or Codex account ${appName} created yet. Each one you create gets the copy.`,
      adopted: "Accounts you added from your own folders stay as they are.",
      download: `The first copy downloads two programs ${appName} needs for it, Node and Rulesync, from their official sites.`,
      copy: "Copy to all accounts",
      apply: "Apply to all accounts",
      accounts: "Your skills and rules in the accounts",
      state: {
        current: "Has the confirmed version",
        applying: "The change is being written",
        waiting: "Waits until all of these agents are closed:",
        paused: `The copied files were changed in the account's folder. ${appName} writes nothing there until you decide.`,
      },
      outside: (client: string) =>
        `Waits: ${client} runs with this account outside ${appName}. Close it there.`,
      unnamed: "An agent without a name",
      removeFirst: `${appName} does not open this and cannot replace it. Remove it yourself:`,
      restore: `Put ${appName}'s copy back`,
      askRestore: (label: string) =>
        `Put ${appName}'s copy back into the account “${label}”? Everything that was changed in these files and folders will be lost: ${appName} does not save it.`,
      askRestoreAgain:
        "The files changed again, so the copy was not put back. This is what is changed now.",
      restoreBusy:
        "The copy was not put back. Close all agents of this account and try again.",
      failed: (reason: string | null): string =>
        reason === "rulesync"
          ? "The copy could not be prepared. If Node and Rulesync were being downloaded, check the connection."
          : "The copy could not be written into the account's folder.",
      retry: "Try again",
      refusedFolder: "The folder",
      refusedWhy: "cannot be chosen:",
      refused: {
        gone: "it is not there.",
        unreadable: "it cannot be read.",
        client_home: `an agent program or ${appName} works in it. Choose a folder of your own.`,
        nothing_there:
          "it has no skills and no rules to copy. They are looked for in the folders skills and rules inside it.",
        other_folders:
          "its Rulesync settings read other folders as well. Choose the folder that holds the skills and rules themselves.",
      },
      copyFailed: `${appName} could not read or write its copy of your skills and rules.`,
      noPrevious: "There is no earlier version to go back to.",
    },
    generator: {
      title: "Who updates this folder?",
      signs: {
        source: (folder: string, program: string | undefined) =>
          `Rulesync is set up to update ${program ?? "agent program"} files. Settings folder: ${folder}`,
        fence: (file: string) =>
          `${file} has a line that Rulesync leaves in its files`,
        hooksLock: (file: string) =>
          `Rulesync keeps a file of its own next to ${file}`,
        homeLink: (folder: string) =>
          `Some files here are links into another account's folder: ${folder}`,
        outsideLink: "Some files here are links to files outside this folder",
      },
      question: "Choose who updates the rules and skills",
      keep: "Keep my setup",
      layer: `Add the ${appName} layer`,
      handover: `Hand selected files to ${appName}`,
      afterRegister:
        "Your current setup stays in charge. Open the account details to change how rules and skills are updated.",
      keepNote: `Your current tool keeps updating this folder. ${appName} leaves its files alone.`,
      source: "Rulesync source",
      otherFolder: "Folder that contains your Rulesync configuration",
      findSource: "Find source",
      layerNote: `Your Rulesync will continue updating the program folders. On its next run, Rulesync reads ${appName}’s skills and rules. Your files take precedence when names match.`,
      layerAssumes: (file: string, folder: string) =>
        `This applies when your Rulesync uses ${file} and starts in ${folder}.`,
      manual: `Build the ${appName} layer, then add the inputRoots setting to the configuration your Rulesync uses.`,
      blockers: {
        roots:
          "The configuration needs an explicit list of absolute input paths.",
        another_config:
          "This folder has more than one possible base configuration.",
        local_file: "A local configuration file already exists.",
        global: "A configuration file sets global mode.",
        version: `${appName} could not verify that your Rulesync supports this setting.`,
        layer_named: `The configuration already names the ${appName} layer.`,
      },
      layerState: {
        written:
          "Layer added. It reaches your folders on your next Rulesync run.",
        shown:
          "Layer built. Add the setting above before your next Rulesync run.",
        other_source: "Turn off the layer for the other configuration first.",
        remove_line:
          "Layer emptied. Remove its inputRoots entry from the file below.",
        off: "Layer turned off.",
        checked: "Layer check complete.",
      },
      checkLayer: "Check program folders",
      layerNodeDownloadFailed: `${appName} couldn’t check the program folders because it couldn’t download Node.`,
      itemState: {
        present: "Present",
        owner: "Your item takes precedence",
        changed: "Different content",
        missing: "Waiting for your Rulesync to run",
        unverified: "Could not verify",
        next_run: "Removed on your next Rulesync run",
        remnant: (program: string | undefined) =>
          `May remain in the ${program ?? "agent program"} folder`,
      },
      remnants:
        "If you turn the layer off, files it already generated may stay until your Rulesync removes them or you delete them.",
      prepare: "Build layer and show setting",
      disable: "Turn off layer",
      handoverNote: `Choose the files or entries ${appName} should update. ${appName} reads your Rulesync source where it is.`,
      preview: "Review files",
      noTargets: "There are no matching files to hand over.",
      scope: {
        adopted_home: (program: string | undefined) =>
          `In this ${program ?? "agent program"} folder`,
        plain_home_sidecar: (program: string | undefined) =>
          `${program ?? "Agent program"} settings outside this folder`,
        user_shared: "Shared agent program settings in your home folder",
      },
      kind: { file: "File", dir: "Skill folder", key: "Settings entry" },
      bytes: (size: number) => `${size} bytes`,
      blocked: "Leave with the current writer",
      same: `${appName} produces the same content`,
      differs: `${appName} produces different content`,
      leftOut: "Items left with your Rulesync",
      stopFirst: `Before confirming, stop your Rulesync and any scheduled runs from updating the selected entries. ${appName} cannot stop them for you.`,
      confirm: `Only ${appName} will update the selected entries`,
      saved: {
        written: `Handover saved. ${appName} has written the selected files and entries.`,
        unwritten: "Handover saved, but the files are not written yet.",
        unnamed: "Handover saved.",
      },
      /** What an account's row says until the files handed over are written. */
      state: {
        waiting: (client: string) =>
          `The skills and rules are not written yet: ${client} is running with this account. Close it, and ${appName} will write them by itself.`,
        failed: {
          rulesync: `${appName} could not prepare the skills and rules for this folder. If Node and Rulesync were being downloaded, check the connection.`,
          io: `${appName} could not write the skills and rules into this folder. Check that it can be written to and that the disk has room.`,
          link: `${appName} did not write the skills and rules: a link stands in place of a file or folder, and ${appName} does not write through links. Remove it and try again.`,
          source_changed: `Your Rulesync source changed after you reviewed the files, so ${appName} wrote nothing into this folder. Review the files again and hand them over.`,
          other: `${appName} did not write the skills and rules into this folder.`,
        },
        reviewAgain: "Review files again",
        changed: `The files that ${appName} updates were changed by something else. ${appName} has stopped writing there so as not to erase those changes.`,
      },
      working: "Reading the setup…",
      changed: "The setup changed. Review the files again before confirming.",
      failed: `${appName} could not prepare this change.`,
    },
    /** ADE-730: Qwen Code and OpenCode subscriptions, whose use is never measured. */
    unasked: {
      share: `A project limit is set for this account, and ${appName} cannot find out its limits. Remove it in the project's Settings or choose another account.`,
      ceiling: `A ceiling is set for this account, and ${appName} cannot find out its limits. Remove the ceiling in the account's settings or choose another account.`,
    },
    unmeasured: {
      note: (client: string) =>
        `${appName} cannot measure how much of a ${client} subscription is used, so there is no ceiling here.`,
      pause: "Pause: start no new sessions.",
      pauseNote: `${appName} will not stop a running agent.`,
      standing: (percent: number) =>
        `A ${percentOf(percent)} ceiling is set. It cannot be checked, so no new sessions start.`,
      remove: "Remove ceiling",
      lifted: "Ceiling removed. Start again.",
      refused: (percent: number, client: string) =>
        `This account has a ${percentOf(percent)} ceiling and ${appName} cannot measure ${client} use, so no new sessions start on it.`,
      reason: (client: string) =>
        `it has a ceiling, and ${appName} cannot measure ${client} use`,
      ceiling: (percent: number) =>
        `Ceiling ${percentOf(percent)}: use cannot be measured, no new sessions start`,
      startReason: "it has a ceiling that cannot be checked",
      notSet: "No ceiling can be set here, only a pause.",
      leftOut: (names: string) =>
        `The limit leaves out ${names}. ${appName} cannot measure Qwen Code or OpenCode use, and never picks these accounts by itself.`,
      row: `The project limit does not count this account. ${appName} never picks it by itself.`,
      notCounted: "not counted",
      maximum: (client: string) =>
        `The maximum is not checked on this account: ${client} use cannot be measured.`,
      zero: (clients: readonly string[]) =>
        `A ${percentOf(0)} limit does not stop a running ${[clients.slice(0, -1).join(", "), ...clients.slice(-1)].filter(Boolean).join(" or ")} agent. Stop it yourself.`,
    },
    ceiling: {
      title: "Subscription ceiling",
      percent: "Subscription ceiling (%)",
      none: "No ceiling",
      hint: "Leave empty for no ceiling.",
      note: `When the subscription's use of any of its limits reaches the ceiling, ${appName} starts no new sessions on it and stops running ones at the end of their turn. Raise or clear the ceiling to lift it.`,
    },
    /** ADE-75: the gates' state (accounts.md 4.4). */
    gate: {
      ceilingReached: (limit: number, reset: string | null) =>
        reset
          ? `${percentOf(limit)} ceiling reached, resets ${at(reset)}`
          : `${percentOf(limit)} ceiling reached`,
      ceilingUnknown: (limit: number) =>
        `${percentOf(limit)} ceiling: use unknown, no new sessions start`,
      ceilingUsed: (limit: number, used: number) =>
        `${percentOf(limit)} ceiling, ${quota.used(used)}`,
      ceilingUnread: (limit: number) =>
        `${percentOf(limit)} ceiling, use unknown`,
      shareReached: (limit: number, reset: string | null) =>
        reset
          ? `Project limit ${percentOf(limit)} used up, resets ${at(reset)}`
          : `Project limit ${percentOf(limit)} used up`,
      shareUnknown: (limit: number) =>
        `Project limit ${percentOf(limit)}: use unknown, no new sessions start`,
      overflowExceeded: (limit: number, reset: string | null) =>
        reset
          ? `${percentOf(limit)} overflow maximum exceeded, resets ${at(reset)}`
          : `${percentOf(limit)} overflow maximum exceeded`,
      vendorLimitReached: (reset: string | null) =>
        reset
          ? `Subscription limit reached, resets ${at(reset)}`
          : "Subscription limit reached",
      /** ADE-1143: adehq holds work of its own below the vendor's stop. */
      startBoundReached: (used: number, reset: string | null) =>
        reset
          ? `Limit almost used up: ${percentOf(used)}, resets ${at(reset)}`
          : `Limit almost used up: ${percentOf(used)}`,
      /** ADE-1024: nothing starts the agent, and the limit is over: read, or only by its time. */
      limitHasReset: "The limit has reset. Start the agent yourself.",
      resetTimePassed:
        "The limit's reset time has passed. Start the agent yourself.",
      startAfterReset:
        "adehq will not go on by itself: start the agent after the reset.",
      startWhenLimitFree:
        "adehq will not go on by itself: start the agent when the limit is free.",
      /** ADE-710: the stop waits for a command that the agent left running. */
      waitsForCommand: (until: string) =>
        `The agent is waiting for its background command; ${appName} will stop it by ${moment(until)}.`,
      used: (
        percent: number,
        limit: number | null,
        period: string | null = null,
      ) => projectUsed(percent, limit, period, false),
      unknown: "use unknown",
    },
    project: {
      title: "Project accounts",
      order: `When you start from a project, ${appName} uses the first account listed for each program.`,
      autoMove: "Automatically move sessions",
      autoMoveNote: `At a verified limit, ${appName} moves the session to another subscription among the project's accounts at no extra cost.`,
      share: "Project limit",
      shareChanged: (share: string) => `Project limit: ${share}.`,
      preferred: "Preferred accounts",
      sharePercent: "Project limit (%)",
      shareHint: "Leave empty for no limit.",
      accountingNote:
        "When the project's use of an account reaches this limit, the project starts no new sessions on it and its running ones stop at the end of their turn. Other projects keep running.",
      shares: "Current project use",
      sharesNote: `A project's use includes use of the account outside ${appName}, divided between projects in proportion to their use in ${appName}.`,
      allLimits: "No limit",
      empty: "No preferred accounts.",
      loading: "Loading project accounts…",
      updating: "Updating the settings; they cannot be changed yet.",
      retry: "Try again",
      choose: "Choose an account",
      add: "Add account",
      up: "Move up",
      down: "Move down",
      remove: "Remove",
      upAccount: (name: string) => `Move ${name} up`,
      downAccount: (name: string) => `Move ${name} down`,
      removeAccount: (name: string) => `Remove ${name} from project`,
      cap: "Budget",
      amount: "Amount",
      amountProblem: {
        format: (example: string) =>
          `Type the amount in digits, for example ${example}.`,
        zero: "The amount must be more than zero.",
        digits: (currency: string, digits: number) =>
          digits === 0
            ? `Type a whole amount for ${currency}, without a fraction.`
            : `Type at most ${digits} digits after the decimal point for ${currency}.`,
        large: (largest: string) =>
          `The amount is too large. Type at most ${largest}.`,
      },
      currency: "Currency code",
      period: "Period",
      periods: { day: "per day", week: "per week", month: "per month" },
      capSummary: (amount: string, currency: string, period: string) =>
        `budget\u00a0${amount}\u00a0${currency} ${period}`,
      capNote: `${appName} only saves budgets for now. Spend control comes later.`,
      changed:
        "Project accounts changed elsewhere. Cancel and reopen editing to load the latest settings.",
      save: "Save project accounts",
    },
    title: "Agent accounts",
    lead: "Each account’s folder holds its settings, history and sign-in. For each program, a new adehq tab uses the project’s account or the default account. If there is no account, its folder is unavailable, or its sign-in is missing or expired, the tab opens without that account. The program uses the folder from your environment, just as it would in a regular terminal.",
    detect: "Look again",
    detecting: "Looking for agent programs and their folders…",
    looking: "Looking…",
    detectFailed: "Could not check the agent programs and their folders.",
    openCode2Description:
      "Current OpenCode. Choose it for new setups and OpenCode 2 plugins.",
    openCode2Off:
      "Image and video generation, OpenCode automations and publishing files to OpenCode Console are off in adehq.",
    openCode2Search:
      "At its first web search OpenCode asks in its own tab: allow searching, choose a service, or switch it off. With no answer in a minute, that search is cancelled. The words of an allowed search go to an outside service: OpenCode picks it unless you choose one.",
    openCode2Pending: "Account setup is pending qualification.",
    openCodeNeedsAccount: "Add an OpenCode account first: Settings → Accounts.",
    openCode2SignIn:
      "One step is left, the sign-in: a terminal opens, and you choose a model provider there and sign in. A model on this computer needs no sign-in.",
    openCode2KeySignIn:
      "One step is left, the sign-in: a terminal opens, and you choose the model provider there and enter the key.",
    openCode2FinishSignIn:
      "Choose a provider in the terminal, then sign in in your browser or type its key. The terminal ends by itself.",
    clients: {
      open_code2: "OpenCode 2",
      claude_code: "Claude Code",
      codex: "Codex",
      qwen_code: "Qwen Code",
      antigravity: "Antigravity",
    },
    installed: (version: string | null) =>
      version ? `Installed, version ${version}` : "Installed",
    notInstalled: "Not installed",
    install: "How to install",
    none: "No accounts yet.",
    noDefault: (program: string | undefined) =>
      `There is no default account. If the project has no account selected, new tabs open without an account for ${program ?? "the agent program"}. Make one of the accounts the default.`,
    isDefault: "Default",
    facts: {
      home: "Folder",
      signIn: "Sign-in",
      billing: "Billing",
      projection: "Skills and rules",
      quota: "Quota",
      history: "Session history",
    },
    /** S10-j: what Qwen Code's accounts show (accounts.md 1.8, 4.5, 5.5). */
    qwen: {
      quotaUsed:
        "The subscription's quota is used up: Qwen Code reported it. adehq cannot see when it renews. The note goes away after the next successful request on this account.",
      quotaFact: (reported: string) =>
        `The subscription's quota is used up: Qwen Code reported it ${moment(reported)}. adehq cannot see when it renews. The note goes away after the next successful request on this account.`,
      historyOwn:
        "in the account's own folder; moving a session out of such a folder is not supported",
      historyShared: "in adehq's shared Qwen Code folder",
      finishSignIn:
        "In the terminal type /auth and choose Qwen OAuth, finish signing in in your browser, then leave Qwen Code with /quit: adehq then checks the folder.",
    },
    location: {
      client_default: (program: string | undefined) =>
        `the standard ${program ?? "agent program"} folder`,
      ade: "a folder adehq created",
      elsewhere: "your own folder",
    },
    homeState: {
      missing:
        "The folder is not on disk: new tabs open without this account. Put the folder back or remove this entry.",
      not_a_directory:
        "This path is now a file, not a folder: new tabs open without this account. Put the folder back or remove this entry.",
      changed:
        "Another folder is now at this path: this happens after a move to a new disk or a restore from a copy. No agent starts on this account and no limits are read until you confirm that it is the same account.",
    },
    /** In the chip's place, so no green sign-in stands beside such a folder. */
    homeChip: {
      missing: "No folder",
      not_a_directory: "A file, not a folder",
      changed: "Folder replaced",
    },
    sameAccount: "This is the same account",
    anotherAccount:
      "If it is another account, remove this entry and add the folder again.",
    anotherPerson: (there: string, own: string) =>
      `${there} is signed in to this folder now, but the account was recorded for ${own}.`,
    checkingFolder: "Checking the sign-in in this folder",
    signIn: {
      signed_in: "Signed in",
      signed_out: "Signed out",
      expired: "Sign-in expired",
      configured: "Sign-in set up",
      unknown: "Sign-in not checked",
    },
    kind: {
      subscription: "Subscription",
      api_key: "API key, pay per use",
      prepaid: "Prepaid, credit bought ahead",
    },
    overage: {
      none: "spends nothing beyond the subscription",
      possible: "may spend beyond the subscription",
      unknown: "spending beyond the subscription not checked",
    },
    projection: {
      ade: "written by adehq",
      external: "written by another program",
      none: "kept by you, adehq writes nothing there",
    },
    makeDefault: "Make default",
    makeDefaultLabel: (label: string) => `Make default: ${label}`,
    paidDefault: (label: string) =>
      `The default is now “${label}”, and it is paid.`,
    edit: "Edit",
    editLabel: (label: string) => `Edit: ${label}`,
    remove: "Remove from adehq",
    removeLabel: (label: string) => `Remove from adehq: ${label}`,
    more: (label: string) => `Actions: ${label}`,
    details: (label: string) => `Details: ${label}`,
    addMenu: (client: string) => `Add ${withArticle(client)} account`,
    confirmRemove: (label: string, path: string) =>
      `Remove “${label}” from adehq? The folder ${path}, its history and its sign-in stay. You can add the account again.`,
    confirmRemoveButton: "Yes, remove",
    removeImpact: {
      single: (project: string) => `Agents of ${project} will have no account.`,
      multiple: "These projects will have no account for their agents:",
      more: (count: number) => `and ${numbers.format(count)} more`,
      checking: "Checking which projects use this account…",
      incomplete: "Could not check all projects that use this account.",
    },
    cancel: "Cancel",
    removing: "Removing the account",
    settingDefault: "Changing the default account",
    signInButton: "Sign in",
    /** ADE-664: under an account in the wizard. */
    signInLeft: "One step left: sign in.",
    checkSignIn: "Check sign-in",
    /** ADE-749: the check came back with the time of the one before. */
    noNewAnswer: (client: string) =>
      `${client} has not given a new answer yet. Check again in a minute.`,
    /** ADE-967: nobody was asked who is signed in, because of this settings file. */
    settingsInTheWay: {
      unreadable: (path: string) =>
        `Not checked: adehq cannot read the settings file ${path}. Mend or remove it and check again.`,
      names_key: (path: string) =>
        `The settings file ${path} sets an API key, and that key pays for the work on this account. To have the subscription pay, remove the key and check the sign-in again.`,
      names_key_command: (path: string) =>
        `The settings file ${path} names a command that gives an API key, and that key pays for the work on this account. To have the subscription pay, remove the command and check the sign-in again.`,
    },
    checkClientMissing: (client: string) =>
      `${client} was not found on this computer.`,
    openingSignIn: "Opening the sign-in terminal",
    checkingSignIn: "Checking sign-in",
    signInOnHost: "Sign-in runs on the computer where adehq is running.",
    signInTerminal: (label: string) => `Sign-in terminal: ${label}`,
    signInResult: {
      confirmed: "Signed in. You can start agents.",
      incomplete: "Sign-in incomplete",
      previous: "Sign-in incomplete. The previous sign-in is still active.",
      active: "Sign-in incomplete. This account has an active sign-in.",
      retry: "Sign in again",
    },
    finishSignIn: "Finish signing in in your browser.",
    found: {
      title: "Folders found",
      offer: (count: number) =>
        count === 1
          ? "1 folder found. Add it?"
          : `${count} folders found. Add them?`,
      client_default: (program: string | undefined) =>
        `the standard ${program ?? "agent program"} folder`,
      environment: (variable: string) => `from ${variable}`,
      scan: "found by searching your folders",
      generator: (name: string) => `${name} seems to write here`,
      check: "Check sign-in",
      checkLabel: (path: string) => `Check the sign-in in the folder ${path}`,
      checking: "Checking which account is signed in in this folder…",
      checkFailed: (program: string | undefined) =>
        `Could not verify sign-in: no response from ${program ?? "the agent program"}`,
      notChecked: "Sign-in not checked",
      asking: "Checking…",
      noAnswer: "No answer",
      toggle: (count: number) => `Found: ${count}`,
      about: "About found and new folders",
      codexWritesAll:
        "“Check sign-in” starts Codex in the folder: it writes its own state files there (state databases and logs).",
      shared:
        "If another program uses a folder too, its settings and hooks stay in it. adehq adds its own at every launch.",
      newLast:
        "A new folder starts without a sign-in, so you would sign in again. Add a found folder first.",
      partial:
        "The search stopped at its time limit, so some folders may be missing. Press “Look again”.",
      add: "Add",
      addLabel: (path: string) => `Add the folder ${path}`,
    },
    generators: { rulesync: "Rulesync", unknown: "another program" },
    addHome: "Add a folder",
    /** ADE-664: under it in the wizard. */
    addHomeHint: (program: string | undefined) =>
      program
        ? `If ${program} is already set up in another folder.`
        : "If the agent program is already set up in another folder.",
    newAccount: "New account",
    form: {
      registerTitle: (client: string) => `Add ${withArticle(client)} folder`,
      createTitle: (client: string) => `New ${client} account`,
      editTitle: (label: string) => `Edit “${label}”`,
      path: (program: string | undefined) =>
        `Absolute path to the ${program ?? "agent program"} folder`,
      label: "Name",
      labelHint: "What the account is called in adehq, up to 80 characters.",
      labelOptional: (example: string) => `Empty: “${example}”.`,
      kind: "How it is paid",
      overage: "Can this account spend money past its subscription",
      overageChoice: {
        unknown: "Not checked",
        none: "Checked: no usage credits or balance beyond the subscription, automatic reload and overage are off",
        possible: "May spend beyond the subscription",
      },
      overageNote:
        "Check this in the account's settings with the vendor. adehq moves sessions only to accounts answered “Checked”.",
      keyNote:
        "adehq keeps no keys. After adding, set the key up in the account's folder with the vendor's steps, shown on the account's card.",
      openCodeKeyNote:
        "adehq keeps no keys. After adding, press Sign in and type the key in the terminal: OpenCode itself keeps it.",
      /** A folder whose client says that it is signed in with a key. */
      keySetNote:
        "adehq keeps no keys. The key is already set up in this folder.",
      pickTitle: (program: string | undefined) =>
        `${program ?? "Program"} folder`,
      alreadySignedIn:
        "A sign-in is already there in this folder: there is no need to sign in again.",
      createNote: (program: string | undefined) =>
        program
          ? `adehq creates an empty folder for the account in its data folder. ${program} writes its settings there on the first launch and sign-in.`
          : "adehq creates an empty folder for the account in its data folder. The program writes its settings there on the first launch and sign-in.",
      projection: "Who writes skills and rules into this folder",
      projectionChoice: {
        none: "You do; adehq writes nothing there",
        external:
          "Another program, such as Rulesync; adehq writes nothing there",
        ade: "adehq",
      },
      soleWriter:
        "adehq will be the only program that writes skills and rules into this folder. If another program writes there too, each will overwrite the other's changes.",
      hints: "What adehq found in the folder:",
      noHints: "adehq found no trace of another program.",
      notChecked:
        "adehq has not checked this folder for traces of other programs.",
      hintsNote:
        "These are hints only: they prove neither that another program writes there nor that none does.",
      confirmSoleWriter:
        "Neither Rulesync nor any other program writes into this folder any more",
      makeDefault: "Make this the default account",
      register: "Add",
      create: "Create",
      save: "Save",
      registering: "Adding the account",
      creating: "Creating the account",
      saving: "Saving the account",
      restored: (label: string, billing: string, projection: string) =>
        `The account “${label}” is back in the list. Billing: ${billing}. Skills and rules: ${projection}.`,
    },
    claude: {
      subscription:
        "Sign in to this folder with your Claude subscription (claude.ai) account.",
      console:
        "Do not choose the Console sign-in. Its recommended keyless option stores an Anthropic profile outside the account's folder, so adehq cannot keep two such accounts apart. It also signs out every claude.ai account on this computer, so another account can lose its sign-in.",
      ownConsole:
        "A Console account you set up outside adehq yourself can be added with “API key” billing.",
    },
    steps: {
      signIn: "How to sign in",
      key: "How to set up the key",
      run: "Run in a terminal:",
      runOnHost: "Run in a terminal on the computer where adehq runs:",
      qwenAuth: "In Qwen Code, run /auth and choose how to sign in.",
      qwenKey: "In Qwen Code, run /auth and choose an API key.",
      claudeKey:
        "Set up the Claude Console key with Anthropic's instructions, in your environment or in this folder's settings.",
      antigravityKey:
        'Put "modelProvider": "gemini" in this folder\'s settings.json and set the key in the GEMINI_API_KEY variable of your own environment.',
      antigravitySwitch:
        "To change the account, run /logout in agy and sign in again.",
      vendor: "Vendor instructions",
    },
    antigravity: {
      proof: antigravityProof,
      fixed:
        "Antigravity has one folder per system user, ~/.gemini/antigravity-cli, and adehq cannot create another one for it.",
      install: "Install the Antigravity CLI with Google's instructions.",
      signIn: "Run agy in a terminal and sign in in the browser.",
      add: "Press “Look again” and add the folder found.",
      single:
        "Antigravity can have only one account. To change it, run /logout in agy and sign in again.",
    },
    installClient: {
      button: "Install",
      offerTitle: (client: string) => `Install ${client}`,
      fetch: (host: string) =>
        `adehq will download the installer from ${host} and run it unchanged as you, without administrator rights.`,
      command: "Command",
      otherHosts: (hosts: string) =>
        `The installer itself may fetch files from ${hosts} too.`,
      files: "Files go to",
      profile: {
        none: "The installer does not change your shell profile.",
        shell_profile:
          "The installer adds a line to your shell profile. adehq does not touch it.",
        user_path:
          "The installer adds its folder to your user PATH. adehq does not touch it.",
      },
      profileFiles: (files: string) =>
        `The installer adds a PATH line to ${files}. adehq does not touch these files.`,
      notes: {
        alibaba_bucket:
          "The files may come from an Alibaba Cloud bucket in Hangzhou: it is the vendor's own address.",
        windows_sandbox_admin:
          "Codex's Windows sandbox setup needs an administrator. You do it yourself; adehq never runs it.",
        needs_secret_service:
          "Signing in to Antigravity needs the system's secret service to be running and unlocked.",
        clears_quarantine:
          "The installer itself removes the macOS quarantine mark from its program. adehq does not.",
      },
      noSignIn:
        "adehq does not sign in: you add the account separately, after the install.",
      confirm: "Install",
      cancel: "Cancel",
      state: {
        downloading: "Downloading the installer…",
        running: "The installer is running…",
        detecting: (program: string | undefined) =>
          program
            ? `Checking whether ${program} is installed…`
            : "Checking whether the agent program is installed…",
        succeeded: "The install is done",
        failed: "The install failed",
      },
      output: "Installer output",
      outputCut: "Only the end of the output is shown.",
      noOutput: "The installer has printed nothing yet.",
      done: (program: string, version: string | null) =>
        version
          ? `Installed: ${program}, version ${version}`
          : `Installed: ${program}`,
      doneNote: (program: string | undefined) =>
        `adehq launches ${program ?? "the agent program"} by its full path. To run it in a regular terminal, open a new terminal. The installer may have changed your shell profile.`,
      failed: {
        download_failed: (detail: string | null) =>
          detail
            ? `The installer could not be downloaded (${detail}).`
            : "The installer could not be downloaded.",
        spawn_failed: (detail: string | null) =>
          detail
            ? `The installer could not be started (${detail}).`
            : "The installer could not be started.",
        exit_nonzero: (code: number | null) =>
          code === null
            ? "The installer ended with an error."
            : `The installer ended with code ${code}.`,
        timed_out: "The installer ran longer than 10 minutes and was stopped.",
        not_found_after: (program: string | undefined) =>
          `The installer finished, but adehq could not find ${program ?? "the agent program"}. The installer’s output is below.`,
      },
      /** The core's own words for what failed, by the phrase it sends. */
      details: {
        "timed out": "timed out",
        "could not connect": "could not connect",
        "refused a redirect":
          "a redirect away from the vendor's address, or too many redirects",
        "a host that is not the vendor's": "the address is not the vendor's",
        "the request failed": "the request failed",
        "no web client": "no web client",
        "the script is larger than 2 MiB": "the script is larger than 2 MiB",
        "an empty answer": "an empty answer",
        "the script could not be saved": "the script could not be saved",
        "the environment could not be read":
          "the environment could not be read",
        "the shell was not found": "the shell was not found",
        "the installer could not be started": "the process did not start",
      } as Partial<Record<string, string>>,
      close: "Close",
      steps: (program: string | undefined) =>
        `Installing ${program ?? "the agent program"}`,
    },
    errors: {
      already_exists: "This folder is already added as an account",
      home_taken:
        "An account for a different agent program already uses this folder",
      home_not_a_directory: "This path is a file, not a folder",
      single_account_client: "Antigravity can have only one account",
      projection_needs_confirm:
        "Confirm that no other program writes into this folder",
      home_fixed:
        "Antigravity works only with its standard folder ~/.gemini/antigravity-cli",
      in_use: "Running terminals use this account. End them and try again.",
      install_running: (program: string | undefined) =>
        `${program ?? "The agent program"} is already being installed`,
      install_elevated:
        "adehq runs with administrator rights, so it will not run an installer. Start adehq as your own user.",
      client_installed: (program: string | undefined) =>
        program
          ? `${program} is already installed`
          : "The agent program is already installed",
      profile_retired:
        "Another account entry already holds this folder. Remove the extra entry.",
    },
    start: {
      title: "Accounts for a start",
      missing: (client: string) => `No ${client} account`,
      add: "Add",
      account: (client: string, label: string, by: string) =>
        `${client}: “${label}”, ${by}`,
      none: (client: string) =>
        `There is no account for ${client}. It will use the folder from your environment.`,
      notInstalled: (client: string, button: string) =>
        `${client} is not installed. “${button}” cannot start it.`,
      unusable: (client: string, label: string, reason: string) =>
        `The tab will open without the “${label}” account for ${client}. Reason: ${reason}. The program will use the folder from your environment.`,
      hint: {
        account: (label: string, by: string) => `“${label}”, ${by}`,
        none: "No account. The program will use the folder from your environment.",
        notInstalled: "Not installed.",
        unusable: (label: string, reason: string) =>
          `The tab will open without the “${label}” account. Reason: ${reason}. The program will use the folder from your environment.`,
        failed: "Could not find out the account.",
      },
      resolvedBy: {
        explicit: "chosen for this start",
        role: "the role's account",
        project: "the project's account",
        client_default: "default",
      },
      reasons: {
        home_missing: "its folder is missing",
        home_changed: "its folder was replaced",
        own_home: "it is your own OpenCode folder",
        signed_out: "it is signed out",
        expired: "its sign-in expired",
        client_not_installed: "the program is not installed",
      } as Partial<Record<string, string>>,
      unknownAccount: "a removed account",
      failed: (client: string) => `${client}: could not find out the account`,
    },
    tab: (entries: string) => `Tab accounts: ${entries}`,
    tabEntry: (client: string, label: string) => `${client} “${label}”`,
    /** The tab row's control and its list (ADE-73 review B2). */
    tabToggle: "Accounts",
    tabTitle: "Tab accounts",
    tabNone: (client: string) =>
      `This tab opened without a ${client} account. The program is using the folder from your environment.`,
    tabSkipped: (client: string, label: string, reason: string) =>
      `${client}: no account. “${label}” is skipped, ${reason}`,
    tabLater: (client: string, label: string) =>
      `${client}: no account. A new tab gets “${label}”`,
  },
  catalogue: {
    title: "Skills and MCP",
    intro:
      "One set of skills, rules and MCP servers for the agents of every project. Your Rulesync and Basic Memory stay in charge; adehq adds its own.",
    demo: "Demo data: choices last until a reload and write nothing.",
    /** Onboarding recommendations: each adds a few catalogue items. */
    bundles: {
      dev: "Development",
      design: "Design and Figma",
      games: "Games",
      reports: "Reports and language",
    } as Record<string, string>,
    found: {
      title: "Found on this computer",
      rulesync: (version: string | null) =>
        version ? `Rulesync ${version}` : "Rulesync, version unknown",
      rulesyncText: (source: string, homes: string) =>
        `Source ${source}, writes ${homes}.`,
      noRulesync: "No Rulesync found",
      noRulesyncText:
        "adehq writes its skills and rules only into the account folders it created.",
      memory: (version: string | null) =>
        version ? `Basic Memory ${version}` : "Basic Memory, version unknown",
      memoryText: (dir: string, projects: number) =>
        `Settings in ${dir}, projects: ${String(projects)}.`,
      unverified:
        "Only version 1.1.0 is verified, so memory runs on the bundled copy. adehq neither updates nor changes yours.",
      noMemory: "No Basic Memory found",
      noMemoryText: "Memory runs on adehq's bundled copy.",
      ownServer: (name: string, homes: string) =>
        `Your ${name} server in ${homes}`,
      ownServerText:
        "Stays as it is: adehq neither turns it off nor changes it. Agents see both it and adehq's memory.",
      layerShort: {
        off: "layer off",
        shown: "line waiting for you",
        written: "layer on",
      },
      memoryShort: {
        owner: "memory in it",
        bundled: "memory in the bundled copy",
      },
      noMemoryShort: "memory in the bundled copy",
    },
    setup: {
      title: "First setup",
      intro:
        "Your Rulesync and Basic Memory stay in charge. adehq installs nothing until you answer.",
      layerTitle: "adehq's skills and rules",
      layer: {
        layer: {
          title: "As a layer in your Rulesync",
          text: "Your Rulesync writes adehq's skills into your folders at its next run. Your skill of the same name wins.",
        },
        keep: {
          title: "Leave my Rulesync alone",
          text: "adehq's skills go only into the account folders adehq created.",
        },
      },
      memoryTitle: "Project memory",
      modes: { owner: "Your Basic Memory", bundled: "Bundled copy" },
      memory: {
        owner: {
          title: "In your Basic Memory",
          text: "One memory project per adehq project. Before the first one, adehq shows the command, the folder and what Basic Memory writes.",
        },
        bundled: {
          title: "In adehq's bundled copy",
          text: "Its own Basic Memory 1.1.0; your settings and notes stay unchanged.",
        },
      },
      closed: "Not available for this version.",
      next: "Next",
      progress: (current: number, total: number) =>
        `Question ${String(current)} of ${String(total)}`,
      questions: {
        work: {
          title: "What do you work on?",
          hint: "Tick what fits. adehq turns on the skills and servers for it.",
          options: {
            dev: "Development",
            design: "Design",
            games: "Games",
          },
        },
        memory: {
          title: "Turn memory on in new projects?",
          hint: "Shared memory for all agents in the project, whichever program they use. Each project can choose its own settings later.",
          options: { on: "Turn on" },
        },
      } as Record<
        string,
        { title: string; hint: string; options: Record<string, string> }
      >,
      bundle: (name: string, count: number) => `${name} (${String(count)})`,
      adds: (names: string) => `Adds: ${names}`,
      memoryAdds: "memory in new projects",
      add: "Add",
      skip: "Skip",
      back: "Back",
      done: "Done",
      finished:
        "Done. The catalogue is below; you can change anything at any time.",
      again: "Run the first setup again",
    },
    items: {
      skills: "Skills",
      rules: "Rules",
      summary: (on: number, total: number, own: number) =>
        `${String(on)} of ${String(total)} on${own > 0 ? ` · ${String(own)} yours` : ""}`,
      file: "File",
      shadowed: "You have your own of this name; yours runs.",
      own: (count: number) => `From your Rulesync: ${String(count)}`,
      ownMark: "from your Rulesync",
      ownText: "Your file decides them, not these switches.",
    },
    servers: {
      title: "Memory and MCP servers",
      summary: (memory: boolean, on: number, total: number) =>
        `Memory in new projects ${memory ? "on" : "off"} · ${String(on)} of ${String(total)} servers on`,
      memory: "Memory in new projects",
      memoryHint: "Each project can decide for itself.",
      place: (name: string) => `Where ${name} goes`,
      places: { projects: "Per project", everywhere: "Everywhere" },
      projectsOn: "In every project except those that turned it off.",
      projectsOff: "Off; a project can turn it on.",
      everywhereOn: "In every project, no project choice.",
      everywhereOff: "Off.",
      codexOauth:
        "Codex gets it only «Everywhere»: it needs Codex's own sign-in.",
      ownWins: (homes: string) =>
        `${homes} has your server of this name; yours runs there.`,
      own: (count: number) => `Your servers: ${String(count)}`,
      ownHomes: (homes: string) => `yours, in ${homes}`,
      ownText: "Your files decide them; adehq does not change them.",
    },
    homes: {
      title: "Account folders",
      revision: "Version",
      layer: "Layer",
      state: "State",
      chips: {
        ok: "written",
        never: "never written",
        waiting: "waiting",
        paused: "paused",
        failed: "not written",
        external: "your Rulesync",
      },
      counts: {
        paused: "paused",
        failed: "not written",
        waiting: "waiting",
        never: "never written",
        ok: "written",
        external: "yours",
      },
      count: (label: string, count: number) => `${label}: ${String(count)}`,
      noRevision: "not written yet",
      noLayer: "none, no layer here",
      current: (revision: string) => `${revision}, current`,
      older: (revision: string, current: string) =>
        `${revision}, ${current} is newer`,
      layerNotNeeded: "not needed, adehq writes this folder",
      layerOff: "off",
      layerAll: (total: number) => `all ${String(total)} in place`,
      layerPresent: (present: number, total: number) =>
        `${String(present)} of ${String(total)} in place`,
      layerMissing: (count: number) =>
        `waiting for your Rulesync to run: ${String(count)}`,
      layerChanged: (count: number) => `changed: ${String(count)}`,
      layerUnverified: (count: number) => `cannot check: ${String(count)}`,
      external: "your Rulesync writes it",
      ok: "written",
      never: "never written",
      waiting: (running: number, program: string | undefined) =>
        `waiting for ${program ?? "the agent program"} to close (agents: ${String(running)})`,
      paused: (path: string) => `paused: ${path} changed outside adehq`,
      pausedNoPath: "paused: the folder changed outside adehq",
      failed: "not written",
    },
    layer: {
      title: "adehq's layer in your Rulesync",
      open: "Layer",
      state: {
        off: "Layer off",
        shown: "Line shown, waiting for you to add it",
        written: "Layer on, file created",
      },
      text: "Your Rulesync stays the only writer of your folders. adehq puts its skills and rules into a folder of its own and lists it first among the sources, so yours of the same name wins.",
      file: "New file",
      fileManual: "The line for a new file",
      conditions: "adehq creates the file itself only when",
      condition: {
        no_local: "no rulesync.local.jsonc exists yet",
        own_roots:
          "a file sets the sources as absolute paths and the folder has one base file",
        no_global: "neither file has a global key",
        version: "the Rulesync version is known and at least 43.18.1",
      },
      blocker: {
        no_root_key:
          "No file sets inputRoots or inputRoot: the source depends on the folder a run starts in.",
        invalid_roots: "The sources are not a list of paths.",
        relative_entry: (entry: string) => `The path ${entry} is relative.`,
        second_base_file: (file: string) =>
          `Another base file sits beside it: ${file}.`,
        existing_local_file:
          "A rulesync.local.jsonc already exists; adehq never opens it for writing.",
        global_key: (local: boolean) =>
          `${local ? "rulesync.local.jsonc" : "rulesync.jsonc"} has a global key. Move it to the command line first: rulesync generate --global.`,
        version_below: (version: string) =>
          `Version ${version} is older than 43.18.1.`,
        version_unknown: "The Rulesync version could not be found.",
        layer_named: "Your sources already name the layer folder.",
      },
      manual: "adehq will not create the file. Add the line yourself.",
      assumes: (base: string, folder: string) =>
        `The line is right only if your Rulesync runs use ${base} and start in ${folder}.`,
      removed:
        "A skill or rule turned off leaves the layer, not your folders: a copy stays until a run of your Rulesync with delete, or until you remove it. A rule in Codex's AGENTS.md goes at the next run.",
      remnants: "Copies adehq knows of:",
      folded: "goes at the next run",
      write: "Create the file",
      shown: "I will add it",
      copy: "Copy the line",
      copied: "Line copied.",
      copyFailed: "Could not copy: select the line by hand.",
      disable: "Turn the layer off",
      disableText:
        "adehq empties the layer folder and deletes the file it created, if you did not change it. Otherwise it shows the line to remove.",
      cancel: "Cancel",
      close: "Close",
    },
    project: {
      title: "Skills and MCP",
      memory: "Project memory",
      memoryNow: (on: boolean, inherit: boolean, catalogue: boolean) =>
        `Now ${on ? "on" : "off"}${inherit ? ", as in the catalogue" : `; ${catalogue ? "on" : "off"} in the catalogue`}.`,
      memoryConsent:
        "Waiting for your consent: there is no project in your Basic Memory yet, so agents get no memory.",
      memoryUnset: "Not attached: the catalogue has no memory place chosen.",
      consentOpen: "Review and turn on",
      serverNow: (on: boolean, inherit: boolean, catalogue: boolean) =>
        `Now ${on ? "on" : "off"}${inherit ? ", as in the catalogue" : `; ${catalogue ? "on" : "off"} in the catalogue`}.`,
      ownServers: (names: string) => `Your ${names} stays as it is.`,
      where: "Where it is kept",
      owner: (name: string) => `In your Basic Memory, project ${name}`,
      whereUnset: "Not chosen yet: pick it in the catalogue",
      ownerPending: "In your Basic Memory, after your consent",
      bundled: "In adehq's bundled copy",
      scope: "Who sees the memory",
      scopeOwn: "This project only",
      scopeShared: (name: string, projects: string) => `${name}: ${projects}`,
      choices: { inherit: "As in catalogue", on: "On", off: "Off" },
      choiceLabel: (name: string) => `${name} in this project`,
      ownerHere: (homes: string) =>
        `${homes} runs your server of this name; this choice applies in the other folders.`,
      everywhere: (names: string) => `Everywhere, no project choice: ${names}`,
      skills: "Skills and rules",
      skillsText: (skills: number, rules: number) =>
        `Shared by the account folder: ${String(skills)} skills and ${String(rules)} rules on. Skills for this project alone live in the project itself.`,
      openCatalogue: "Open the catalogue",
      apply: "Running agents get the change after a restart.",
    },
    consent: {
      title: "Memory in your Basic Memory",
      text: "adehq runs your program once, without a terminal and with updates off:",
      folder: "Notes go into",
      projectRoot: "Your project_root sets this folder.",
      writesTitle: "What Basic Memory writes",
      writes: (config: string) => [
        "creates this folder",
        `adds the project to ${config}/config.json`,
        "adds the project to its database and indexes the notes already in the folder (a new folder has none)",
        "at start-up, as always, migrates its database to its version and reconciles the projects in config.json with the database",
        "writes its log, basic-memory.log",
      ],
      later:
        "Later, each adehq memory session does the same at start-up, writes notes into this folder and indexes them in your database.",
      nothingElse:
        "adehq never opens your notes and runs no other command. Turning memory off keeps the project and its notes; adehq shows the command that removes them.",
      confirm: "Turn memory on",
      cancel: "Cancel",
    },
  },
  phonePairing: {
    title: "Pair this device",
    lead: "Open remote access in adehq on your computer. Scan its QR code or paste the pairing link.",
    scan: "Scan QR code",
    cancelScan: "Close camera",
    camera: "QR scanner camera",
    cameraFailed: "Could not use the camera. Paste the pairing link instead.",
    link: "Pairing link",
    openLink: "Open pairing link",
    connecting: "Connecting to adehq…",
    invalidLink: "Open or paste a fresh pairing link from your computer.",
    invalidSecret:
      "This link has expired or was already used. Show a new QR code on your computer.",
    incompatible:
      "This phone page and your copy of adehq use different versions. Update adehq on your computer.",
    insecure: "Open the secure adehq page to pair this device.",
    storage: "Allow this page to store data, then pair again.",
  },
  // control.md section 10: approvals, consents, sessions and role sets.
  control: {
    sets: {
      pm: "PM",
      lead: "Lead",
      duty: "Duty",
      worker: "Worker",
      reviewer: "Reviewer",
      agent: "Agent",
    } satisfies Record<Common_ControlSet, string>,
    setHints: {
      pm: "Runs the project: starts, stops and removes any role",
      lead: "Gives tasks to workers and checks their work",
      duty: "Brings roles back after a limit or a crash, starts nobody",
      worker: "Reads its own tab and does its own task",
      reviewer: "Reads its own tab and reviews other work",
      agent: "The project's only agent, without a team",
    } satisfies Record<Common_ControlSet, string>,
    waiting: {
      label: "Approval requests",
      cli: "Command line",
      session: (name: string) => `Session “${name}”`,
      agent: "an agent",
      promotion: {
        what: (role: string) => `Make ${role} the lead?`,
        explanation: (task?: string) =>
          "A lead gives tasks to workers and checks their work. The conversation goes on in the same tab." +
          (task ? ` Task ${task} goes to this role.` : ""),
      },
      what: {
        "agent.start": (role: string) => `Start “${role}”`,
        "agent.relaunch": (role: string) => `Restart “${role}”`,
        "agent.stop": (role: string) => `Stop “${role}”`,
        "role.remove": (role: string) => `Remove the role “${role}”`,
        "role.keep": (role: string) => `Keep the role “${role}”`,
        "role.reap": () => "Remove agents that finished their work",
        "terminal.send": (role: string) => `Type into the tab “${role}”`,
        "worktree.create": () => "Create a worktree",
        "worktree.remove": () => "Delete a worktree",
        "control.session.open": () => "Open a command line session",
      } as Record<string, (role: string) => string>,
      removeFolder: (folder: string) => `Delete worktree ${folder}`,
      reapNamed: (names: string, more: number) =>
        more > 0
          ? `Remove finished agents: ${names} and ${String(more)}\u00a0more`
          : `Remove finished agents: ${names}`,
      reapList: "Agents to remove",
      reasons: {
        api_account: "account paid per use",
        overage_account: paidWork.title,
        unmeasured_limit:
          "subscription use cannot be measured, and the project has a limit",
        standing_role: "new standing role",
        external_worktree: "folder outside the adehq layout",
        ignored_files: "the folder holds ignored files",
        cli_write: "command line request without a session",
        local_server: "your model server",
        cli_session: "command line access for a week",
        strictness: "changes how strictly agents work",
      } satisfies Record<
        Exclude<Common_ControlApprovalReason, "payer_unknown">,
        string
      >,
      /** The reasons as the closed row names them, beside who asks. */
      tags: {
        api_account: "paid per use",
        payer_unknown: "payer not known",
        overage_account: paidWork.title,
        unmeasured_limit: "use not measured",
        standing_role: "standing role",
        external_worktree: "folder outside adehq",
        ignored_files: "ignored files",
        cli_write: "no session",
        local_server: "your model server",
        cli_session: "week-long session",
        strictness: "strictness",
      } satisfies Record<Common_ControlApprovalReason, string>,
      why: (reasons: readonly string[]) => {
        const said = reasons.join(", ");
        return said.charAt(0).toLocaleUpperCase(locale) + said.slice(1);
      },
      facts: {
        project: "Project",
        why: "Why it asks",
        requester: "Asked by",
        set: "Operation set",
        client: "Agent program",
        account: "Account",
        kind: "Billing",
        model: "Model",
        effort: "Effort",
        folder: "Folder",
        branch: "Branch",
        ignored: "Ignored files",
        session: "Session",
        sessionEnds: "Session until",
        replaces: "Replaces",
        strictnessNow: "Now",
        strictnessNext: "Becomes",
        strictnessChecks: "Checks that stay",
        task: "Task",
        reviewerMaker: "Reviewed by a model of",
      },
      sameMaker: {
        what: (key: string) =>
          `Review of ${key} by a model from the same provider`,
        why: "the strictness asks for a model from another provider, and no account with one is free",
        words: "Why not wait, as the agent says",
      },
      strictness: {
        what: (branch: string, step: string) =>
          `Strictness of the branch “${branch}”: ${step}`,
        steps: {
          draft: "Draft",
          fast: "Fast",
          usual: "Usual",
          careful: "Careful",
          maximum: "Maximum",
          own: "Own settings",
        } satisfies Record<Common_StrictnessStep, string>,
        none: "not chosen",
        asProject: (step: string) => `as the project (${step})`,
        task: {
          title: "Change task strictness?",
          what: (key: string, step: string) =>
            `Strictness of task ${key}: ${step}`,
          /** The task, or what it inherits, changed while the request waited. */
          withdrawn: (key: string) =>
            `Task ${key} has changed, so the request was withdrawn.`,
          noChecks: "none",
        },
        words: "Your words, as the agent gave them",
        /** The step of the branch changed while the request waited. */
        withdrawn: (branch: string) =>
          `The strictness of the branch “${branch}” is different now, so the request was withdrawn.`,
        loose:
          "In this branch agents do what you named without a question, with money and data too, and data can be lost. adehq does not know which database and which payment keys the work there uses.",
      },
      byClient: (program: string | undefined) =>
        `the default in ${program ?? "the agent program"}`,
      noProject: "No project",
      ignored: (count: number, groups: string) =>
        `${counted(count, { one: "file", few: "files", many: "files", other: "files" })}: ${groups}`,
      ignoredMore: "and more",
      replaces: (at: string, tasks: number) =>
        `the session of the same name, opened ${at}; open tasks: ${numbers.format(tasks)}`,
      text: "Brief",
      textMore: "Show the whole text",
      textLess: "Collapse the text",
      truncated: "The agent sent more: these are the first 2,000 characters.",
      asked: (minutes: number) => ago(minutes),
      expires: (at: string) => `Waits for an answer until ${moment(at)}`,
      open: "Details",
      approve: "Approve",
      deny: "Deny",
      allowInProject: "Allow paid work after the limit",
      allowHint: (account: string) =>
        `You’ll approve this request and allow paid work after the limit for “${account}” in this project. ${paidWork.revokeHint}`,
      approved: (what: string) => `Approved: ${what}.`,
      denied: (what: string) => `Denied: ${what}.`,
      letter: {
        woken: "Allowed. The agent got the letter and will repeat the command.",
        stopped:
          "Allowed. The agent is not running now and will repeat the command after it starts.",
        unwoken:
          "Allowed. Write to the agent to go on: it does not notice the letter by itself.",
        later: "Allowed. The agent reads the letter when it goes on working.",
      },
      allowed: (what: string, account: string) =>
        `Approved: ${what}. Paid work after the limit is allowed for “${account}” in this project.`,
      gone: "The request was already decided or has expired.",
      consentFailed:
        "The permission was not saved and the request was not approved. Try again.",
      // What became of the request after its consent was saved.
      keptOutcome: {
        refused: ", but the request itself was not approved.",
        unknown:
          ". The reply to the request itself was lost with the connection: whether it was approved will show once the core is reachable again.",
        allowed: ", and the request itself was approved.",
        waiting: ", and the request itself still waits for an answer.",
        forgotten:
          ". The core no longer knows the request, so whether it was approved is unknown.",
      },
      consentKept: (account: string, outcome: string) =>
        `Permission for paid work after the limit for “${account}” is saved${outcome} ${paidWork.revokeHint}`,
      consentKeptIn: (account: string, project: string, outcome: string) =>
        `${project}: permission for paid work after the limit for “${account}” is saved${outcome} ${paidWork.revokeHint}`,
      keptSaid: (account: string) =>
        `Permission for “${account}” is saved, but the request was not approved.`,
      keptUnsure: (account: string) =>
        `Permission for “${account}” is saved; whether the request was approved is not known yet.`,
      keptDismiss: "Got it",
      termsMetered: "work on this account can cost money",
      termsChanged: (account: string, overage: string) =>
        `The terms changed after the request: “${account}” now reads “${overage}”. A start on this request will no longer go through. Deny it. If the start is still needed, ask for a new request: it will show the current terms.`,
      now: (value: string) => `now: ${value}`,
      unknownAccount: "account not found",
      allProjects: "All projects",
    },
    role: {
      set: "Set",
      startedBy: {
        owner: "Started by you",
        cli: "Started from the command line",
        role: (title: string) => `Started by “${title}”`,
        removed: "Started by a removed role",
      },
      keep: (until: string | null) =>
        until ? `Kept until ${moment(until)}` : "Kept",
      unverified: "Launch not confirmed",
      unverifiedText: {
        no_report: (program: string | undefined) =>
          `${program ?? "The agent program"} did not report receiving the brief within 30 seconds. The tab may be waiting for an answer to the folder trust prompt.`,
        no_source: (program: string | undefined) =>
          program
            ? `${program} reports activity only after the first turn. The launch is still unconfirmed.`
            : "The agent program reports activity only after the first turn. The launch is still unconfirmed.",
      },
      openTab: "Open the tab",
      openTabLabel: (title: string) => `Open the tab “${title}”`,
      changeSet: "Permissions in adehq",
      save: "Save",
      cancel: "Cancel",
      close: "Close",
      setChanged: (title: string, set: string) =>
        `“${title}” now has “${set}” permissions.`,
      compactionSettings: "Memory after a long conversation",
      rereadAfterCompaction: "Bring files back after a summary",
      contextUsed: (percent: number) => `Context ${percentOf(percent)}`,
      restartPath: "Where the agent left off: current work",
      restartPathHelp:
        "The file where the agent records what it has done and what to do next",
      correctionsPath: "Your feedback",
      correctionsPathHelp:
        "The file where the agent records mistakes you pointed out so it can avoid repeating them",
      rereadHint: "Takes effect after the role is restarted.",
      bothMemoryFiles:
        "Set both files: where the agent left off and your corrections.",
      rereadSaved: "Memory settings saved.",
      rereadMissed: (time: string) =>
        `${capitalized(at(time))}, after the conversation was summarized, the agent did not get the selected files. Check that they are in place, then ask the agent to read them.`,
      rereadPartial: (time: string, settings: string) =>
        `${capitalized(at(time))}, after the conversation was summarized, the agent received only part of the selected material. A file could not be opened or some text did not fit. Check the files under “${settings}” in the role’s menu.`,
    },
    memoryDiscovery: {
      advanced: "Advanced",
      foundProject:
        "Found team files. Choose which ones to bring back after a summary.",
      foundRole:
        "Found files for this role. Choose the files to bring back after a summary.",
      empty:
        "No memory files found. They are optional: the agent works without them.",
      setup: "Set up memory files",
      setupConsent:
        "Create writes these files and connects them before agents start. Git will show them as untracked.",
      states: {
        suggested: "",
        connected: "Connected",
        sensitive:
          "This file seems to contain a key or a password. adehq does not pass it to the agent.",
        unavailable: "File unavailable. The agent continues without it.",
        too_large:
          "This file is too large to check. Review it yourself before adding it under Advanced.",
      },
      pair: "Choose both the corrections and the file that says where the role left off.",
      confirm: "Use selected files",
      finding: "Looking for memory files…",
      saving: "Saving selected files…",
      readFailed: "Could not check for memory files.",
      saveFailed: "Could not save these files. Check for them again.",
      continue: "Continue to project",
      kinds: {
        rules: "Team rules",
        decisions: "Decisions",
        corrections: "Your corrections",
        restart: "Where the role left off",
      },
    },
    projectCompaction: {
      afterSummary:
        "Claude Code compresses a long conversation into a short summary. adehq can give the agent these files again after it.",
      skipFiles:
        "You can skip these files. Claude Code reloads CLAUDE.md from the working folder's root on its own.",
      intro:
        "When a conversation gets too long, the program shortens it to a summary, and some of what was agreed can be lost. If memory is on, adehq gives Claude Code excerpts from the selected files after the summary to help the agent remember the rules and where it left off.",
      optional:
        "You can leave these fields blank. Claude Code reloads CLAUDE.md from the working folder’s root on its own.",
      optionalRole:
        "You can leave memory off. Claude Code reloads CLAUDE.md from the working folder’s root on its own.",
      chooseFolder: "Choose…",
    },
    recovery: {
      menu: "Recovery",
      title: "Unattended recovery",
      lead: "adehq starts this role again in the same tab and session while you are away. Every switch stays off until you turn it on.",
      onReboot: "After a reboot or an adehq restart",
      onReset: "After the limit resets",
      onCrash: "After a crash",
      crashHint:
        "At most three crash recoveries a day; after that the role waits for you.",
      account:
        "Recovery uses the role's own account: a signed-in subscription marked as having no overage, with a current reading that shows room.",
      pm: "Who hears of the outcome",
      pmDefault: "The project's PM",
      authority: "Who brings the role back",
      dutyRole: "Which duty role",
      dutyDefault: "The project's duty role",
      drained:
        "The outside launcher and its crash watch are off, the launches they had already started have finished, and every process they started for this role has exited",
      drainedHint:
        "adehq then checks that it sees the session and only then takes it back, so two launchers never run it at once.",
      authorities: {
        none: "Nobody",
        ade: "adehq",
        duty: "A duty role",
        outside: "A launcher outside adehq",
      },
      /** A switch is on while «Nobody» stands (ADE-1103). */
      nobodyReturns:
        "While this is Nobody, adehq will not bring this role back.",
      authorityHints: {
        none: "Only you resume the role.",
        ade: "adehq waits for room on the account and resumes the session itself.",
        duty: "After a stop you chose to recover, the duty role asks adehq to resume it; adehq does not start it on its own.",
        outside:
          "adehq does not start this session, not even when you ask. Stop the role first.",
      },
      states: {
        idle: "Nothing to recover",
        waiting: "Waiting",
        starting: "Starting",
        verifying: "Checking the session",
        watching: "Watching the resumed session",
      },
      waiting: {
        limit: "for the limit to reset",
        reading: "for a fresh limit reading",
        gate: "for room below the ceiling or the project's limit",
        repository: "for the repository",
        busy: "for the role to be free",
        no_resume_account: "for an eligible account to resume the conversation",
        settling: "for the old process to end",
        duty: "for the duty role to ask",
        sign_in_check: "for the account's sign-in check",
        extra_charges_unanswered: "for an answer about extra charges",
        antigravity_subscription_unverified:
          "for the Antigravity subscription check",
        key_locked: "for the key store to be unlocked",
        sign_in: "for a sign-in to the account",
        account_held: "for the account's hold to end",
        model_overloaded: "for the provider's model to have capacity",
        project_paused: "for the project's pause to be lifted",
        invalid_pick_policy: "for the model selection rules to be fixed",
        session_open: "until the conversation ends in the project terminal",
      } as Record<string, string>,
      waitingFor: (reason: string) => `Waiting ${reason}`,
      /** `waiting.sign_in` with the name of the account. */
      waitingCopyApprovalShort: "Waiting for your permission",
      waitingCopyApproval: (account?: string) =>
        account
          ? `Waiting for your permission to copy the conversation to ${account}`
          : "Waiting for your permission to copy the conversation to another account",
      waitingSignIn: (account: string) =>
        `for a sign-in to the account “${account}”`,
      /** The one try by time failed: nothing is waited for. */
      tryFailed: "the try failed, start the agent",
      /** In place of a stopped agent's state (ADE-750). */
      comesBack: {
        waitingForCharges: (program: string) =>
          `The agent comes back once ${program} says whether there are extra charges.`,
        chargesUnchecked:
          "Could not check whether there are extra charges. Start the agent yourself.",
        starting: "adehq is starting the agent again",
        next: (at: string) =>
          `adehq will start the agent again, next try: ${moment(at)}`,
        nextOn: (account: string, reset: string) =>
          `adehq will start the agent again, next attempt on “${account}”: ${moment(reset)}`,
        /** The time of the next try has come. */
        later: "adehq will start the agent again",
        /** The same beside the agent's mark in the list of projects. */
        short: "adehq will start it again",
        failed: "The agent could not be started again",
        because: (reason: string) => `Reason: ${reason}.`,
        /** What only the person can do, by the reason. */
        act: {
          project_paused: "Lift the project's pause.",
          invalid_pick_policy: "Fix the model selection rules.",
          session_open: "Close this conversation in the project terminal.",
          sign_in: "Sign in to the account.",
        } as Record<string, string>,
        /** `act.sign_in` with the name of the account. */
        signInTo: (account: string) =>
          `Sign in to the account “${account}”: Settings, Accounts.`,
        installMissingProgram: (name: string | undefined, button: string) =>
          `${name ?? "The agent program"} was not found on the computer. Install it, then press ${button}.`,
        /** `button` is the name of the tab's own button. */
        press: (button: string) => `Press ${button}.`,
      },
      nextCheck: (at: string) => `next check ${moment(at)}`,
      causes: {
        reboot: "after a reboot",
        reset: "after a limit reset",
        crash: "after a crash",
      },
      outcomes: {
        recovered: "Recovered",
        failed: "Not recovered",
        cancelled: "Recovery cancelled",
      },
      reasons: {
        attempts: "three attempts failed",
        deadline: "eight days passed",
        no_evidence: "no limit reading for a day",
        no_resume_account: "no eligible account could resume the conversation",
        project_paused: "the project is paused",
        invalid_pick_policy: "the model selection rules cannot be read",
        opencode_model_not_chosen: "no model is chosen for OpenCode",
        opencode_model_not_found: "OpenCode did not find the model",
        opencode_model_not_confirmed: "OpenCode did not confirm the model",
        opencode_content_unreadable:
          "OpenCode's settings in the environment could not be read",
        crash_budget: "three crash recoveries today",
        possible_survivors: "the old process may still run",
        session_open: "the conversation is open in a terminal",
        unverified: "the session is not confirmed",
        lease_held: "the session is still in use by another run",
        client_not_installed: "{client} was not found on the computer",
        policy_removed: "the restart setting was removed",
        role_removed: "the role was removed",
        tab_missing: "the role's tab is unavailable",
        binding_changed: "the session changed",
        not_resumable: "the session cannot be resumed",
        unsupported_resume: "the agent program cannot resume this session",
        handover_transcript_unavailable:
          "the previous conversation could not be read",
        no_account: "the role has no account",
        account_policy: "the account is not allowed here",
        account_removed: "the account was removed",
        key_spending_off: "adehq cannot start agents on this key yet",
        key_spending_restored:
          "spending on the key is off after a restore from a backup",
        key_spending_replaced:
          "spending on the key is off since the key was replaced",
        key_missing: "the key is missing on this device",
        key_locked: "the key store is locked",
        key_rejected: "the vendor rejected the key",
        metered: "work on this account can cost money",
        extra_charges_unchecked:
          "could not check whether there are extra charges",
        sign_in: "the account needs a sign-in",
        checkout: "the worktree is gone",
        identity_mismatch: "another session answered",
        stopped: "you stopped the role",
        removed: "the role was removed",
        reaped: "the role was cleaned up",
        superseded: "the role started again",
        authority_changed: "the authority changed",
        policy_off: "the switch was turned off",
        billing_route: "subscription billing could not be verified",
        home: "the account's folder is not usable",
        outside_authority: "a launcher outside adehq owns the session",
        core_restart: "adehq restarted during the check",
        ended: "the role ended",
      } as Record<string, string>,
      missingAgentProgram: "the agent program was not found on the computer",
      last: (
        outcome: string,
        cause: string,
        reason: string | null,
        at: string,
      ) => `${outcome} ${cause}${reason ? `: ${reason}` : ""}, ${moment(at)}`,
      successorAccountNames: ({
        names,
        more,
      }: {
        names: string[];
        more: number;
      }) => {
        const quoted = names.map((name) => `“${name}”`);
        return more
          ? `${quoted.join(", ")} and ${more} more`
          : quoted.join(" and ");
      },
      successorCharges: (possible: string, unchecked: string) => {
        const details = !possible
          ? `it was not checked whether ${unchecked} can have extra charges`
          : unchecked
            ? `extra charges are possible on ${possible} and were not checked on ${unchecked}`
            : `extra charges are possible on ${possible}`;
        return `The agent was not restored: it could not be confirmed that a subscription pays for the previous conversation, and ${details}. Start the agent yourself.`;
      },
      freshSession: {
        sameProgram: "The previous conversation could not be continued.",
        switched: (program: string) =>
          `The previous conversation was not continued when the agent switched to ${program}.`,
        withContext:
          "A new session was started and given the context. The previous one is kept.",
      },
      unreadableConversation:
        "Not recovered: the previous conversation could not be read. Restart the agent with a new session.",
      freshAfterBilling: {
        withContext:
          "The previous conversation was not continued: it could not be confirmed that a subscription pays for it. A new session was started and given the context. The previous one is kept.",
        withoutContext:
          "The previous conversation was not continued: it could not be confirmed that a subscription pays for it. A new session was started without the context. The previous one is kept.",
      },
      restarted: (at: string) =>
        `adehq restarted the role after a limit reset, ${moment(at)}`,
      saved: (title: string) => `“${title}”: recovery saved.`,
    },
    mode: {
      title: "Project mode",
      single: "Single agent",
      team: "Team",
      singleHint: "One role, agent, works without a team.",
      teamHint: "A PM, a lead, workers and reviewers can start.",
      changed: (mode: string) => `Project mode: ${mode}.`,
      severalRoles:
        "Stop and remove the extra roles first: a single-agent project keeps one live role.",
    },
    consents: {
      title: paidWork.title,
      paidWork,
      empty:
        "No permissions. Before a start on an account where such payment is on or unknown to adehq, adehq asks you.",
      since: (at: string, active: boolean) =>
        active
          ? `Allowed since\u00a0${datedMoment(at)}`
          : `Was allowed from\u00a0${datedMoment(at)}`,
      notInForceBadge: "Not in force",
      notInForceWhy: "The account terms changed after you gave permission.",
      removedAccount: "Account removed",
      revoke: "Disallow",
      revokeLabel: (account: string) =>
        `Disallow paid work after the limit for “${account}”`,
      revoked: (account: string) =>
        `Paid work after the limit is disallowed for “${account}”.`,
      failed: "Could not read the permissions.",
      retry: "Retry",
    },
    sessions: {
      title: "Command line access",
      sectionText: "ade sessions outside role tabs",
      lead: "An ade command outside a role tab reads without asking, and every change waits for your approval. A session you approve once lasts a week with the operation set of its role.",
      empty: "No open sessions.",
      emptyText:
        "A session shows here once you approve an ade session open request.",
      project: "Project",
      set: "Set",
      ends: (at: string) => `until ${moment(at)}`,
      end: "End",
      endLabel: (name: string) => `End the session “${name}”`,
      ended: (name: string) => `The session “${name}” has ended.`,
      unavailable: {
        no_containment:
          "Command-line role control and approved sessions are unavailable in this environment. Start and manage roles in the adehq window.",
        platform:
          "Role control is off: on this system adehq cannot yet tell the processes of role tabs from yours.",
        unknown: "Role control is off on this adehq core.",
      },
    },
  },
  // ADE-281: the action registry and the command palette.
  actions: {
    groups: {
      recent: "Recent",
      here: (name: string) => `Here: ${name}`,
      app: "App",
      commands: "Commands",
      agents: "Agents",
      tasks: "Tasks",
      mail: "Mail",
      found: "Tasks and mail",
      projects: "Projects",
      sections: "Sections",
      settings: "Settings",
      actionsOf: (name: string) => `Actions for “${name}”`,
      targets: (label: string) => `${label}: where`,
      navigation: "Navigation",
      project: "Project",
      agent: "Agent",
      terminal: "Terminal",
    },
    scopes: {
      label: "Search in",
      all: "All",
      commands: "Commands",
      projects: "Projects",
      agents: "Agents",
      tasks: "Tasks",
      mail: "Mail",
    },
    placeholder: "Project, agent or command",
    hint: "Type the name of a project, agent, command or setting.",
    nothing: (query: string) => `Nothing found for “${query}”.`,
    more: (count: number) => `${count} more`,
    allActions: (count: number) => `All actions: ${count}`,
    actionsFor: (name: string) => `Actions: ${name}`,
    back: "Back",
    footer: {
      select: "select",
      open: "open",
      actions: "actions",
      back: "back",
      close: "close",
    },
    fix: (label: string) => `Enter: ${label}`,
    onComputer: "on the computer",
    details: {
      project: "Project",
      agent: (state: string) => `Agent · ${state}`,
      page: "Settings page",
      setting: (page: string) => `Settings › ${page}`,
      projectSetting: (project: string) => `Project settings · ${project}`,
      model: (model: string, effort: string) =>
        effort ? `Now ${model}, ${effort}` : `Now ${model}`,
      account: (label: string) => `Now “${label}”`,
      terminal: (state: string) => `Terminal · ${state}`,
      /** «Run» whose command the owner has not confirmed yet. */
      runAsks: "Asks before it runs",
      runLive: "Running",
      task: (key: string, state: string) => `${key} · ${state}`,
      mail: (kind: string, from: string | null) =>
        from ? `${kind} · ${from}` : kind,
    },
    reasons: {
      running: "The agent is already running.",
      computerOnly: "Opens only on the computer.",
      noNotices: "No new notifications.",
      sandboxExists: "The sandbox is already in the projects list.",
      stillRunning: "The terminal is still running.",
      notReady: "The project's folder is not available.",
      noRecent: "Nothing recent yet.",
      checkingClient: (program: string | undefined) =>
        program
          ? `Checking whether ${program} is installed.`
          : "Checking whether the agent program is installed.",
      checkingRun: "Checking which command Run is bound to.",
      editorUnsupported:
        "This version of adehq does not open folders in an editor.",
      runUnbound:
        "No command has been chosen for Run yet. Choose one in the project's settings.",
      foundOffline: "No connection to adehq.",
      foundUnsupported:
        "This version of adehq on the computer does not search tasks and mail.",
      foundFailed: "adehq did not answer the search. Try again.",
      foundMore:
        "A task's exact key finds it at any age. Older tasks and their messages are on each project's Tasks tab.",
    },
    labels: {
      settingsPage: (page: string) => `Settings › ${page}`,
      projectRemove: "Remove project from the list…",
      sandboxRemove: "Remove sandbox…",
      terminalNew: "New terminal",
      terminalRespawn: "Start again",
      terminalClose: "Close terminal",
      roleTerminal: "Open the agent's terminal",
      roleDialogue: "Open dialogue",
      roleStart: "Start agent",
      roleStop: "Stop agent",
      roleResume: "Resume session",
      roleRestart: "Restart with a new session",
      roleModel: "Change model…",
      roleAccount: "Change account…",
      roleRemove: "Remove role…",
      accountAdd: "Add an account…",
      notices: "Notifications",
      clearRecent: "Clear recent",
      /** The project's «Settings» tab, told from the app's. */
      projectSettings: "Project settings",
      /** The project's «Run» (ADE-269), by its bound command. */
      projectRun: "Run",
      projectRunBound: (label: string) => `Run: ${label}`,
      projectRunStop: (label: string) => `Stop: ${label}`,
      foundOff: "Tasks and mail are not searched now",
      foundMore: "Searching the newest 5,000 tasks and messages",
    },
    keywords: {
      project: ["project", "open"],
      projectNew: ["create", "add", "new"],
      projectExisting: ["repository", "folder", "existing"],
      sandbox: ["sandbox", "demo", "try"],
      remove: ["remove", "delete"],
      terminal: ["terminal", "shell", "console", "tab"],
      start: ["start", "launch", "run"],
      stop: ["stop", "halt", "kill"],
      restart: ["restart", "relaunch", "new session", "fresh session"],
      resume: ["resume", "continue"],
      sameSession: ["restart", "same session"],
      compaction: [
        "memory",
        "long conversation",
        "summary",
        "compaction",
        "context",
        "reread",
        "reread after compaction",
      ],
      recovery: ["recovery", "reboot", "crash"],
      model: ["model", "effort"],
      account: ["account", "switch", "move"],
      replace: ["replace", "handover"],
      dialogue: ["dialogue", "chat", "messages"],
      settings: ["settings", "preferences", "options"],
      notices: ["notifications", "alerts"],
      run: ["command", "button", "bind"],
      editor: ["editor", "folder", "code"],
      task: ["task"],
      mail: ["mail", "message", "inbox"],
    },
    taskStates: {
      open: "open",
      closed: "closed",
      archived: "archived",
    },
    mailKinds: {
      note: "Message",
      question: "Question",
      answer: "Answer",
      notice: "Notice",
    },
    /** A message outside a task, opened from the palette. */
    mailView: {
      from: (sender: string) => `From ${sender}`,
      reading: "Reading the whole message…",
      partial: "Only the first line could be read.",
      openAgent: "Open the agent",
      openProject: "Open the project",
      close: "Close",
    },
  },
};
