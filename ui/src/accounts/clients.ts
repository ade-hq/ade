// What the accounts screen knows about each agent client (accounts.md 1.2,
// 1.7, 1.8): its order on the screen, its home variable, the vendor's own
// sign-in and key steps, and the vendor pages they come from.
import type {
  Common_Account,
  Common_AccountClient,
  Common_AccountKind,
  Common_AccountSignIn,
} from "../ipc/wire.generated";

export const accountClients = [
  "claude_code",
  "codex",
  "qwen_code",
  "antigravity",
  "open_code2",
] as const satisfies readonly Common_AccountClient[];

/** The ways of a sign-in that is paid by use, as the clients name them (1.4). */
const keyMethods: readonly string[] = [
  "apiKey",
  "amazonBedrock",
  "api_key",
  "api_key_helper",
  "third_party",
];

/**
 * How an account is paid by what its client reports (accounts.md 1.4). Without
 * an answer it is a subscription, as the form starts.
 */
export const reportedKind = (
  signIn: Pick<Common_AccountSignIn, "method"> | null,
): Common_AccountKind =>
  keyMethods.includes(signIn?.method ?? "") ? "api_key" : "subscription";

/**
 * Whether a stored subscription is signed in with a key, so every use is paid. The core's own rule
 * (`Account::payer`): a way of signing in that adehq does not know counts as paid too.
 */
export function paidByKey(
  account: Pick<Common_Account, "client" | "kind" | "sign_in">,
): boolean {
  const { client, kind, sign_in } = account;
  const free =
    client === "claude_code"
      ? ["claude.ai", "oauth_token", "none"]
      : client === "codex"
        ? ["chatgpt", "none"]
        : undefined;
  if (!free || kind !== "subscription" || sign_in.state === "signed_out")
    return false;
  return sign_in.method != null && !free.includes(sign_in.method);
}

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
  /** Environment assignments relative to the account root, in display order. */
  homeVariables: readonly { name: string; path: string }[];
  /** The command that starts the vendor's own subscription sign-in (1.8). */
  signIn: string;
  /** The vendor's key setup as a command, where the vendor documents one (1.7). */
  keyCommand: string | null;
  install: string;
  /** The vendor page with the sign-in and key steps. */
  auth: string;
  /** adehq can tell how much of a subscription is used (accounts.md 4.4). */
  useMeasured: boolean;
  /** Something can show adehq who pays for a session. Else no plan takes the account (3.4). */
  payerShown: boolean;
}

export const clientFacts: Record<Common_AccountClient, ClientFacts> = {
  claude_code: {
    homeVariables: [{ name: "CLAUDE_CONFIG_DIR", path: "" }],
    // Never `--console` (accounts.md 1.8).
    signIn: "claude auth login",
    keyCommand: null,
    install: "https://code.claude.com/docs/en/setup",
    auth: "https://code.claude.com/docs/en/authentication",
    useMeasured: true,
    payerShown: true,
  },
  codex: {
    homeVariables: [{ name: "CODEX_HOME", path: "" }],
    signIn: "codex login",
    keyCommand: "codex login --with-api-key",
    install: "https://learn.chatgpt.com/docs/codex/cli",
    auth: "https://learn.chatgpt.com/docs/auth",
    useMeasured: true,
    payerShown: true,
  },
  qwen_code: {
    homeVariables: [{ name: "QWEN_HOME", path: "" }],
    signIn: "qwen",
    keyCommand: "qwen",
    install: "https://github.com/QwenLM/qwen-code",
    auth: "https://github.com/QwenLM/qwen-code/blob/v0.29.7/docs/users/configuration/auth.md",
    useMeasured: false,
    payerShown: true,
  },
  antigravity: {
    homeVariables: [],
    signIn: "agy",
    keyCommand: null,
    install: "https://antigravity.google/docs/install",
    auth: "https://antigravity.google/docs/install",
    useMeasured: true,
    payerShown: false,
  },
  open_code2: {
    homeVariables: [
      { name: "XDG_CONFIG_HOME", path: "config" },
      { name: "XDG_DATA_HOME", path: "data" },
      { name: "XDG_CACHE_HOME", path: "cache" },
      { name: "XDG_STATE_HOME", path: "state" },
    ],
    // One command for both: the person chooses the provider in it.
    signIn: "opencode --standalone auth login",
    keyCommand: "opencode --standalone auth login",
    install: "https://opencode.ai/docs/",
    auth: "https://opencode.ai/docs/console/",
    useMeasured: false,
    payerShown: false,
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
  const variables = clientFacts[account.client].homeVariables;
  if (variables.length === 0) return command;
  const removed: string[] =
    account.client === "claude_code" && account.kind === "subscription"
      ? [...claudeCredentialVariables]
      : [];
  const words = ["env"];
  const defaultHome = account.home.location === "client_default";
  if (defaultHome) removed.unshift(...variables.map(({ name }) => name));
  for (const name of removed) words.push("-u", name);
  if (!defaultHome) {
    const root = account.home.canonical_path ?? account.home.path;
    for (const { name, path } of variables)
      words.push(`${name}=${quote(path ? `${root}/${path}` : root)}`);
  }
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
