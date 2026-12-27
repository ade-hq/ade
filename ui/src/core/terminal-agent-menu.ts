import { createEffect, createSignal, onCleanup } from "solid-js";
import { clientFacts, reportedKind } from "../accounts/clients";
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
} from "../ipc/wire.generated";
import { strings } from "../strings";
import {
  terminalAgentClients,
  terminalAgentPrograms,
  type TerminalAgentProgram,
} from "../terminal/agents";
import { accountCostHint } from "./launch-account";

type Detection = Result<"account.detect">["clients"];
type Picked = {
  start: Start;
  account?: Common_Account;
};

export type TerminalAgentChoice = {
  state: "checking" | "unavailable" | "setup" | "ready";
  hint: string;
  account?: Common_Account;
  cost?: string;
  confirmKey?: boolean;
};

const text = strings.terminal;

export function terminalAgentPayment(account: Common_Account) {
  const confirmKey = reportedKind(account.sign_in) === "api_key";
  const cost = confirmKey
    ? strings.core.launchAccount.paidStart
    : (accountCostHint(account) ??
      (!clientFacts[account.client].payerShown
        ? strings.core.launchAccount.maybePaidStart
        : undefined));
  return { cost, confirmKey };
}

/** Read while the terminal pane is active. Opening the menu uses that answer. */
export function createTerminalAgentMenu(
  client: () => CoreClient | undefined,
  accounts: () => AccountActions | null,
  project: () => string,
  shown: () => boolean,
) {
  const [focus, setFocus] = createSignal(0);
  const [answer, setAnswer] = createSignal<{
    connection: CoreClient;
    owner: AccountActions;
    project: string;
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
  createEffect(
    () => {
      const owner = shown() && available() ? accounts() : null;
      const id = project();
      return {
        connection: client(),
        owner,
        id,
        accounts: owner?.list(),
        revision: owner?.projectRevision(id),
        installs: owner?.installs(),
        focus: focus(),
      };
    },
    ({ connection, owner, id, accounts, revision }) => {
      if (!connection || !owner || !accounts) return;
      const stamp = {
        connection,
        owner,
        project: id,
        registry: accounts,
        revision,
      };
      let live = true;
      void owner.detect().then(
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
                async (name) => [name, await pick(owner, id, name)] as const,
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
    if (current.found && !info?.installed && !picked?.account)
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
    return terminalAgentPrograms.map((program) => {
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
      ["signed_out", "expired"].includes(start.reason)
    )
      return { state: "unavailable", hint };
    const account = picked?.account;
    if (!account) return { state: "unavailable", hint };
    return {
      state: "ready",
      hint,
      account,
      ...terminalAgentPayment(account),
    };
  }

  return { available, choice, starts };
}

async function pick(
  owner: AccountActions,
  project: string,
  name: Common_AccountClient,
): Promise<Picked> {
  try {
    const { binding, account } = await owner.resolve({
      project_id: project,
      client: name,
    });
    return {
      start: { kind: "account", label: account.label, by: binding.resolved_by },
      account,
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
