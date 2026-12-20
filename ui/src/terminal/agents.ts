import { CoreError } from "../ipc/client";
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
  antigravity: "Antigravity CLI",
  open_code2: "OpenCode 2",
} satisfies Record<Common_AccountClient, string>;

export function agentLaunchRequest(
  program: AgentProgram,
  projectId: string,
  worktreeId: string | null,
): Args<"terminal.create"> {
  return {
    cwd: worktreeId
      ? { kind: "worktree", worktree_id: worktreeId }
      : { kind: "project", project_id: projectId },
    shell: { program, args: [] },
    title: agents[program].title,
  };
}

export function terminalAgent(terminal: Common_Terminal) {
  const file = terminal.shell.program.split(/[\\/]/).at(-1)?.toLowerCase();
  const executable = file?.replace(/\.(exe|bat|cmd)$/, "");
  return agentPrograms.find(
    (program) =>
      program === executable && terminal.title_user === agents[program].title,
  );
}

/** The observed foreground client, executable or PTY title. */
export function terminalClient(terminal: Common_Terminal) {
  if (terminal.hand_session?.client) return terminal.hand_session.client;
  const executable = terminal.shell.program
    .split(/[\\/]/)
    .at(-1)
    ?.replace(/\.(exe|cmd|bat)$/i, "")
    .toLowerCase();
  const title = terminal.title_program
    ?.trim()
    .replace(/^[✳✶✻]\s*/u, "")
    .toLowerCase();
  const clients = {
    claude: "claude_code",
    codex: "codex",
    qwen: "qwen_code",
    agy: "antigravity",
    opencode: "open_code2",
  } as const;
  for (const [program, client] of Object.entries(clients)) {
    const name = clientNames[client].toLowerCase();
    if (executable === program || title === name) return client;
  }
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

export function agentLaunchError(program: AgentProgram, error: unknown) {
  if (
    !(error instanceof CoreError) ||
    (error.code !== "shell_not_found" &&
      error.code !== "spawn_failed" &&
      error.code !== "client_not_installed")
  )
    return null;
  return {
    text: strings.terminal.agentNotFound(agents[program].title),
    install: agents[program].install,
  };
}
