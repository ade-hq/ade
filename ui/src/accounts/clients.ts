// What the accounts screen knows about each agent client (accounts.md 1.2,
// 1.7, 1.8): its order on the screen, its home variable, the vendor's own
// sign-in and key steps, and the vendor pages they come from.
import type {
  Common_Account,
  Common_AccountClient,
} from "../ipc/wire.generated";

export const accountClients = [
  "claude_code",
  "codex",
  "qwen_code",
  "antigravity",
] as const satisfies readonly Common_AccountClient[];

/**
 * Clients whose launch from adehq applies the account (accounts.md 3.2). None
 * yet: until the core binds an account to a new tab, the screen says a start
 * picks no account rather than name one.
 */
export const accountLaunches: ReadonlySet<Common_AccountClient> = new Set();

/**
 * Variables that outrank a Claude home's own sign-in; removed for a
 * subscription account (accounts.md 1.7).
 */
const claudeCredentialVariables = [
  "ANTHROPIC_AUTH_TOKEN",
  "ANTHROPIC_API_KEY",
  "CLAUDE_CODE_OAUTH_TOKEN",
  "ANTHROPIC_PROFILE",
  "CLAUDE_CODE_USE_BEDROCK",
  "CLAUDE_CODE_USE_VERTEX",
  "CLAUDE_CODE_USE_FOUNDRY",
] as const;

export interface ClientFacts {
  /** The variable that points the client at another home; none for Antigravity. */
  homeVariable: string | null;
  /** The command that starts the vendor's own subscription sign-in (1.8). */
  signIn: string;
  /** The vendor's key setup as a command, where the vendor documents one (1.7). */
  keyCommand: string | null;
  install: string;
  /** The vendor page with the sign-in and key steps. */
  auth: string;
}

export const clientFacts: Record<Common_AccountClient, ClientFacts> = {
  claude_code: {
    homeVariable: "CLAUDE_CONFIG_DIR",
    // Never `--console` (accounts.md 1.8).
    signIn: "claude auth login",
    keyCommand: null,
    install: "https://code.claude.com/docs/en/setup",
    auth: "https://code.claude.com/docs/en/authentication",
  },
  codex: {
    homeVariable: "CODEX_HOME",
    signIn: "codex login",
    keyCommand: "codex login --with-api-key",
    install: "https://learn.chatgpt.com/docs/codex/cli",
    auth: "https://learn.chatgpt.com/docs/auth",
  },
  qwen_code: {
    homeVariable: "QWEN_HOME",
    signIn: "qwen",
    keyCommand: "qwen",
    install: "https://github.com/QwenLM/qwen-code",
    auth: "https://github.com/QwenLM/qwen-code/blob/v0.29.7/docs/users/configuration/auth.md",
  },
  antigravity: {
    homeVariable: null,
    signIn: "agy",
    keyCommand: null,
    install: "https://antigravity.google/docs/install",
    auth: "https://antigravity.google/docs/install",
  },
};

/** A word for the shell: kept as is when safe, else in single quotes. */
function quote(word: string): string {
  return /^[\w@%+=:,./-]+$/.test(word)
    ? word
    : `'${word.replaceAll("'", `'\\''`)}'`;
}

/**
 * A vendor command run against the account's home, whatever the owner's
 * shell exports: the home variable set for a home elsewhere and removed for
 * the client's default home, as a launch does (accounts.md 3.2), and for a
 * Claude subscription the variables of 1.7 removed too. `env` keeps it one
 * line in bash, zsh and fish alike.
 */
export function inHome(account: Common_Account, command: string): string {
  const variable = clientFacts[account.client].homeVariable;
  if (!variable) return command;
  const removed: string[] =
    account.client === "claude_code" && account.kind === "subscription"
      ? [...claudeCredentialVariables]
      : [];
  const words = ["env"];
  if (account.home.location === "client_default") removed.unshift(variable);
  for (const name of removed) words.push("-u", name);
  if (account.home.location !== "client_default")
    words.push(
      `${variable}=${quote(account.home.canonical_path ?? account.home.path)}`,
    );
  return `${words.join(" ")} ${command}`;
}

/** Accounts of one client, the default first, then by name. */
export function clientAccounts(
  accounts: readonly Common_Account[],
  client: Common_AccountClient,
): Common_Account[] {
  return accounts
    .filter((account) => account.client === client)
    .sort(
      (a, b) =>
        Number(b.is_default) - Number(a.is_default) ||
        a.label.localeCompare(b.label, "ru") ||
        (a.id < b.id ? -1 : 1),
    );
}
