// Beside the project's start buttons, per client: the account a start uses
// (accounts.md 3.1, `account.resolve`) where the core applies it to the
// launch, else that a start picks no account yet. And each tab's own
// bindings (3.3).
import { For, Show, createEffect, createSignal } from "solid-js";
import type { AccountActions } from "../data/projects-source";
import { CoreError } from "../ipc/client";
import type {
  Common_AccountBinding,
  Common_AccountClient,
  Common_Terminal,
} from "../ipc/wire.generated";
import { strings } from "../strings";
import { accountLaunches } from "./clients";
import "./accounts.css";

const text = strings.accounts;

type Start =
  | { kind: "notYet" }
  | { kind: "account"; label: string; by: Common_AccountBinding["resolved_by"] }
  | { kind: "none" }
  | { kind: "unusable"; label: string; reason: string }
  | { kind: "failed" };

function labelOf(actions: AccountActions, id: unknown): string {
  return (
    actions.list().find((account) => account.id === id)?.label ??
    text.start.unknownAccount
  );
}

async function resolve(
  actions: AccountActions,
  client: Common_AccountClient,
  projectId: string,
): Promise<Start> {
  if (!accountLaunches.has(client)) return { kind: "notYet" };
  try {
    const { account, binding } = await actions.resolve({
      client,
      project_id: projectId,
    });
    return { kind: "account", label: account.label, by: binding.resolved_by };
  } catch (error) {
    if (error instanceof CoreError && error.code === "no_account")
      return { kind: "none" };
    if (error instanceof CoreError && error.code === "account_unusable") {
      const { account_id, reason } = error.payload.details;
      return {
        kind: "unusable",
        label: labelOf(actions, account_id),
        reason: typeof reason === "string" ? reason : "",
      };
    }
    return { kind: "failed" };
  }
}

export function StartAccounts(props: {
  actions: AccountActions;
  projectId: string;
  clients: readonly Common_AccountClient[];
}) {
  const [starts, setStarts] = createSignal<
    readonly { client: Common_AccountClient; start: Start }[] | null
  >(null);

  // Again whenever an account changes: a new default, a removal, a sign-in.
  createEffect(
    () => ({
      accounts: props.actions.list(),
      project: props.projectId,
      clients: props.clients,
    }),
    ({ project, clients }) => {
      let current = true;
      void Promise.all(
        clients.map(async (client) => ({
          client,
          start: await resolve(props.actions, client, project),
        })),
      ).then((resolved) => {
        if (current) setStarts(resolved);
      });
      return () => {
        current = false;
      };
    },
  );

  const line = (client: Common_AccountClient, start: Start) => {
    const name = text.clients[client];
    switch (start.kind) {
      case "notYet":
        return text.start.notYet(name);
      case "account":
        return text.start.account(
          name,
          start.label,
          text.start.resolvedBy[start.by],
        );
      case "none":
        return text.start.none(name);
      case "unusable":
        return text.start.unusable(
          name,
          start.label,
          text.start.reasons[start.reason] ?? start.reason,
        );
      case "failed":
        return text.start.failed(name);
    }
  };

  return (
    <Show when={starts()}>
      {(list) => (
        <ul class="start-accounts" aria-label={text.start.title}>
          <For each={list()}>
            {(entry) => <li>{line(entry.client, entry.start)}</li>}
          </For>
        </ul>
      )}
    </Show>
  );
}

export function TabAccounts(props: {
  actions: AccountActions;
  terminal: Common_Terminal;
}) {
  const entries = () =>
    (props.terminal.accounts ?? []).map((binding) =>
      text.tabEntry(
        text.clients[binding.client],
        labelOf(props.actions, binding.account_id),
      ),
    );
  return (
    <Show when={entries().length > 0}>
      <p class="tab-accounts">{text.tab(entries().join(", "))}</p>
    </Show>
  );
}
