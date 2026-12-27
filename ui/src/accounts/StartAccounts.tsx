// Beside the project's start buttons, per client: the account a new tab gets
// (accounts.md 3.1 and 3.3: `terminal.create` resolves each client's account
// as `account.resolve` does, and skips one it picked itself that cannot be
// used). A client whose program is missing cannot be started by its button:
// the core resolves the program before any binding. And each tab's own
// bindings, which the core applied.
import { For, Show, createEffect, createSignal, onCleanup } from "solid-js";
import { ClientMark, ClientName } from "../clients/ClientMark";
import { createKept, sameStamp } from "../data/kept";
import type { AccountActions } from "../data/projects-source";
import { notConnected } from "../data/start-reason";
import { CoreError } from "../ipc/client";
import { agentPrograms, agents } from "../terminal/agents";
import { choiceReason } from "../core/launch-account";
import type {
  Common_AccountBinding,
  Common_AccountClient,
  Common_Terminal,
} from "../ipc/wire.generated";
import { MoreMenu } from "../shell/MoreMenu";
import { strings } from "../strings";
import { KeyIcon } from "../team/icons";
import { NoAccount } from "./NoAccount";
import { clientFacts } from "./clients";
import "./accounts.css";

const text = strings.accounts;

export type Start =
  | { kind: "account"; label: string; by: Common_AccountBinding["resolved_by"] }
  | { kind: "none" }
  | { kind: "notInstalled" }
  | { kind: "unusable"; label: string; reason: string }
  | { kind: "held"; label: string; reason: string }
  | { kind: "failed" };

export type StartEntry = { client: Common_AccountClient; start: Start };

/** Nobody was asked, there being no connection: the next one asks again. */
export const notAsked: Start = { kind: "failed" };
const allAsked = (entries: readonly StartEntry[]) =>
  entries.every((entry) => entry.start !== notAsked);

/** What each project last got, so a later visit shows it before it asks. */
const keptStarts = createKept<readonly StartEntry[]>();

function labelOf(actions: Pick<AccountActions, "list">, id: unknown): string {
  return (
    actions.list().find((account) => account.id === id)?.label ??
    text.start.unknownAccount
  );
}

/** Why `account.resolve` named no account. */
export function refusedStart(
  actions: Pick<AccountActions, "list">,
  error: unknown,
): Start {
  if (error instanceof CoreError && error.code === "no_account")
    return { kind: "none" };
  if (error instanceof CoreError && error.code === "account_unusable") {
    const { account_id, reason } = error.payload.details;
    if (reason === "client_not_installed") return { kind: "notInstalled" };
    return {
      kind: "unusable",
      label: labelOf(actions, account_id),
      reason: typeof reason === "string" ? reason : "",
    };
  }
  return notConnected(error) ? notAsked : { kind: "failed" };
}

async function resolve(
  actions: AccountActions,
  client: Common_AccountClient,
  projectId: string,
): Promise<Start> {
  try {
    const { account, binding } = await actions.resolve({
      client,
      project_id: projectId,
    });
    return { kind: "account", label: account.label, by: binding.resolved_by };
  } catch (error) {
    return refusedStart(actions, error);
  }
}

/** What the project's start list last read, while the accounts are unchanged. */
export function keptStartsOf(
  actions: AccountActions,
  projectId: string,
): readonly StartEntry[] | null {
  return (
    keptStarts.read(actions, projectId, [
      actions.list(),
      actions.projectRevision(projectId),
    ]) ?? null
  );
}

/**
 * Per client, what a new tab of the project gets, read now (the palette,
 * ADE-281) and kept, so the project's start list shows the same answer.
 */
export async function readStarts(
  actions: AccountActions,
  projectId: string,
  clients: readonly Common_AccountClient[],
): Promise<readonly StartEntry[]> {
  const stamp = [actions.list(), actions.projectRevision(projectId)] as const;
  const entries = await Promise.all(
    clients.map(async (client) => ({
      client,
      start: await resolve(actions, client, projectId),
    })),
  );
  if (allAsked(entries)) keptStarts.write(actions, projectId, stamp, entries);
  return entries;
}

/**
 * Per client, what a new tab of the project gets, asked while `shown`. The
 * core looks for each client's program on every request, and the owner may
 * install or remove one at any time, so the answer is asked again whenever
 * the block is shown, the window gets focus, or an account changes.
 */
export function createStarts(
  actions: () => AccountActions | null,
  projectId: () => string,
  clients:
    readonly Common_AccountClient[] | (() => readonly Common_AccountClient[]),
  shown: () => boolean,
) {
  const wanted = () => (typeof clients === "function" ? clients() : clients);
  const [asked, setAsked] = createSignal<{
    stamp: readonly unknown[];
    entries: readonly StartEntry[];
  } | null>(null);
  // What the accounts say now: any accounts event or a new connection's
  // snapshot replaces the list, and a project's change moves its revision.
  const stampOf = (owner: AccountActions) =>
    [owner.list(), owner.projectRevision(projectId())] as const;
  // The answer of this visit, or else the last one kept for the project, but
  // only while the accounts are as they were when it was read: the lines show
  // at once and are corrected when the new answer arrives, and never claim an
  // account the registry no longer gives.
  const starts = (): readonly StartEntry[] | null => {
    const owner = actions();
    if (!owner) return null;
    const stamp = stampOf(owner);
    const current = asked();
    if (current && sameStamp(current.stamp, stamp)) return current.entries;
    // Another form of the project may have kept a client that this one does not ask for.
    const kept = keptStarts.read(owner, projectId(), stamp);
    return kept?.filter((entry) => wanted().includes(entry.client)) ?? null;
  };
  const [focus, setFocus] = createSignal(0);
  const focused = () => setFocus((count) => count + 1);
  window.addEventListener("focus", focused);
  onCleanup(() => window.removeEventListener("focus", focused));

  createEffect(
    () => {
      const current = shown() ? actions() : null;
      return {
        current,
        accounts: current?.list(),
        revision: current?.projectRevision(projectId()),
        project: projectId(),
        focus: focus(),
        clients: wanted(),
      };
    },
    ({ current, accounts, revision, project, clients }) => {
      if (!current) return;
      const stamp = [accounts, revision] as const;
      let live = true;
      void Promise.all(
        clients.map(async (client) => ({
          client,
          start: await resolve(current, client, project),
        })),
      ).then((resolved) => {
        if (!live || !allAsked(resolved)) return;
        keptStarts.write(current, project, stamp, resolved);
        setAsked({ stamp, entries: resolved });
      });
      return () => {
        live = false;
      };
    },
  );

  return {
    starts,
    /** The client's program is missing, so its start button cannot work. */
    notInstalled: (client: Common_AccountClient) =>
      actions() !== null &&
      starts()?.find((entry) => entry.client === client)?.start.kind ===
        "notInstalled",
  };
}

function buttonLabel(client: Common_AccountClient): string {
  const program = agentPrograms.find(
    (candidate) => agents[candidate].client === client,
  );
  return program
    ? strings.shell.palette.actions[agents[program].command]
    : text.clients[client];
}

/** Why the account's start is skipped, in words. */
function unusableReason(client: Common_AccountClient, reason: string): string {
  if (reason === "ceiling_unknown" && !clientFacts[client].useMeasured)
    return strings.accounts.unmeasured.startReason;
  return text.start.reasons[reason] ?? choiceReason(reason, undefined, client);
}

/** What a new tab of the client gets, as one line that names the client. */
export function startLine(client: Common_AccountClient, start: Start): string {
  const name = text.clients[client];
  switch (start.kind) {
    case "account":
      return text.start.account(
        name,
        start.label,
        text.start.resolvedBy[start.by],
      );
    case "none":
      return text.start.none(name);
    case "notInstalled":
      return text.start.notInstalled(name, buttonLabel(client));
    case "unusable":
      return text.start.unusable(
        name,
        start.label,
        unusableReason(client, start.reason),
      );
    case "held":
      return text.start.account(
        name,
        start.label,
        unusableReason(client, start.reason),
      );
    case "failed":
      return text.start.failed(name);
  }
}

/** The hint for a launch option that already shows the program name. */
export function startHint(client: Common_AccountClient, start: Start): string {
  const hint = text.start.hint;
  switch (start.kind) {
    case "account":
      return hint.account(start.label, text.start.resolvedBy[start.by]);
    case "unusable":
      return hint.unusable(start.label, unusableReason(client, start.reason));
    case "held":
      return hint.account(start.label, unusableReason(client, start.reason));
    case "none":
    case "notInstalled":
    case "failed":
      return hint[start.kind];
  }
}

export function StartAccounts(props: {
  starts: readonly StartEntry[] | null;
  /** The id of a client's line, which its start button refers to. */
  lineId: (client: Common_AccountClient) => string;
}) {
  const line = startLine;

  return (
    <Show when={props.starts}>
      {(list) => (
        <ul class="start-accounts" aria-label={text.start.title}>
          <For each={list()}>
            {(entry) => (
              <li id={props.lineId(entry.client)}>
                <ClientMark client={entry.client} />
                {line(entry.client, entry.start)}
              </li>
            )}
          </For>
        </ul>
      )}
    </Show>
  );
}

/** One line and a link to the accounts for each client with no account. */
export function StartOffers(props: { starts: readonly StartEntry[] | null }) {
  return (
    <For
      each={(props.starts ?? []).filter((entry) => entry.start.kind === "none")}
      keyed={(entry) => entry.client}
    >
      {(entry) => <NoAccount client={entry().client} />}
    </For>
  );
}

export function TabAccounts(props: {
  actions: AccountActions;
  terminal: Common_Terminal;
}) {
  const entries = () =>
    (props.terminal.accounts ?? []).map((binding) => ({
      client: binding.client,
      text: text.tabEntry(
        text.clients[binding.client],
        labelOf(props.actions, binding.account_id),
      ),
    }));
  // The line reads as text.tab of the joined entries; each entry carries its mark.
  return (
    <Show when={entries().length > 0}>
      <p class="tab-accounts">
        {text.tab("")}
        <For each={entries()}>
          {(entry, index) => (
            <>
              {index() > 0 ? ", " : ""}
              <ClientName client={entry.client}>{entry.text}</ClientName>
            </>
          )}
        </For>
      </p>
    </Show>
  );
}

/**
 * A terminal's accounts behind a small control in its header: the
 * marks of the clients it carries, then, opened, the bindings and for each
 * other client what it runs without and why a new tab would differ.
 */
export function TabAccountsMenu(props: {
  actions: AccountActions;
  terminal: Common_Terminal;
  /** What a new tab gets now, per client. */
  starts: readonly StartEntry[] | null;
  clients: readonly Common_AccountClient[];
}) {
  const bound = () => props.terminal.accounts ?? [];
  const others = () =>
    props.clients.filter(
      (client) => !bound().some((binding) => binding.client === client),
    );
  const without = (client: Common_AccountClient) => {
    const name = text.clients[client];
    const start = props.starts?.find((entry) => entry.client === client)?.start;
    if (start?.kind === "unusable")
      return text.tabSkipped(
        name,
        start.label,
        unusableReason(client, start.reason),
      );
    if (start?.kind === "account") return text.tabLater(name, start.label);
    return text.tabNone(name);
  };
  return (
    <MoreMenu
      label={text.tabTitle}
      class="tab-accounts-menu"
      toggle={
        <>
          <For each={bound()}>
            {(binding) => <ClientMark client={binding.client} />}
          </For>
          <Show when={!bound().length}>
            <KeyIcon />
          </Show>
          <span class="tab-accounts-label">{text.tabToggle}</span>
        </>
      }
    >
      <div class="tab-accounts-list">
        <TabAccounts actions={props.actions} terminal={props.terminal} />
        <For each={others()}>
          {(client) => (
            <p class="tab-accounts-without">
              <ClientMark client={client} />
              {without(client)}
            </p>
          )}
        </For>
      </div>
    </MoreMenu>
  );
}
