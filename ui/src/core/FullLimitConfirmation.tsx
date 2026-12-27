import {
  Show,
  createContext,
  createEffect,
  createSignal,
  createUniqueId,
  onCleanup,
  useContext,
  type ParentProps,
} from "solid-js";
import { accountClients } from "../accounts/clients";
import { CoreError, type CoreClient } from "../ipc/client";
import type { Common_AccountClient } from "../ipc/wire.generated";
import { strings } from "../strings";
import type { LaunchPreview } from "./launch-account";

interface Refusal {
  accountId: string;
  readAt: string;
  resetsAt?: string;
  fresh: boolean;
  staleUndated: boolean;
  client?: Common_AccountClient;
  mayChargeExtra: boolean;
}

interface Offer extends Refusal {
  accountName?: string;
  resume: boolean;
  cost?: string;
}

interface Question extends Offer {
  here: () => boolean;
  answer: (yes: boolean | undefined) => void;
}

export const fullLimitFeature = "confirm_full_limit";

export function supportsFullLimit(client: CoreClient | undefined): boolean {
  return Boolean(
    client?.welcome.features.includes(fullLimitFeature) &&
    ["owner", "phone"].includes(client.welcome.principal.kind),
  );
}

/** It is the start request that checks whether a full account can be offered. */
export function canCheckFullPlan(
  client: CoreClient | undefined,
  preview: LaunchPreview | undefined,
): boolean {
  return Boolean(
    supportsFullLimit(client) &&
    !preview?.next &&
    (preview?.reason === "vendor_limit_reached" ||
      preview?.skipped?.some(
        ({ reason }) => reason === "vendor_limit_reached",
      )),
  );
}

/** A preview leaves this one refusal to the person’s actual press. */
export function canAskAboutFullLimit(
  client: CoreClient | undefined,
  error: unknown,
): boolean {
  return (
    client !== undefined &&
    supportsFullLimit(client) &&
    error instanceof CoreError &&
    !error.payload.admitted &&
    ((error.code === "account_unusable" &&
      error.payload.details.reason === "vendor_limit_reached") ||
      (error.code === "no_account" &&
        fullLimitRefusal(client, error) !== undefined))
  );
}

export function fullLimitRefusal(
  client: CoreClient,
  error: unknown,
): Refusal | undefined {
  if (
    !supportsFullLimit(client) ||
    !(error instanceof CoreError) ||
    error.payload.admitted ||
    (error.code !== "account_unusable" && error.code !== "no_account")
  )
    return;
  const {
    account_id: accountId,
    reason,
    client: accountClient,
    resets_at: resetsAt,
    confirm_full_limit: confirmation,
  } = error.payload.details;
  if (
    (error.code === "account_unusable" &&
      reason !== "vendor_limit_reached" &&
      reason !== "restore_limit") ||
    typeof accountId !== "string" ||
    !confirmation ||
    typeof confirmation !== "object" ||
    !("read_at" in confirmation) ||
    typeof confirmation.read_at !== "string"
  )
    return;
  return {
    accountId,
    readAt: confirmation.read_at,
    resetsAt: typeof resetsAt === "string" ? resetsAt : undefined,
    fresh: "fresh" in confirmation && confirmation.fresh === true,
    staleUndated:
      "stale_undated" in confirmation && confirmation.stale_undated === true,
    client: accountClients.find((client) => client === accountClient),
    mayChargeExtra:
      "may_charge_extra" in confirmation &&
      confirmation.may_charge_extra === true,
  };
}

const Context =
  createContext<
    (
      offer: Offer,
      signal: AbortSignal,
      here: () => boolean,
    ) => Promise<boolean | undefined>
  >();

export const useFullLimitConfirmation = () => useContext(Context);

export function FullLimitConfirmationProvider(props: ParentProps) {
  const [pending, setPending] = createSignal<Question>();
  const heading = createUniqueId();
  const details = createUniqueId();
  let dialog: HTMLDialogElement | undefined;
  const ask = (offer: Offer, signal: AbortSignal, here: () => boolean) =>
    new Promise<boolean | undefined>((answer) => {
      if (pending() || signal.aborted || !here()) {
        answer(undefined);
        return;
      }
      const dismiss = () => finish(undefined);
      signal.addEventListener("abort", dismiss, { once: true });
      setPending({
        ...offer,
        here,
        answer: (yes) => {
          signal.removeEventListener("abort", dismiss);
          answer(yes);
        },
      });
    });
  const finish = (yes: boolean | undefined) => {
    const question = pending();
    setPending(undefined);
    if (dialog?.open) dialog.close();
    question?.answer(question.here() ? yes : undefined);
  };
  createEffect(
    () => {
      const question = pending();
      return question && { question, here: question.here() };
    },
    (current) => {
      if (!current) return;
      if (!current.here) finish(undefined);
      else if (dialog?.isConnected && !dialog.open) dialog.showModal();
    },
  );
  onCleanup(() => pending()?.answer(undefined));
  const text = strings.core.launchAccount.fullLimit;
  const reset = (when?: string) => {
    return when && Number.isFinite(Date.parse(when))
      ? text.reset(text.resetMoment(when))
      : text.noReset;
  };
  return (
    <Context value={ask}>
      {props.children}
      <dialog
        class="team-dialog full-limit-dialog"
        ref={(element) => {
          dialog = element;
          element.addEventListener(
            "keydown",
            (event) => {
              if (event.key !== "Enter" || !event.repeat) return;
              event.preventDefault();
              event.stopPropagation();
            },
            true,
          );
        }}
        aria-labelledby={heading}
        aria-describedby={details}
        onCancel={(event) => {
          event.preventDefault();
          finish(false);
        }}
        onClose={() => {
          if (!dialog?.open && pending()) finish(false);
        }}
      >
        <Show when={pending()}>
          {(question) => (
            <div class="team-dialog-body">
              <h4 id={heading}>
                {question().staleUndated
                  ? (question().accountName ?? text.full())
                  : question().fresh
                    ? text.fresh(question().accountName)
                    : text.full(question().accountName)}
              </h4>
              <div id={details}>
                <p>
                  {question().staleUndated
                    ? text.stale(text.resetMoment(question().readAt))
                    : reset(question().resetsAt)}
                </p>
                <Show when={question().cost}>{(cost) => <p>{cost()}</p>}</Show>
                <p>
                  {question().resume ? text.resumeQuestion : text.startQuestion}
                </p>
              </div>
              <div class="team-dialog-actions">
                <button type="button" autofocus onClick={() => finish(false)}>
                  {text.cancel}
                </button>
                <button
                  type="button"
                  class="team-confirm"
                  onClick={() => finish(true)}
                >
                  {question().resume ? text.resume : text.start}
                </button>
              </div>
            </div>
          )}
        </Show>
      </dialog>
    </Context>
  );
}
