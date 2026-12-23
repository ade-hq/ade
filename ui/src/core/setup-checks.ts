import { CoreError, type CoreClient } from "../ipc/client";
import { offersAccounts } from "../ipc/store";
import type {
  Common_AccountClientInfo,
  Common_EnvInfo,
  Common_GitInfo,
  Common_Grant,
} from "../ipc/wire.generated";

export type SetupPlatform = "linux" | "macos" | "windows" | "other";
export type SetupResult = "ready" | "missing" | "unavailable" | "unknown";
/** `cannotStart`: a client's program is there, and no client starts. */
export type SetupClientResult = SetupResult | "cannotStart";
export type SetupGitResult =
  SetupResult | "reportedReady" | "reportedUnavailable";
type SetupRead = "core.status" | "account.detect" | "account.list";
type SetupOperation = SetupRead | "core.reload_environment";

export function setupPlatform(userAgent: string): SetupPlatform {
  if (/Android|iPhone|iPad|iPod/.test(userAgent)) return "other";
  if (/Windows/.test(userAgent)) return "windows";
  if (/Macintosh|Mac OS X/.test(userAgent)) return "macos";
  return /Linux/.test(userAgent) ? "linux" : "other";
}

export function hasSetupGrant(
  grants: readonly Common_Grant[],
  op: SetupOperation,
) {
  return grants.some(
    ({ scope, ops }) =>
      scope.kind === "all" && (ops.includes("*") || ops.includes(op)),
  );
}

export function canRefreshSetup(client: CoreClient, desktop: boolean) {
  const { grants, principal } = client.welcome;
  return (
    desktop &&
    principal.kind === "owner" &&
    principal.via === "peer" &&
    hasSetupGrant(grants, "core.reload_environment") &&
    hasSetupGrant(grants, "core.status")
  );
}

export function reportedGit(
  git: Common_GitInfo | undefined,
  platform: SetupPlatform,
): SetupGitResult {
  if (typeof git?.available !== "boolean") return "unknown";
  if (platform === "windows" && !git.available) return "unavailable";
  return git.available ? "reportedReady" : "reportedUnavailable";
}

export function clientResult(
  clients: readonly (Pick<
    Common_AccountClientInfo,
    "installed" | "launch_available"
  > &
    Partial<Pick<Common_AccountClientInfo, "program">>)[],
): SetupClientResult {
  const launchable = clients.filter(
    (client) => client.launch_available !== false,
  );
  if (launchable.some((client) => client.installed)) return "ready";
  if (launchable.some((client) => client.program)) return "cannotStart";
  if (launchable.length > 0) return "missing";
  return clients.length > 0 ? "unavailable" : "unknown";
}

/** A client's program on the core's computer. */
export interface FoundProgram {
  client: Common_AccountClientInfo["client"];
  path: string;
  /** False for a program that is there and cannot start (accounts.md 2.1). */
  starts: boolean;
}

/** The program ADE picked for each client, and those it found but cannot start. */
export function foundPrograms(
  clients: readonly Pick<
    Common_AccountClientInfo,
    "client" | "installed" | "program"
  >[],
): FoundProgram[] {
  return clients.flatMap(({ client, installed, program }) =>
    program ? [{ client, path: program, starts: installed }] : [],
  );
}

function readFailure(error: unknown): SetupResult {
  return error instanceof CoreError &&
    (error.code === "permission_denied" ||
      error.code === "unsupported" ||
      error.code === "unknown_op")
    ? "unavailable"
    : "unknown";
}

export function refreshedGit(
  git: Common_GitInfo | undefined,
  prior: Common_EnvInfo | undefined,
  refreshed: Common_EnvInfo | undefined,
  reported: Common_EnvInfo | undefined,
): SetupResult {
  // The supervisor joins typed warnings into a string. On Linux and macOS
  // only ProbeNoise can accompany a successful LoginShell environment.
  const profileOutput =
    refreshed?.source === "login_shell" &&
    refreshed.warning === "The login-shell profile wrote output";
  if (
    !refreshed ||
    !reported ||
    (refreshed.source !== "login_shell" &&
      refreshed.source !== "user_profile_block") ||
    (refreshed.warning !== null && !profileOutput) ||
    !(Date.parse(refreshed.read_at) > Date.parse(prior?.read_at ?? "")) ||
    reported.read_at !== refreshed.read_at ||
    reported.source !== refreshed.source ||
    reported.warning !== refreshed.warning ||
    typeof git?.available !== "boolean"
  )
    return "unknown";
  // The core also reports false when execution of the resolved Git fails.
  return git.available ? "ready" : "unavailable";
}

export function setupReads(
  client: CoreClient,
  platform: SetupPlatform,
  desktop: boolean,
  refreshRequested: boolean,
  current: () => boolean,
) {
  type AccountRead = Exclude<SetupRead, "core.status">;
  const { grants } = client.welcome;
  function accountRead<T extends SetupClientResult>(
    op: AccountRead,
    read: () => Promise<T>,
  ): Promise<T | SetupResult> {
    if (!offersAccounts(client) || !hasSetupGrant(grants, op))
      return Promise.resolve("unavailable");
    return read().catch(readFailure);
  }

  const refresh =
    refreshRequested && canRefreshSetup(client, desktop)
      ? (async () => {
          const before = await client.request("core.status", {});
          if (!current() || before.core.state !== "ready")
            return "unknown" as const;
          const { environment } = await client.request(
            "core.reload_environment",
            {},
          );
          if (!current()) return "unknown" as const;
          const after = await client.request("core.status", {});
          if (
            after.core.instance_id !== before.core.instance_id ||
            after.core.state !== "ready"
          )
            return "unknown" as const;
          return refreshedGit(
            after.git,
            before.environment,
            environment,
            after.environment,
          );
        })()
      : undefined;

  async function git(): Promise<SetupGitResult> {
    if (!hasSetupGrant(grants, "core.status")) return "unavailable";
    try {
      if (refresh) {
        return await refresh;
      }
      const result = await client.request("core.status", {});
      return reportedGit(result.git, platform);
    } catch (error) {
      return readFailure(error);
    }
  }

  let programs: FoundProgram[] = [];
  const clients = accountRead("account.detect", async () => {
    if (refresh) {
      if ((await refresh) === "unknown" || !current()) return "unknown";
    }
    const detected = await client.request("account.detect", { rescan: true });
    programs = foundPrograms(detected.clients);
    return clientResult(detected.clients);
  });

  return {
    git: git(),
    clients,
    programs: clients.then(() => programs),
    accounts: accountRead("account.list", async () => {
      const { accounts } = await client.request("account.list", {});
      return accounts.length ? "ready" : "missing";
    }),
  };
}
