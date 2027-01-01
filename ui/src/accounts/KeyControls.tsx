import { Show, createEffect, createSignal } from "solid-js";
import { dropRepeatedEnter } from "../actions/keys";
import { ErrorMessage, Progress, createAction } from "../core/parts";
import type { CoreActions } from "../data/projects-source";
import { CoreError, prepareOperation } from "../ipc/client";
import type { Result } from "../ipc/wire";
import type { Common_Account, Common_AccountKey } from "../ipc/wire.generated";
import { strings } from "../strings";
import {
  AddKey,
  KeyCleanupNotice,
  KeyFacts,
  keyVendorInfo,
  type KeyClient,
} from "./AddKey";
import { accountErrorText, keyErrorText } from "./errors";

const text = strings.accounts.keys;

export function KeyControls(props: {
  core: CoreActions;
  client: KeyClient;
  account: Common_Account;
  onChanged: () => void;
  ref?: (element: HTMLElement) => void;
}) {
  const vendor = keyVendorInfo[props.client];
  const spendingOff = () => {
    const spending = props.account.spending;
    if (spending?.replaced) return strings.core.unusable.key_spending_replaced;
    if (spending?.restored) return strings.core.unusable.key_spending_restored;
    return text.spendingOff;
  };
  const action = createAction(props.core);
  const [replace, setReplace] = createSignal(false);
  const [confirmRemove, setConfirmRemove] = createSignal(false);
  const [removing, setRemoving] = createSignal(false);
  const [checked, setChecked] = createSignal<Common_AccountKey>();
  const [waitingForUnlock, setWaitingForUnlock] = createSignal(false);
  const [refreshing, setRefreshing] = createSignal(false);
  createEffect(
    () => props.account.key?.previous_key_use?.until,
    (until) => {
      const remaining = until ? Date.parse(until) - Date.now() : 0;
      setRefreshing(remaining > 0);
      if (!(remaining > 0)) return;
      const timer = setTimeout(() => setRefreshing(false), remaining);
      return () => clearTimeout(timer);
    },
  );
  const previousKeyInUse = () =>
    refreshing() &&
    props.account.key?.previous_key_use?.terminals.some((entry) => {
      const terminal = props.core.terminal(entry.terminal_id);
      return (
        terminal?.state === "running" &&
        terminal.generation === entry.generation
      );
    });
  const retry = () => {
    const error = action.error();
    return (
      error instanceof CoreError &&
      error.payload.details.reason === "store_locked"
    );
  };

  const [catalogue, setCatalogue] =
    createSignal<Result<"account.model_options">>();

  createEffect(
    () => {
      const connected = props.core.terminalClient();
      const account = props.account;
      return connected && account.key?.state === "stored"
        ? { connected, id: account.id, checkedAt: account.key.checked_at }
        : undefined;
    },
    (source) => {
      setCatalogue(undefined);
      if (!source) return;
      let cancelled = false;
      void source.connected
        .request("account.model_options", {
          client: props.client,
          account_id: source.id,
        })
        .then(
          (result) => {
            if (!cancelled) setCatalogue(result);
          },
          () => {},
        );
      return () => {
        cancelled = true;
      };
    },
  );

  async function check() {
    const connected = props.core.terminalClient();
    if (!connected || action.running()) return;
    setWaitingForUnlock(props.account.key?.state === "locked" || retry());
    setRemoving(false);
    if (
      await action.run(async () => {
        const result = await connected.request("account.key_check", {
          account_id: props.account.id,
        });
        setChecked(result.key);
      })
    ) {
      props.onChanged();
    }
  }

  function keyStatus(key: Common_AccountKey) {
    if (key.state !== "stored" || (action.running() && !removing())) {
      return text.state[key.state];
    }
    const last = checked();
    const at =
      last?.state === "stored" &&
      last.added_at === key.added_at &&
      Date.parse(last.checked_at) > Date.parse(key.checked_at)
        ? last.checked_at
        : key.checked_at;
    return text.checkedAt(at);
  }

  async function remove() {
    const connected = props.core.terminalClient();
    if (!connected || action.running()) return;
    setWaitingForUnlock(props.account.key?.state === "locked" || retry());
    setRemoving(true);
    const operation = prepareOperation("account.key_remove", {
      account_id: props.account.id,
    });
    if (
      await action.run((track) => {
        track(operation.opId);
        return operation.attempt(connected);
      }, "shown")
    ) {
      setConfirmRemove(false);
      props.onChanged();
    }
  }

  return (
    <Show when={props.account.key}>
      {(key) => (
        <section
          class="account-key-controls"
          aria-label={text.key}
          tabindex={-1}
          ref={(element) => props.ref?.(element)}
          onKeyDown={dropRepeatedEnter}
        >
          <p class="account-key-status" role="status">
            {keyStatus(key())}
          </p>
          <Show when={previousKeyInUse()}>
            <p class="muted account-key-spending-note" role="status">
              {text.previousKeyInUse}
            </p>
          </Show>
          <Show when={key().state === "stored"}>
            <KeyFacts
              client={props.client}
              payerRef={props.account.payer_ref}
              models={
                catalogue()?.catalog?.status === "ready"
                  ? catalogue()?.models
                  : undefined
              }
              modelsUnavailable={catalogue()?.catalog?.error === "unsupported"}
            />
            <Show when={!replace()}>
              <p class="muted account-key-spending-note">{spendingOff()}</p>
            </Show>
          </Show>
          <Show when={!replace() && !confirmRemove()}>
            <div class="core-form-actions">
              <Show when={key().state !== "missing"}>
                <button
                  type="button"
                  disabled={action.running() || !props.core.terminalClient()}
                  onClick={() => void check()}
                >
                  {retry() ? text.retry : text.check}
                </button>
              </Show>
              <button
                type="button"
                disabled={action.running()}
                onClick={() => {
                  action.clear();
                  setReplace(true);
                }}
              >
                {key().state === "missing" ? text.pasteAgain : text.replace}
              </button>
              <Show when={key().state !== "missing"}>
                <button
                  class="quiet"
                  type="button"
                  disabled={action.running()}
                  onClick={() => {
                    action.clear();
                    setConfirmRemove(true);
                  }}
                >
                  {text.remove}
                </button>
              </Show>
            </div>
          </Show>
          <Show when={key().cleanup_pending}>
            <KeyCleanupNotice
              core={props.core}
              client={props.client}
              opId={key().cleanup_op_id}
              locked={key().state === "locked"}
              onChanged={props.onChanged}
            />
          </Show>
          <Show when={replace()}>
            <AddKey
              core={props.core}
              client={props.client}
              accountId={props.account.id}
              checkedAt={key().checked_at}
              storeLocked={key().state === "locked" || retry()}
              cleanupPending={key().cleanup_pending}
              onChanged={props.onChanged}
              onClose={() => setReplace(false)}
            />
          </Show>
          <Show when={confirmRemove()}>
            <form
              class="core-form accounts-form"
              aria-label={text.remove}
              onSubmit={(event) => {
                event.preventDefault();
                void remove();
              }}
            >
              <p>{text.removeNote(vendor.name)}</p>
              <a href={vendor.keys} target="_blank" rel="noreferrer">
                {text.openKeys}
              </a>
              <div class="core-form-actions">
                <button
                  ref={(element) =>
                    queueMicrotask(() => {
                      if (element.isConnected) element.focus();
                    })
                  }
                  type="button"
                  disabled={action.running()}
                  onClick={() => {
                    action.clear();
                    setConfirmRemove(false);
                  }}
                >
                  {text.cancel}
                </button>
                <button
                  type="submit"
                  disabled={action.running() || !props.core.terminalClient()}
                >
                  {retry() ? text.retry : text.remove}
                </button>
              </div>
            </form>
          </Show>
          <Progress
            action={action}
            what={removing() ? text.removing : text.checking}
          />
          <Show when={action.running() && waitingForUnlock()}>
            <p>{text.unlockPrompt}</p>
          </Show>
          <Show when={action.error()}>
            {(error) => (
              <ErrorMessage
                error={error()}
                lineOnly
                texts={(code, details) =>
                  code === "key_unusable"
                    ? keyErrorText(
                        details.reason,
                        removing() ? "remove" : "check",
                        vendor.name,
                      )
                    : accountErrorText(code, details)
                }
              />
            )}
          </Show>
        </section>
      )}
    </Show>
  );
}
