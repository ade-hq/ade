import {
  For,
  Match,
  Show,
  Switch,
  createEffect,
  createSignal,
  onCleanup,
  onSettled,
} from "solid-js";
import { dropRepeatedEnter } from "../actions/keys";
import { createAction } from "../core/parts";
import type { CoreActions } from "../data/projects-source";
import { CoreError } from "../ipc/client";
import type { Result } from "../ipc/wire";
import { strings } from "../strings";
import { keyErrorText } from "./errors";
import { createKeySubmission } from "./key-submission";

const text = strings.accounts.keys;
export const keyVendorInfo = {
  claude_code: {
    name: "Anthropic",
    keys: "https://platform.claude.com/settings/keys",
    balance: "https://platform.claude.com/settings/billing",
  },
  codex: {
    name: "OpenAI",
    keys: "https://platform.openai.com/api-keys",
    balance:
      "https://platform.openai.com/settings/organization/billing/overview",
  },
};

export type KeyClient = keyof typeof keyVendorInfo;
type KeyModel = Result<"account.key_add">["models"][number];
type Answer = Result<"account.key_add">;

export function KeyCleanupNotice(props: {
  core: CoreActions;
  client?: KeyClient;
  opId?: string;
  adding?: boolean;
  locked?: boolean;
  onChanged: () => void;
}) {
  const action = createAction(props.core);
  const vendor = () => props.client && keyVendorInfo[props.client];
  const [unlocking, setUnlocking] = createSignal(false);
  const failure = () => {
    const cause = action.error();
    return cause instanceof CoreError
      ? cause.payload.details.reason
      : undefined;
  };

  async function retry() {
    const connected = props.core.terminalClient();
    const opId = props.opId;
    if (!connected || !opId || action.running()) return;
    setUnlocking(props.locked || failure() === "store_locked");
    if (
      await action.run(() =>
        connected.request("account.key_cleanup", { op_id: opId }),
      )
    ) {
      props.onChanged();
    }
  }

  return (
    <div class="accounts-note" onKeyDown={dropRepeatedEnter}>
      <p role="status">
        {props.adding ? text.pendingAddCleanup : text.pendingReplacement}
      </p>
      <Show when={action.error()}>
        <p role="alert">
          {keyErrorText(failure(), "remove", vendor()?.name ?? "")}
        </p>
      </Show>
      <Show when={action.running() && unlocking()}>
        <p role="status">{text.unlockPrompt}</p>
      </Show>
      <div class="core-form-actions">
        <Show when={props.opId}>
          <button
            type="button"
            disabled={action.running() || !props.core.terminalClient()}
            onClick={() => void retry()}
          >
            {text.retryCleanup}
          </button>
        </Show>
        <Show when={vendor()}>
          {(provider) => (
            <a href={provider().keys} target="_blank" rel="noreferrer">
              {props.adding
                ? text.revokeKey(provider().name)
                : text.revokePreviousKey(provider().name)}
            </a>
          )}
        </Show>
      </div>
    </div>
  );
}

export function KeyFacts(props: {
  client: KeyClient;
  payerRef?: string;
  models?: readonly KeyModel[];
  modelsUnavailable?: boolean;
}) {
  const vendor = keyVendorInfo[props.client];
  return (
    <dl class="account-facts">
      <div>
        <dt>{text.payer}</dt>
        <dd>
          <Show when={props.payerRef} fallback={text.apiPayer(vendor.name)}>
            {(ref) => text.namedPayer(vendor.name, ref())}
          </Show>
        </dd>
      </div>
      <div>
        <dt>{text.subscription}</dt>
        <dd>{text.unused}</dd>
      </div>
      <div>
        <dt>{text.balance}</dt>
        <dd>
          <span>{text.balanceUnavailable(vendor.name)}</span>
          <a href={vendor.balance} target="_blank" rel="noreferrer">
            {text.seeBalance}
          </a>
        </dd>
      </div>
      <Show
        when={props.modelsUnavailable}
        fallback={
          <Show when={props.models}>
            {(models) => (
              <div>
                <dt>{text.models}</dt>
                <dd>
                  <span>{text.listedModels(models().length, vendor.name)}</span>
                  <Show when={models().length > 0}>
                    <details>
                      <summary>{text.showModels}</summary>
                      <ul>
                        <For each={models()}>
                          {(model) => <li>{model.display_name ?? model.id}</li>}
                        </For>
                      </ul>
                    </details>
                  </Show>
                </dd>
              </div>
            )}
          </Show>
        }
      >
        <div>
          <dt>{text.models}</dt>
          <dd>{text.modelsUnavailable}</dd>
        </div>
      </Show>
    </dl>
  );
}

export function AddKey(props: {
  core: CoreActions;
  client: KeyClient;
  accountId?: string;
  checkedAt?: string;
  storeLocked?: boolean;
  cleanupPending?: boolean;
  onChanged: () => void;
  onClose: () => void;
}) {
  const vendor = keyVendorInfo[props.client];
  const [ready, setReady] = createSignal(false);
  const [checking, setChecking] = createSignal(false);
  const [failure, setFailure] = createSignal<string>();
  const [lastStoreLocked, setLastStoreLocked] = createSignal(false);
  const [answer, setAnswer] = createSignal<Answer>();
  const [pending, setPending] = createSignal(false);
  const [recovering, setRecovering] = createSignal(false);
  const [settled, setSettled] = createSignal<"saved" | "changed">();
  const submission = createKeySubmission();
  const previousCheck = props.checkedAt;
  let form: HTMLFormElement | undefined;
  let input: HTMLInputElement | undefined;
  let closed = false;

  const clearInput = () => {
    if (input) input.value = "";
    setReady(false);
  };
  window.addEventListener("pagehide", clearInput);
  onCleanup(() => {
    closed = true;
    window.removeEventListener("pagehide", clearInput);
    clearInput();
    input = undefined;
  });

  // It can open below a phone's edge. The field gets no focus: the keyboard would cover the form.
  onSettled(() =>
    form?.scrollIntoView({ block: "nearest", inline: "nearest" }),
  );

  const insecure = () =>
    props.core.terminalClient()?.welcome.principal.via === "phone-session";

  createEffect(insecure, (localNetwork) => {
    if (localNetwork) clearInput();
  });

  createEffect(
    () => props.cleanupPending,
    (pendingCleanup, wasPendingCleanup) => {
      if (wasPendingCleanup && !pendingCleanup && pending()) {
        void checkReceipt();
      }
    },
  );

  async function check() {
    if (!input?.value || checking() || insecure()) return;
    const connected = props.core.terminalClient();
    if (!connected) {
      setFailure("interrupted");
      return;
    }
    setChecking(true);
    setFailure(undefined);
    try {
      const result = await submission.send(
        connected,
        props.accountId
          ? { account_id: props.accountId }
          : { client: props.client },
        input.value,
      );
      if (closed) return;
      clearInput();
      if (result.state === "pending") {
        setPending(true);
        setRecovering(result.reason === "interrupted");
        setLastStoreLocked(result.reason === "store_locked");
        if (typeof result.reason === "string") setFailure(result.reason);
      } else {
        setAnswer(result.answer);
        props.onChanged();
      }
    } catch (cause) {
      if (closed) return;
      if (cause instanceof CoreError) {
        const reason = cause.payload.details.reason;
        if (reason === "key_replay_changed") {
          clearInput();
          props.onChanged();
          setFailure("interrupted");
          return;
        }
        setLastStoreLocked(reason === "store_locked");
        setFailure(typeof reason === "string" ? reason : "interrupted");
      } else {
        setFailure("interrupted");
      }
    } finally {
      if (!closed) setChecking(false);
    }
  }

  async function checkReceipt() {
    const connected = props.core.terminalClient();
    if (!connected || checking()) return;
    setChecking(true);
    setFailure(undefined);
    try {
      const operation = await submission.receipt(connected);
      if (closed) return;
      if (!operation) {
        const { accounts } = await connected.request("account.list", {
          client: props.client,
        });
        if (closed) return;
        props.onChanged();
        const account = accounts.find(({ id }) => id === props.accountId);
        if (
          props.accountId &&
          (!account?.key || account.key.checked_at !== previousCheck)
        ) {
          // The account changed while we were away. Send nothing from this form.
          setPending(false);
          setSettled("changed");
          return;
        }
        setPending(false);
        setFailure("interrupted");
      } else if (operation.state === "succeeded") {
        setPending(false);
        setSettled("saved");
        props.onChanged();
      } else if (operation.state === "failed") {
        const reason = operation.error?.details.reason;
        setPending(false);
        setLastStoreLocked(reason === "store_locked");
        setFailure(typeof reason === "string" ? reason : "interrupted");
      } else if (operation.phase === "retiring_previous_key_store_locked") {
        setLastStoreLocked(true);
        setFailure("store_locked");
      }
    } catch (cause) {
      if (!closed) {
        const reason =
          cause instanceof CoreError ? cause.payload.details.reason : undefined;
        setLastStoreLocked(reason === "store_locked");
        setFailure(typeof reason === "string" ? reason : "interrupted");
      }
    } finally {
      if (!closed) setChecking(false);
    }
  }

  function failureText() {
    return failure() === "interrupted"
      ? text.interrupted
      : keyErrorText(
          failure(),
          pending() && props.accountId ? "remove" : "save",
          vendor.name,
        );
  }

  return (
    <Switch>
      <Match when={insecure()}>
        <div class="accounts-note">
          <p>{text.insecure}</p>
          <button type="button" onClick={props.onClose}>
            {text.ok}
          </button>
        </div>
      </Match>
      <Match when={answer()}>
        {(result) => (
          <section class="core-form accounts-form" aria-label={text.working}>
            <Show when={!props.accountId}>
              <p class="muted">{text.stepTwo}</p>
            </Show>
            <h4 role="status">{text.working}</h4>
            <KeyFacts
              client={props.client}
              payerRef={result().account.payer_ref}
              models={result().models}
              modelsUnavailable={result().models_error === "unsupported"}
            />
            <p class="muted">{text.spendingOff}</p>
            <div class="core-form-actions">
              <button class="primary" type="button" onClick={props.onClose}>
                {text.closed}
              </button>
            </div>
          </section>
        )}
      </Match>
      <Match when={pending() || settled()}>
        <div class="accounts-note" onKeyDown={dropRepeatedEnter}>
          <Show when={!props.cleanupPending || settled()}>
            <p role="status">
              {settled() === "changed"
                ? text.interrupted
                : settled() === "saved"
                  ? text.saved
                  : recovering() || props.accountId
                    ? text.recovering
                    : text.pendingAdd}
            </p>
          </Show>
          <Show when={failure() && !props.cleanupPending}>
            <p role="alert">{failureText()}</p>
          </Show>
          <div class="core-form-actions">
            <Show when={pending() && !props.cleanupPending}>
              <button
                type="button"
                disabled={checking() || !props.core.terminalClient()}
                onClick={() => void checkReceipt()}
              >
                {text.checkStatus}
              </button>
            </Show>
            <button type="button" onClick={props.onClose}>
              {settled() ? text.closed : text.cancel}
            </button>
          </div>
        </div>
      </Match>
      <Match when={true}>
        <form
          ref={(element) => (form = element)}
          class="core-form accounts-form"
          autocomplete="off"
          onKeyDown={dropRepeatedEnter}
          onSubmit={(event) => {
            event.preventDefault();
            void check();
          }}
        >
          <Show when={!props.accountId}>
            <p class="muted">{text.stepOne}</p>
          </Show>
          <p class="muted">{text.spendingOff}</p>
          <label>
            {text.key}
            <input
              ref={input}
              type="password"
              autocomplete="new-password"
              data-1p-ignore
              data-lpignore="true"
              data-bwignore
              data-form-type="other"
              autocapitalize="none"
              spellcheck={false}
              required
              maxlength={2048}
              pattern="[!-~]+"
              readonly={checking()}
              onInput={(event) => {
                setFailure(undefined);
                setReady(event.currentTarget.value.length > 0);
              }}
            />
          </label>
          <Show when={checking()}>
            <p role="status">{text.checking}</p>
            <p class="muted">{text.readOnlyCheck}</p>
            <Show when={props.storeLocked || lastStoreLocked()}>
              <p>{text.unlockPrompt}</p>
            </Show>
          </Show>
          <Show when={failure()}>
            <p role="alert">{failureText()}</p>
          </Show>
          <Show when={!checking() && !failure()}>
            <p class="muted">
              {props.accountId
                ? text.replaceHint(vendor.name)
                : text.consoleHint(vendor.name)}{" "}
              <a href={vendor.keys} target="_blank" rel="noreferrer">
                {text.openKeys}
              </a>
            </p>
          </Show>
          <p class="muted">{text.billing}</p>
          <p class="muted">{text.storage}</p>
          <div class="core-form-actions">
            <button
              class="primary"
              type="submit"
              disabled={!ready() || checking()}
            >
              {failure() === "store_locked"
                ? text.retry
                : failure()
                  ? text.checkAgain
                  : text.check}
            </button>
            <button class="quiet" type="button" onClick={props.onClose}>
              {text.cancel}
            </button>
          </div>
        </form>
      </Match>
    </Switch>
  );
}
