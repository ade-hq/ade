import { createEffect, createSignal, onCleanup } from "solid-js";
import {
  refusedStart,
  startHint,
  type Start,
  type StartEntry,
} from "../accounts/StartAccounts";
import type { AccountActions } from "../data/projects-source";
import { CoreError, type CoreClient } from "../ipc/client";
import type { Result } from "../ipc/wire";
import type {
  Common_Account,
  Common_AccountClient,
  Common_AgentLaunchTerms,
  Terminals_Cwd,
} from "../ipc/wire.generated";
import { strings } from "../strings";
import {
  terminalAgentClients,
  terminalAgentPrograms,
  type TerminalAgentProgram,
} from "../terminal/agents";

type Detection = Result<"account.detect">["clients"];
type Picked = {
  start: Start;
  account?: Common_Account;
  terms?: Common_AgentLaunchTerms;
};

export type TerminalAgentChoice = {
  state: "checking" | "unavailable" | "setup" | "ready";
  hint: string;
  account?: Common_Account;
  cost?: string;
  confirmKey?: boolean;
  terms?: Common_AgentLaunchTerms;
  changed?: boolean;
};

const text = strings.terminal;

export function terminalAgentPayment(terms: Common_AgentLaunchTerms) {
  const { paidStart, maybePaidStart, overageStart } =
    strings.core.launchAccount;
  const confirmKey = terms.payer === "key";
  const overage = terms.overage !== "none" ? overageStart : undefined;
  const cost = confirmKey
    ? paidStart
    : terms.payer === "unknown"
      ? [maybePaidStart, overage].filter(Boolean).join(" ")
      : overage;
  return { cost, confirmKey, terms };
}

export function changedAgentTerms(error: unknown, account: string) {
  if (!(error instanceof CoreError) || error.code !== "conflict") return;
  const details = error.payload.details;
  if (
    details.reason !== "agent_launch_terms_changed" ||
    details.account_id !== account
  )
    return;
  const terms = details.terms as Partial<Common_AgentLaunchTerms> | undefined;
  if (
    terms &&
    (terms.payer === "subscription" ||
      terms.payer === "key" ||
      terms.payer === "unknown") &&
    (terms.overage === "none" ||
      terms.overage === "unknown" ||
      terms.overage === "possible")
  ) {
    return terms as Common_AgentLaunchTerms;
  }
}

/** Read while the terminal pane is active. Opening the menu uses that answer. */
export function createTerminalAgentMenu(
  client: () => CoreClient | undefined,
  accounts: () => AccountActions | null,
  project: () => string,
  worktree: () => string,
  shown: () => boolean,
) {
  const [focus, setFocus] = createSignal(0);
  const [versionUpdate, setVersionUpdate] = createSignal(0);
  const [answer, setAnswer] = createSignal<{
    connection: CoreClient;
    owner: AccountActions;
    project: string;
    worktree: string;
    focus: number;
    registry: readonly Common_Account[];
    revision: unknown;
    found?: Detection;
    picked: ReadonlyMap<Common_AccountClient, Picked>;
  }>();
  const focused = () => setFocus((count) => count + 1);
  window.addEventListener("focus", focused);
  onCleanup(() => window.removeEventListener("focus", focused));

  const available = () =>
    !!client()?.welcome.features.includes("terminal_agent_launch");
  createEffect(client, (connection) => {
    if (!connection) return;
    return connection.onEvent((event) => {
      if (
        event.t === "evt" &&
        event.name === "account.client_version.updated"
      ) {
        if (
          event.data.client === "open_code2" ||
          event.data.client === "antigravity"
        )
          setVersionUpdate((value) => value + 1);
      }
    });
  });
  createEffect(
    () => {
      const owner = shown() && available() ? accounts() : null;
      const id = project();
      return {
        connection: client(),
        owner,
        id,
        worktree: worktree(),
        accounts: owner?.list(),
        revision: owner?.projectRevision(id),
        installs: owner?.installs(),
        focus: focus(),
        versionUpdate: versionUpdate(),
      };
    },
    ({ connection, owner, id, accounts, revision, worktree, focus }) => {
      if (!connection || !owner || !accounts) return;
      const stamp = {
        connection,
        owner,
        project: id,
        worktree,
        focus,
        registry: accounts,
        revision,
      };
      let live = true;
      const cwd: Terminals_Cwd = worktree
        ? { kind: "worktree", worktree_id: worktree }
        : { kind: "project", project_id: id };
      void connection.request("account.detect", { launch_versions: true }).then(
        async ({ clients }) => {
          if (!live) return;
          const installed = new Set(
            clients.filter((info) => info.installed).map((info) => info.client),
          );
          const choices = await Promise.all(
            terminalAgentPrograms
              .map((program) => terminalAgentClients[program])
              .filter((name) => installed.has(name) || name === "codex")
              .map(
                async (name) =>
                  [name, await pick(connection, owner, id, name, cwd)] as const,
              ),
          );
          if (live)
            setAnswer({
              ...stamp,
              found: clients,
              picked: new Map(choices),
            });
        },
        () => {
          if (live) setAnswer({ ...stamp, picked: new Map() });
        },
      );
      return () => {
        live = false;
      };
    },
  );

  const currentAnswer = () => {
    const current = answer();
    return current &&
      current.connection === client() &&
      current.owner === accounts() &&
      current.project === project() &&
      current.worktree === worktree() &&
      current.focus === focus() &&
      current.registry === current.owner.list() &&
      current.revision === current.owner.projectRevision(current.project)
      ? current
      : undefined;
  };

  const startOf = (
    current: NonNullable<ReturnType<typeof currentAnswer>>,
    name: Common_AccountClient,
  ): Start => {
    const info = current.found?.find((entry) => entry.client === name);
    const picked = current.picked.get(name);
    if (current.found && !info?.installed && picked?.start.kind !== "account")
      return { kind: "notInstalled" };
    const start = picked?.start;
    if (
      start?.kind === "unusable" &&
      (name === "open_code2" ||
        !["signed_out", "expired"].includes(start.reason))
    ) {
      return { ...start, kind: "held" };
    }
    return start ?? { kind: "failed" };
  };

  const starts = (): readonly StartEntry[] | null => {
    const current = currentAnswer();
    if (!current) return null;
    return (["claude", "codex"] as const).map((program) => {
      const client = terminalAgentClients[program];
      return { client, start: startOf(current, client) };
    });
  };

  function choice(program: TerminalAgentProgram): TerminalAgentChoice {
    const name = terminalAgentClients[program];
    const current = currentAnswer();
    if (!current)
      return { state: "checking", hint: text.checkingAgentPrograms };
    if (!current.found)
      return { state: "unavailable", hint: text.agentProgramsFailed };
    const info = current.found.find((entry) => entry.client === name);
    if (info?.launch_available === false)
      return { state: "unavailable", hint: strings.accounts.openCode2Pending };
    if (
      info?.launch_version_status &&
      info.launch_version_status !== "supported"
    ) {
      const versions = info.local_server?.versions;
      const hint =
        info.launch_version_status === "checking"
          ? text.checkingOpenCodeVersion
          : info.version && versions
            ? text.unsupportedOpenCodeVersion(info.version, versions)
            : versions
              ? text.unknownOpenCodeVersion(versions)
              : strings.accounts.openCode2Pending;
      return { state: "unavailable", hint };
    }
    const picked = current.picked.get(name);
    const start = startOf(current, name);
    const hint = startHint(name, start);
    if (start.kind === "none")
      return name === "open_code2"
        ? { state: "setup", hint: text.addAgentAccount }
        : { state: "ready", hint };
    if (start.kind === "unusable") return { state: "ready", hint };
    if (
      start.kind === "held" &&
      [
        "signed_out",
        "expired",
        "home_missing",
        "home_changed",
        "own_home",
      ].includes(start.reason)
    )
      return { state: "unavailable", hint };
    const account = picked?.account;
    if (!account) return { state: "unavailable", hint };
    return {
      state: "ready",
      hint,
      account,
      ...(picked?.terms ? terminalAgentPayment(picked.terms) : {}),
    };
  }

  return { available, choice, starts };
}

async function pick(
  connection: CoreClient,
  owner: AccountActions,
  project: string,
  name: Common_AccountClient,
  cwd: Terminals_Cwd,
): Promise<Picked> {
  try {
    const {
      binding,
      account,
      terminal_terms: terms,
    } = await connection.request("account.resolve", {
      project_id: project,
      client: name,
      terminal_cwd: cwd,
    });
    return {
      start: { kind: "account", label: account.label, by: binding.resolved_by },
      account,
      terms,
    };
  } catch (error) {
    const start = refusedStart(owner, error);
    const id = error instanceof CoreError && error.payload.details.account_id;
    const account = owner
      .list()
      .find((row) => row.client === name && row.id === id);
    return { start, account };
  }
}
