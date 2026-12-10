// Where a client has no account and a start cannot use one (accounts.md 2.2):
// the folders the core found that already hold a sign-in, offered before any
// new login, with «Добавить папку» and «Новый аккаунт» always below them: the
// scan is bounded, so the owner can add a folder it missed.
import { Show, createSignal, onSettled } from "solid-js";
import { ClientName } from "../clients/ClientMark";
import { useCore } from "../core/parts";
import type { Result } from "../ipc/wire";
import type { Common_AccountClient } from "../ipc/wire.generated";
import { strings } from "../strings";
import { AddAccount } from "./AddAccount";
import { clientAccounts } from "./clients";
import { userHome } from "./homePath";

export function StartOffer(props: {
  client: Common_AccountClient;
  /** Names the client above the offer, where nothing else on screen does. */
  titled?: boolean;
}) {
  const core = useCore();
  const [detected, setDetected] = createSignal<Result<"account.detect"> | null>(
    null,
  );
  const actions = () => core?.accounts() ?? null;

  function detect() {
    const current = actions();
    if (!current) return;
    // The core reuses its last scan: no new walk for this question.
    current.detect().then(setDetected, () => setDetected(null));
  }
  onSettled(detect);

  return (
    <Show when={core && actions()} keyed>
      {(current) => (
        <Show when={core} keyed>
          {(parts) => (
            <Show
              when={clientAccounts(current.list(), props.client).length === 0}
            >
              <div class="start-offer">
                <Show when={props.titled}>
                  <p class="start-offer-title">
                    <ClientName client={props.client}>
                      {strings.accounts.start.offer(
                        strings.accounts.clients[props.client],
                      )}
                    </ClientName>
                  </p>
                </Show>
                <AddAccount
                  core={parts}
                  actions={current}
                  client={props.client}
                  accounts={clientAccounts(current.list(), props.client)}
                  candidates={
                    detected()?.candidates.filter(
                      (candidate) => candidate.client === props.client,
                    ) ?? []
                  }
                  home={userHome(detected()?.clients)}
                  single={props.client === "antigravity"}
                  onChanged={detect}
                />
              </div>
            </Show>
          )}
        </Show>
      )}
    </Show>
  );
}
