import {
  Show,
  createContext,
  createSignal,
  onCleanup,
  useContext,
  type ParentProps,
} from "solid-js";
import { useConsentRoute } from "../actions/consent-route";
import { CoreError, prepareOperation, type CoreClient } from "../ipc/client";
import type { Args } from "../ipc/wire";
import type { Common_Account, Common_Terminal } from "../ipc/wire.generated";
import { strings } from "../strings";
import { useNotice } from "../shell/notice";
import {
  fullLimitRefusal,
  useFullLimitConfirmation,
} from "./FullLimitConfirmation";
import { accountCostHint, conversationPayerWarning } from "./launch-account";

const words = strings.waiting.readMail;

function requestFor(tab: Common_Terminal): Args<"agent.relaunch"> | undefined {
  const agent = tab.agent;
  if (!tab.read_waiting_mail || !agent?.session.id || tab.state !== "running")
    return;
  const account = tab.accounts?.find(
    ({ client }) => client === agent.session.client,
  );
  if (!account) return;
  return {
    role_id: agent.role_id,
    expect_generation: tab.generation,
    session: "resume",
    read_mail: agent.session.id,
    expect_account_id: account.account_id,
  };
}

function changedSincePress(cause: unknown) {
  if (!(cause instanceof CoreError)) return false;
  const reason = cause.payload.details?.reason;
  return (
    reason === "wait_over" ||
    reason === "session_mismatch" ||
    reason === "account_changed" ||
    cause.code === "generation_mismatch"
  );
}

function refusalWords(cause: unknown): string {
  if (!(cause instanceof CoreError)) return words.refused;
  const reason = cause.payload.details?.reason;
  if (reason === "outside_plan") return words.outsidePlan;
  if (reason === "draft_possible") return words.draft;
  if (reason === "queued_input") return words.queued;
  if (reason === "source_not_settled") return words.stopped;
  if (reason === "signed_out" || reason === "sign_in_unanswered")
    return words.signIn;
  if (
    reason === "vendor_limit_reached" ||
    reason === "vendor_limit_unknown" ||
    reason === "ceiling_reached" ||
    reason === "ceiling_unknown" ||
    reason === "share_reached" ||
    reason === "share_unknown" ||
    reason === "overflow_maximum_exceeded" ||
    reason === "overflow_maximum_unknown" ||
    reason === "project_threshold_reached"
  )
    return words.room;
  if (
    reason === "paid_key" ||
    reason === "metered" ||
    cause.code === "metered_target"
  )
    return words.key;
  if (
    reason === "billing_unverified" ||
    reason === "antigravity_subscription_unverified" ||
    reason === "antigravity_adc" ||
    reason === "pick_state_changed"
  )
    return words.payer;
  if (cause.code === "not_idle") return words.busy;
  if (cause.code === "permission_denied" || cause.code === "capability_revoked")
    return words.authority;
  if (cause.code === "approval_required" || cause.code === "approval_invalid")
    return words.approval;
  if (
    cause.code === "unsupported" ||
    cause.code === "invalid_argument" ||
    reason === "mail_client" ||
    reason === "unverified"
  )
    return words.unavailable;
  if (cause.code === "account_unusable" || cause.code === "no_account")
    return words.account;
  return words.refused;
}

type Press = {
  generation: number;
  wait: string | undefined;
  busy: boolean;
  message: string;
};
export type MailProgress =
  | "pending"
  | { sent: { generation: number; wait: string | undefined } }
  | { refusal: string };

type Action = {
  status(tab: Common_Terminal): Press | undefined;
  run(
    tab: Common_Terminal,
    here: () => boolean,
    progress: (result: MailProgress | undefined) => void,
  ): Promise<void>;
};

const MailAction = createContext<Action>();

export function ReadWaitingMailProvider(
  props: ParentProps<{
    client: () => CoreClient | undefined;
    accounts: () => readonly Common_Account[] | undefined;
    reread: (client: CoreClient, terminal: Common_Terminal) => Promise<boolean>;
  }>,
) {
  const confirm = useFullLimitConfirmation();
  const [presses, setPresses] = createSignal(new Map<string, Press>());
  const account = (id: string) =>
    props.accounts()?.find((row) => row.id === id);
  const status = (tab: Common_Terminal) => {
    const press = tab.agent && presses().get(tab.agent.role_id);
    return press?.generation === tab.generation && press.wait === tab.waits?.id
      ? press
      : undefined;
  };
  const run: Action["run"] = async (tab, stillHere, progress) => {
    const client = props.client();
    const args = requestFor(tab);
    const payerId = args?.expect_account_id;
    if (!client || !args || !payerId || presses().get(args.role_id)?.busy)
      return;
    const here = () => stillHere() && client === props.client();
    const set = (busy: boolean, message: string) => {
      setPresses((old) =>
        new Map(old).set(args.role_id, {
          generation: tab.generation,
          wait: tab.waits?.id,
          busy,
          message,
        }),
      );
    };
    const abort = new AbortController();
    let sent = args;
    progress("pending");
    set(true, words.pending);
    try {
      while (here()) {
        try {
          const { terminal } = await prepareOperation(
            "agent.relaunch",
            sent,
          ).attempt(client);
          progress({
            sent: { generation: terminal.generation, wait: terminal.waits?.id },
          });
          return set(false, words.sent);
        } catch (cause) {
          const refusal = fullLimitRefusal(client, cause);
          if (!confirm || !refusal || refusal.accountId !== payerId || !here())
            throw cause;
          if (
            refusal.kind === "full"
              ? sent.confirm_full_limit?.read_at === refusal.readAt &&
                (!refusal.mayChargeExtra ||
                  sent.confirm_full_limit.confirm_extra_charge)
              : sent.confirm_unknown_limit?.offer_id === refusal.offerId
          )
            throw cause;
          const choice = account(payerId);
          const accepted = await confirm(
            {
              ...refusal,
              ...(refusal.kind === "full"
                ? { accountName: choice?.label }
                : {}),
              resume: true,
              payer: conversationPayerWarning(refusal.paidElsewhere, choice, {
                client: refusal.client ?? tab.agent?.session.client,
                resume: true,
              }),
              cost: refusal.mayChargeExtra
                ? (accountCostHint(choice, "full-limit") ??
                  strings.core.launchAccount.overageStart)
                : undefined,
            },
            abort.signal,
            here,
          );
          if (!accepted) break;
          sent = {
            ...args,
            ...(refusal.kind === "unknown"
              ? {
                  confirm_unknown_limit: {
                    offer_id: refusal.offerId,
                    confirm_extra_charge: refusal.mayChargeExtra,
                  },
                }
              : {
                  confirm_full_limit: {
                    read_at: refusal.readAt,
                    confirm_extra_charge: refusal.mayChargeExtra,
                  },
                }),
          };
        }
      }
      progress(undefined);
      set(false, "");
    } catch (cause) {
      let message = refusalWords(cause);
      if (changedSincePress(cause)) {
        const reread = await props.reread(client, tab).catch(() => false);
        message = reread ? words.changed : words.rereadFailed;
      }
      set(false, message);
      progress(here() ? undefined : { refusal: message });
    } finally {
      abort.abort();
    }
  };
  return <MailAction value={{ run, status }}>{props.children}</MailAction>;
}

export function ReadWaitingMailButton(props: {
  terminal: Common_Terminal | undefined;
  onGone?: () => void;
  onProgress?: (tab: Common_Terminal, result: MailProgress | undefined) => void;
}) {
  const action = useContext(MailAction);
  const consentRoute = useConsentRoute();
  const notice = useNotice();
  const tab = () => {
    const current = props.terminal;
    return action && current && requestFor(current) ? current : undefined;
  };
  return (
    <Show when={tab()}>
      {(current) => {
        const status = () => action?.status(current());
        let button: HTMLButtonElement | undefined;
        let mounted = true;
        onCleanup(() => {
          mounted = false;
          const removed = button;
          if (removed && document.activeElement === removed)
            queueMicrotask(() => {
              if (document.activeElement !== document.body) return;
              props.onGone?.();
            });
        });
        return (
          <div class="read-waiting-mail">
            <button
              type="button"
              class="ov-button"
              ref={(element) => (button = element)}
              aria-disabled={status()?.busy ? "true" : undefined}
              onClick={(event) => {
                event.currentTarget.focus({ preventScroll: true });
                const sameVisit = consentRoute();
                const selected = current();
                void action
                  ?.run(
                    selected,
                    () =>
                      mounted &&
                      sameVisit() &&
                      props.terminal?.generation === selected.generation &&
                      props.terminal?.waits?.id === selected.waits?.id &&
                      props.terminal?.agent?.role_id ===
                        selected.agent?.role_id,
                    (result) => {
                      if (!sameVisit())
                        return props.onProgress?.(selected, undefined);
                      if (typeof result === "object" && "refusal" in result)
                        notice.say(result.refusal);
                      props.onProgress?.(selected, result);
                    },
                  )
                  .finally(() => {
                    if (
                      mounted &&
                      sameVisit() &&
                      document.activeElement === document.body
                    )
                      button?.focus({ preventScroll: true });
                  });
              }}
            >
              {words.action}
            </button>
            <span class="read-waiting-mail-status" role="status">
              {status()?.message}
            </span>
          </div>
        );
      }}
    </Show>
  );
}
