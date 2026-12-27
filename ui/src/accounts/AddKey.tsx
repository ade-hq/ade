import {
  For,
  Match,
  Show,
  Switch,
  createEffect,
  createSignal,
  onCleanup,
} from "solid-js";
import type { CoreActions } from "../data/projects-source";
import { CoreError, RequestLost, newOpId } from "../ipc/client";
import type { Result } from "../ipc/wire";
import { strings } from "../strings";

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

export function KeyFacts(props: {
  client: KeyClient;
  payerRef?: string;
  models?: readonly KeyModel[];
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
    </dl>
  );
}

export function AddKey(props: {
  core: CoreActions;
  client: KeyClient;
  accountId?: string;
  storeLocked?: boolean;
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
  const [settled, setSettled] = createSignal(false);
  let input: HTMLInputElement | undefined;
  let opId: string | undefined;
  let closed = false;

  onCleanup(() => {
    closed = true;
    if (input) input.value = "";
    input = undefined;
  });

  const insecure = () =>
    props.core.terminalClient()?.welcome.principal.via === "phone-session";

  createEffect(insecure, (localNetwork) => {
    if (localNetwork && input) {
      input.value = "";
      setReady(false);
    }
  });

  async function check() {
    if (!input?.value || checking() || insecure()) return;
    const connected = props.core.terminalClient();
    if (!connected) {
      setFailure("interrupted");
      return;
    }
    setChecking(true);
    setFailure(undefined);
    opId ??= newOpId();
    try {
      const result = props.accountId
        ? await connected.submitAccountKey(
            "account.key_replace",
            { account_id: props.accountId, key: input.value },
            opId,
          )
        : await connected.submitAccountKey(
            "account.key_add",
            { client: props.client, key: input.value },
            opId,
          );
      if (input) input.value = "";
      if (closed) return;
      setAnswer(result);
      props.onChanged();
    } catch (cause) {
      if (closed) return;
      if (cause instanceof CoreError && cause.code === "op_in_progress") {
        if (input) input.value = "";
        setReady(false);
        setPending(true);
        setLastStoreLocked(cause.payload.details.reason === "store_locked");
        if (lastStoreLocked()) setFailure("store_locked");
      } else if (cause instanceof CoreError) {
        opId = undefined;
        const reason = cause.payload.details.reason;
        setLastStoreLocked(reason === "store_locked");
        setFailure(typeof reason === "string" ? reason : "interrupted");
      } else {
        if (!(cause instanceof RequestLost)) opId = undefined;
        setFailure("interrupted");
      }
    } finally {
      if (!closed) setChecking(false);
    }
  }

  async function checkReceipt() {
    const connected = props.core.terminalClient();
    if (!connected || !opId || checking()) return;
    setChecking(true);
    setFailure(undefined);
    try {
      let { operation } = await connected.request("operation.get", {
        op_id: opId,
      });
      if (closed) return;
      if (operation.state === "running" && props.accountId) {
        // Retry the retirement through Check without sending the replacement key again.
        await connected.request("account.key_check", {
          account_id: props.accountId,
        });
        if (closed) return;
        ({ operation } = await connected.request("operation.get", {
          op_id: opId,
        }));
        if (closed) return;
      }
      if (operation.state === "succeeded") {
        setPending(false);
        setSettled(true);
        props.onChanged();
      } else if (operation.state === "failed") {
        const reason = operation.error?.details.reason;
        opId = undefined;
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
    switch (failure()) {
      case "rejected":
        return text.rejected(vendor.name);
      case "no_permission":
        return text.noPermission;
      case "vendor_silent":
        return text.silent(vendor.name);
      case "store_locked":
        return pending() && props.accountId ? text.notDeleted : text.notSaved;
      case "store_unavailable":
        return text.unavailable;
      case "insecure_channel":
        return text.insecure;
      default:
        return text.interrupted;
    }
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
        <div class="accounts-note">
          <p role="status">
            {settled()
              ? text.saved
              : props.accountId
                ? text.pendingReplacement
                : text.pendingAdd}
          </p>
          <Show when={failure()}>
            <p role="alert">{failureText()}</p>
          </Show>
          <Show when={checking() && lastStoreLocked()}>
            <p>{text.unlockPrompt}</p>
          </Show>
          <div class="core-form-actions">
            <Show when={pending()}>
              <button
                type="button"
                disabled={checking() || !props.core.terminalClient()}
                onClick={() => void checkReceipt()}
              >
                {lastStoreLocked() ? text.retry : text.checkStatus}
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
          class="core-form accounts-form"
          onSubmit={(event) => {
            event.preventDefault();
            void check();
          }}
        >
          <Show when={!props.accountId}>
            <p class="muted">{text.stepOne}</p>
          </Show>
          <label>
            {text.key}
            <input
              ref={input}
              type="password"
              autocomplete="off"
              autocapitalize="none"
              spellcheck={false}
              required
              maxlength={2048}
              pattern="[!-~]+"
              readonly={checking()}
              onInput={(event) => {
                opId = undefined;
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
              {text.consoleHint(vendor.name)}{" "}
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
