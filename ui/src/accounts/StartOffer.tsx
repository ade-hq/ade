// Where a client has no account and a start cannot use one (accounts.md 2.2):
// the folders the core found that already hold a sign-in, offered before any
// new login. Nothing shows until a folder is found, so a machine with none
// sees the usual «аккаунта нет» line and nothing more.
import { Show, createSignal, onSettled } from "solid-js";
import { useCore } from "../core/parts";
import type { Result } from "../ipc/wire";
import type { Common_AccountClient } from "../ipc/wire.generated";
import { AddAccount } from "./AddAccount";
import { clientAccounts } from "./clients";

export function StartOffer(props: { client: Common_AccountClient }) {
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
                  single={props.client === "antigravity"}
                  onlyWhenFound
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
