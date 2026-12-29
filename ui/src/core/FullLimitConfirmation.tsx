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
import type {
  Common_AccountClient,
  Common_PaidElsewhere,
} from "../ipc/wire.generated";
import { strings } from "../strings";
import type { LaunchPreview } from "./launch-account";

type Refusal = {
  accountId: string;
  client?: Common_AccountClient;
  mayChargeExtra: boolean;
  paidElsewhere?: Common_PaidElsewhere;
} & (
  | {
      kind: "full";
      readAt: string;
      resetsAt?: string;
      fresh: boolean;
      staleUndated: boolean;
    }
  | {
      kind: "unknown";
      offerId: string;
      accountName: string;
      usedPercent?: number;
    }
);

type Offer = Refusal & {
  accountName?: string;
  resume: boolean;
  payer?: string;
  cost?: string;
};

type Question = Offer & {
  here: () => boolean;
  answer: (yes: boolean | undefined) => void;
};

export const fullLimitFeature = "confirm_full_limit";

const unknownLimitFeature = "confirm_unknown_limit";

function supports(client: CoreClient | undefined, feature: string): boolean {
  return Boolean(
    client?.welcome.features.includes(feature) &&
    ["owner", "phone"].includes(client.welcome.principal.kind),
  );
}

export function supportsFullLimit(client: CoreClient | undefined): boolean {
  return supports(client, fullLimitFeature);
}

function canCheckLimit(
  client: CoreClient | undefined,
  reason: unknown,
): boolean {
  if (reason === "vendor_limit_unknown")
    return supports(client, unknownLimitFeature);
  return reason === "vendor_limit_reached" && supportsFullLimit(client);
}

/** The actual press checks which account can be offered. */
export function canCheckFullPlan(
  client: CoreClient | undefined,
  preview: LaunchPreview | undefined,
): boolean {
  return Boolean(
    !preview?.next &&
    (canCheckLimit(client, preview?.reason) ||
      preview?.skipped?.some(({ reason }) => canCheckLimit(client, reason))),
  );
}

export function canAskAboutFullLimit(
  client: CoreClient | undefined,
  error: unknown,
): boolean {
  return (
    client !== undefined &&
    error instanceof CoreError &&
    !error.payload.admitted &&
    ((error.code === "account_unusable" &&
      canCheckLimit(client, error.payload.details.reason)) ||
      (error.code === "no_account" &&
        fullLimitRefusal(client, error) !== undefined))
  );
}

function paidElsewhere(value: unknown): Common_PaidElsewhere | undefined {
  if (!value || typeof value !== "object" || !("kind" in value)) return;
  const kind = value.kind;
  if (
    kind !== "key" &&
    kind !== "key_command" &&
    kind !== "address" &&
    kind !== "way" &&
    kind !== "unreadable"
  )
    return;
  return {
    kind,
    path:
      "path" in value && typeof value.path === "string"
        ? value.path
        : undefined,
    variable:
      "variable" in value && typeof value.variable === "string"
        ? value.variable
        : undefined,
  };
}

export function fullLimitRefusal(
  client: CoreClient,
  error: unknown,
): Refusal | undefined {
  if (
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
    confirm_unknown_limit: unknown,
  } = error.payload.details;
  if (typeof accountId !== "string") return;
  const chosenClient = accountClients.find(
    (client) => client === accountClient,
  );
  if (
    supports(client, unknownLimitFeature) &&
    unknown &&
    typeof unknown === "object" &&
    "offer_id" in unknown &&
    typeof unknown.offer_id === "string" &&
    "account_name" in unknown &&
    typeof unknown.account_name === "string"
  ) {
    return {
      kind: "unknown",
      accountId,
      client: chosenClient,
      offerId: unknown.offer_id,
      accountName: unknown.account_name,
      usedPercent:
        "used_percent" in unknown &&
        typeof unknown.used_percent === "number" &&
        Number.isInteger(unknown.used_percent) &&
        unknown.used_percent >= 0 &&
        unknown.used_percent < 100
          ? unknown.used_percent
          : undefined,
      paidElsewhere:
        "paid_elsewhere" in unknown
          ? paidElsewhere(unknown.paid_elsewhere)
          : undefined,
      mayChargeExtra:
        "may_charge_extra" in unknown && unknown.may_charge_extra === true,
    };
  }
  if (
    !supportsFullLimit(client) ||
    (error.code === "account_unusable" &&
      reason !== "vendor_limit_reached" &&
      reason !== "restore_limit") ||
    !confirmation ||
    typeof confirmation !== "object" ||
    !("read_at" in confirmation) ||
    typeof confirmation.read_at !== "string"
  )
    return;
  return {
    kind: "full",
    accountId,
    readAt: confirmation.read_at,
    resetsAt: typeof resetsAt === "string" ? resetsAt : undefined,
    fresh: "fresh" in confirmation && confirmation.fresh === true,
    staleUndated:
      "stale_undated" in confirmation && confirmation.stale_undated === true,
    client: chosenClient,
    paidElsewhere:
      "paid_elsewhere" in confirmation
        ? paidElsewhere(confirmation.paid_elsewhere)
        : undefined,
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
  const title = (question: Offer) => {
    if (question.kind === "unknown")
      return question.usedPercent === undefined
        ? text.unknown(question.accountName)
        : text.used(question.accountName, question.usedPercent);
    if (question.staleUndated) return question.accountName ?? text.full();
    return question.fresh
      ? text.fresh(question.accountName)
      : text.full(question.accountName);
  };
  const limitDetail = (question: Offer) => {
    if (question.kind === "unknown") return;
    if (question.staleUndated) return text.stale(question.readAt);
    const when = question.resetsAt;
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
              <h4 id={heading}>{title(question())}</h4>
              <div id={details}>
                <Show when={limitDetail(question())}>
                  {(detail) => <p>{detail()}</p>}
                </Show>
                <Show when={question().payer}>
                  {(payer) => <p>{payer()}</p>}
                </Show>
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
