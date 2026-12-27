import { CoreError } from "../ipc/client";
import { clientFacts } from "../accounts/clients";
import type { Args } from "../ipc/wire";
import type {
  Common_AccountClient,
  Common_Terminal,
} from "../ipc/wire.generated";
import { strings } from "../strings";

export const agents = {
  claude: {
    title: "Claude Code",
    client: "claude_code",
    command: "launchClaude",
    install: "https://code.claude.com/docs/en/setup",
  },
  codex: {
    title: "Codex",
    client: "codex",
    command: "launchCodex",
    install: "https://learn.chatgpt.com/docs/codex/cli",
  },
} as const;

export type AgentProgram = keyof typeof agents;
export const agentPrograms = ["claude", "codex"] as const;
/** The account clients of the programs a project starts (accounts.md 1.2). */
export const agentClients = agentPrograms.map(
  (program) => agents[program].client,
);

export const clientNames = {
  claude_code: "Claude Code",
  codex: "Codex",
  qwen_code: "Qwen Code",
  antigravity: "Antigravity",
  open_code2: "OpenCode 2",
} satisfies Record<Common_AccountClient, string>;

/** What each client calls itself in the title of its terminal. */
const clientTitles = {
  ...clientNames,
  antigravity: "Antigravity CLI",
} satisfies Record<Common_AccountClient, string>;

export function agentLaunchRequest(
  program: TerminalAgentProgram,
  projectId: string,
  worktreeId: string | null,
  account?: NonNullable<Args<"terminal.create">["agent"]>,
): Args<"terminal.create"> {
  return {
    cwd: worktreeId
      ? { kind: "worktree", worktree_id: worktreeId }
      : { kind: "project", project_id: projectId },
    ...(account ? { agent: account } : { shell: { program, args: [] } }),
    title: clientNames[terminalAgentClients[program]],
  };
}

export function terminalAgent(terminal: Common_Terminal) {
  if (terminal.agent_tab) {
    const client = terminal.accounts?.[0]?.client;
    return terminalAgentPrograms.find(
      (program) => terminalAgentClients[program] === client,
    );
  }
  const file = terminal.shell.program.split(/[\\/]/).at(-1)?.toLowerCase();
  const executable = file?.replace(/\.(exe|bat|cmd)$/, "");
  return terminalAgentPrograms.find(
    (program) =>
      (program === executable ||
        (program === "opencode2" && executable === "opencode")) &&
      terminal.title_user === clientNames[terminalAgentClients[program]],
  );
}

export const terminalAgentClients = {
  claude: "claude_code",
  codex: "codex",
  qwen: "qwen_code",
  agy: "antigravity",
  opencode2: "open_code2",
} as const satisfies Record<string, Common_AccountClient>;
export type TerminalAgentProgram = keyof typeof terminalAgentClients;
export const terminalAgentPrograms = [
  ...agentPrograms,
  "qwen",
  "agy",
  "opencode2",
] as const;

const clientPrograms = {
  ...terminalAgentClients,
  opencode: "open_code2",
} as const;

/** The client whose executable the terminal itself was started with. */
function programClient(terminal: Common_Terminal) {
  const executable = terminal.shell.program
    .split(/[\\/]/)
    .at(-1)
    ?.replace(/\.(exe|cmd|bat)$/i, "")
    .toLowerCase();
  return Object.entries(clientPrograms).find(
    ([program]) => program === executable,
  )?.[1];
}

/** The observed foreground client, executable or PTY title. */
export function terminalClient(terminal: Common_Terminal) {
  if (terminal.hand_session?.client) return terminal.hand_session.client;
  const program = programClient(terminal);
  if (program) return program;
  const title = terminal.title_program
    ?.trim()
    .replace(/^[✳✶✻]\s*/u, "")
    .toLowerCase();
  return Object.values(clientPrograms).find(
    (client) => title === clientTitles[client].toLowerCase(),
  );
}

/**
 * The agent the keys of a terminal go to: a role, a tab of the agent's own, or
 * one started by hand in a shell while the core sees it in the foreground. The
 * title is no sign of it: a shell keeps the last title after the agent ended.
 */
export function runningAgent(
  terminal: Common_Terminal,
): Common_AccountClient | undefined {
  return (
    terminal.agent?.client ??
    terminal.hand_session?.client ??
    programClient(terminal)
  );
}

export function terminalName(terminal: Common_Terminal): string {
  if (terminal.agent) return terminal.title;
  const client = terminalClient(terminal);
  if (client) return clientNames[client];
  const windows = /^(?:[a-z]:|\\\\)/i.test(terminal.cwd);
  return (
    terminal.cwd
      .split(windows ? /[\\/]+/ : "/")
      .filter(Boolean)
      .at(-1) || terminal.cwd
  );
}

export function agentLaunchError(
  program: TerminalAgentProgram,
  error: unknown,
) {
  if (
    !(error instanceof CoreError) ||
    (error.code !== "shell_not_found" &&
      error.code !== "spawn_failed" &&
      error.code !== "client_not_installed")
  )
    return null;
  const client = terminalAgentClients[program];
  return {
    text: strings.terminal.agentNotFound(clientNames[client]),
    install: clientFacts[client].install,
  };
}
