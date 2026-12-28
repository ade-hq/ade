import {
  For,
  Show,
  createEffect,
  createMemo,
  createSignal,
  onCleanup,
  untrack,
} from "solid-js";
import { ClientName } from "../clients/ClientMark";
import { modelIdAttributes, modelName } from "../clients/model-name";
import { holdsHref } from "../core/holds";
import { describeError } from "../core/errors";
import {
  blockedByHold,
  blockedByOverload,
  blockedByReserve,
} from "../core/moves";
import { ErrorMessage } from "../core/parts";
import { sameStamp } from "../data/kept";
import type { AccountActions } from "../data/projects-source";
import { notConnected } from "../data/start-reason";
import { CoreError } from "../ipc/client";
import type { Result } from "../ipc/wire";
import type {
  Common_Account,
  Common_AccountClient,
  Common_AccountPlan as Plan,
  Common_AccountLimitWindow,
  Common_AccountPlanGate as Gate,
  Common_Terminal,
} from "../ipc/wire.generated";
import { followInApp, settingsHref } from "../shell/section-list";
import { strings } from "../strings";
import { createPacer, LIMITS_MS } from "../usage/refresh";
import { moveChargeCheck } from "./extra-charges";
import { windowLabel } from "./limit-left";
import { isCodexApiKey } from "./paid-billing";
import { modelLine, switchLine } from "./switch-line";
import { notCounted } from "./unmeasured";
import "./account-plan.css";

const text = strings.accounts.plan;
export const PLAN_RETRY_MS = 1_500;
export const SLOW_CHECK_MS = 500;

export function planReadRefusal(
  code: string,
  details: Record<string, unknown>,
  said: Pick<typeof text, "readTooLarge" | "readRefused"> = text,
) {
  if (code === "response_too_large") return said.readTooLarge;
  const error = new CoreError({
    code,
    details,
    message: "",
    retryable: false,
    admitted: false,
  });
  const words = describeError(error, true).text;
  return words === strings.core.unexpected ? said.readRefused : words;
}

export function accountSettingsId(accountId: string) {
  return `account-${accountId}`;
}

export function roleTitle(title: string) {
  const worker = /^(?:Worker|Воркер|Исполнитель) (\d+)$/.exec(title);
  return worker?.[1] ? text.worker(worker[1]) : title;
}

/** `client`: whose account it is, for a reason that names the client. */
export function planReason(
  reason: string,
  client?: Common_AccountClient,
  account?: Common_Account,
) {
  return commonPlanReason(reason, client, account) ?? text.noCandidate;
}

function namesCodexKey(reason: string, account: Common_Account) {
  return (
    (reason === "billing_unverified" || reason === "metered") &&
    isCodexApiKey(account)
  );
}

function commonPlanReason(
  reason: string,
  client?: Common_AccountClient,
  account?: Common_Account,
) {
  if (account && namesCodexKey(reason, account))
    return strings.accounts.kind.api_key;
  switch (reason) {
    case "primary_available":
      return text.primaryAvailable;
    case "same_vendor":
    case "review_same_vendor":
      return text.reviewVendor;
    case "review_subject_required":
      return text.reviewSubject;
    case "removed":
    case "account_removed":
      return text.removed;
    case "expired":
    case "signed_out":
      return text.signedOut;
    case "metered":
      return text.metered;
    case "vendor_limit_reached":
    case "ceiling_reached":
    case "share_reached":
    case "overflow_maximum_exceeded":
    case "zero_share":
      return text.spent;
    case "overflow_maximum_unknown":
    case "share_unknown":
      return text.noWindow;
    case "vendor_limit_unknown":
    case "ceiling_unknown":
      return text.unknown;
    case "account_model_unavailable":
    case "account_effort_unavailable":
    case "model_missing":
    case "model_not_available":
    case "model_unsupported":
    case "effort_unavailable":
      return text.noModel;
    case "client_unavailable":
    case "client_not_installed":
    case "model_not_installed":
    case "platform_path_unavailable":
    case "qualification_pending":
      return text.clientUnavailable;
    case "client_not_chosen":
      return client
        ? text.clientNotChosen(strings.accounts.clients[client])
        : null;
    case "antigravity_adc":
    case "antigravity_settings":
    case "antigravity_version":
      return strings.core.unusable[reason] ?? text.billing;
    case "antigravity_subscription_unverified":
      return strings.accounts.antigravity.proof.missing;
    case "billing_unverified":
      return text.billing;
    case "account_held":
      return text.held;
    case "capacity_block":
      return text.overloaded;
    case "project_paused":
      return text.paused;
    default:
      return null;
  }
}

export function accountPlanReason(
  reason: string,
  client: Common_AccountClient,
) {
  switch (reason) {
    case "limits_unknown":
      return text.limitsUnknown;
    case "no_room":
      return text.noRoom;
    case "reserve_reached":
      return text.reserveReached;
    case "new_worker_room":
      return text.newWorkerRoom;
    case "burst_cap":
      return text.burstCap;
    case "home_missing":
      return text.homeMissing;
    case "home_changed":
      return text.homeChanged;
    case "no_eligible_option":
      return text.noEligibleOption;
    default:
      return commonPlanReason(reason, client);
  }
}

/** The client that the reason of the whole plan speaks of: it is the reason of one of its accounts. */
export function reasonClient(
  preview: Pick<Result<"account.plan.preview">, "reason" | "skipped">,
  accounts: readonly Pick<Common_Account, "id" | "client">[],
) {
  return reasonAccount(preview, accounts)?.client;
}

function reasonAccount<T extends Pick<Common_Account, "id">>(
  {
    reason,
    skipped,
  }: Pick<Result<"account.plan.preview">, "reason" | "skipped">,
  accounts: readonly T[],
) {
  const id = skipped.find((row) => row.reason === reason)?.account_id;
  return accounts.find((account) => account.id === id);
}

export function usePlanPreview(input: {
  actions: () => AccountActions | null;
  projectId: () => string | undefined;
  roleId: () => string | undefined;
  otherRoles?: () => readonly string[];
  automaticAccounts?: boolean;
  plan?: () => Plan | undefined;
  version: () => readonly unknown[];
}) {
  const [loading, setLoading] = createSignal(false);
  /** What an answer is about. A draft is judged by the accounts of its moment, so they belong to it. */
  const subject = createMemo(
    () => {
      const actions = input.actions();
      const plan = input.plan?.();
      return [
        actions,
        input.projectId(),
        input.roleId(),
        plan,
        plan && actions?.list(),
        input.otherRoles?.(),
      ] as const;
    },
    { equals: sameStamp },
  );
  const [answered, setAnswered] = createSignal<{
    subject: ReturnType<typeof subject>;
    result?: Result<"account.plan.preview">;
    error?: CoreError;
  }>();
  /** An answer to an older question is no answer to this one. */
  const current = () => {
    const held = answered();
    return held?.subject === subject() ? held : undefined;
  };
  const result = () => current()?.result;
  const error = () => current()?.error;
  const [otherAnswered, setOtherAnswered] = createSignal<{
    subject: ReturnType<typeof subject>;
    result?: Result<"account.plan.preview">;
  }>();
  const otherResult = () => {
    const held = otherAnswered();
    return held?.subject === subject() ? held.result : undefined;
  };
  const inputs = createMemo(() => [subject(), ...input.version()] as const, {
    equals: sameStamp,
  });
  let active = true;
  let skippedDirtyReply = false;
  let retry: ReturnType<typeof setTimeout> | undefined;
  const pacer = createPacer(200, async () => {
    if (retry !== undefined) return;
    const asked = untrack(inputs);
    const [about] = asked;
    const [actions, project_id, role_id, plan, , otherRoles] = about;
    if (!actions || !project_id || (!role_id && !input.automaticAccounts))
      return;
    const stillWanted = () => active && untrack(subject) === about;
    setLoading(true);
    const draft = plan ? { plan } : {};
    try {
      const reply = await actions.previewPlan(
        role_id
          ? { project_id, role_id, ...draft }
          : { project_id, target: "automatic_accounts", ...draft },
      );
      const latest = untrack(inputs);
      if (!stillWanted()) return;
      // A single change can wait for its own reply. During a stream of changes,
      // let a completed preview through after at most one superseded reply.
      // A draft stands on the page without a reply too, so its first one is no exception.
      if (latest !== asked && (untrack(result) || plan) && !skippedDirtyReply) {
        skippedDirtyReply = true;
        return;
      }
      skippedDirtyReply = false;
      setAnswered({ subject: about, result: reply });
      setLoading(false);
      if (!otherRoles?.length || moveChargeCheck(reply, actions.list())) {
        setOtherAnswered(undefined);
        return;
      }
      // An older running role may already have somewhere to move. A later one can
      // still have a named charge check. Stop once the plan has one to show.
      for (const role_id of otherRoles) {
        if (!stillWanted() || untrack(inputs) !== asked) return;
        const next = await actions
          .previewPlan({ project_id, role_id, ...draft })
          .catch(() => undefined);
        if (!stillWanted() || untrack(inputs) !== asked) return;
        if (moveChargeCheck(next, actions.list())) {
          setOtherAnswered({ subject: about, result: next });
          return;
        }
      }
      setOtherAnswered(undefined);
    } catch (problem) {
      if (!stillWanted() || notConnected(problem)) return;
      const refusal = problem instanceof CoreError ? problem : undefined;
      const retryable = refusal?.payload.retryable !== false;
      if (!untrack(result) || !retryable)
        setAnswered({ subject: about, error: refusal });
      setLoading(!refusal);
      if (retryable) {
        retry = setTimeout(() => {
          retry = undefined;
          pacer.poke();
        }, PLAN_RETRY_MS);
      }
    }
  });
  createEffect(inputs, ([about], previous) => {
    const [actions, project, role] = about;
    if (previous?.[0] !== about) {
      skippedDirtyReply = false;
      clearTimeout(retry);
      retry = undefined;
    }
    if (retry === undefined) {
      setLoading(
        !!actions && !!project && (!!role || !!input.automaticAccounts),
      );
      pacer.poke();
    }
  });
  onCleanup(() => {
    active = false;
    clearTimeout(retry);
    pacer.stop();
  });
  const accounts = () => input.actions()?.list() ?? [];
  return { result, otherResult, error, loading, accounts };
}

export function AccountPlanStatus(props: {
  preview: ReturnType<typeof usePlanPreview>;
  role: string;
  name: (account: string) => string;
  showUsage?: boolean;
  showBlocked?: boolean;
  /** A more specific account-check message already explains the block. */
  chargeBlockSaid?: boolean;
  /** A live move saw a newer sign-out than the saved account view. */
  signedOutOnMove?: (account: Common_Account) => boolean;
  /** A line beside this one says what the next start takes. */
  nextSaid?: boolean;
  editHref?: string;
}) {
  return (
    <div class="account-plan-status">
      <Show when={props.preview.loading() && !props.preview.result()}>
        <p class="muted" role="status">
          {text.checking}
        </p>
      </Show>
      <Show when={props.preview.error()}>
        {(error) => (
          <ErrorMessage error={error()} plain texts={planReadRefusal} />
        )}
      </Show>
      <Show when={props.preview.result()}>
        {(value) => {
          const activeLimit = () =>
            value().limits.find(
              (row) => row.account_id === value().active?.account_id,
            );
          const blockedAccount = () =>
            reasonAccount(value(), props.preview.accounts());
          const blockedReason = (reason: string) => {
            const account = blockedAccount();
            if (account && (reason === "signed_out" || reason === "expired"))
              return text.signInToAccount(account.label);
            if (account && namesCodexKey(reason, account))
              return text.apiKeyOnAccount(account.label);
            const line = commonPlanReason(reason, account?.client, account);
            if (!line) return text.noCandidate;
            switch (reason) {
              case "primary_available":
              case "same_vendor":
              case "review_same_vendor":
              case "review_subject_required":
              case "project_paused":
                return line;
            }
            if (
              !account ||
              value().skipped.filter((row) => row.reason === reason).length !==
                1
            )
              return line;
            const lower = line.charAt(0).toLocaleLowerCase(strings.locale);
            return `${account.label} · ${lower}${line.slice(1)}`;
          };
          const reason = () => {
            if (
              props.chargeBlockSaid ||
              (props.showBlocked === false &&
                !activeLimit()?.gates.some((gate) => gate.gate.state === "at"))
            )
              return undefined;
            const saved = value().reason;
            const account = blockedAccount();
            return (saved === "metered" || saved === "billing_unverified") &&
              account &&
              props.signedOutOnMove?.(account)
              ? "signed_out"
              : saved;
          };
          const actionHref = () => {
            if (reason() === "account_held") return holdsHref();
            if (reason() !== "signed_out") return props.editHref;
            const id =
              blockedAccount()?.id ??
              value().skipped.find((row) => row.reason === "signed_out")
                ?.account_id;
            const href = settingsHref("accounts");
            return id ? `${href}#${accountSettingsId(id)}` : href;
          };
          return (
            <>
              <Show when={value().active}>
                {(active) => (
                  <div>
                    <p>
                      <span class="ov-badge">{text.current}</span>{" "}
                      <ClientName client={active().client}>
                        {props.name(active().account_id)}
                      </ClientName>
                      <Show when={active().chosen_by === "person"}>
                        {" · "}
                        {text.youChose}
                      </Show>
                    </p>
                    <Show when={props.showUsage}>
                      <For
                        each={activeLimit()?.gates.filter(
                          (gate) =>
                            gate.kind === "project_share" ||
                            gate.kind === "five_hour_share" ||
                            gate.kind === "overflow_maximum",
                        )}
                      >
                        {(gate) => (
                          <PlanGate
                            value={gate}
                            windows={
                              props.preview
                                .accounts()
                                .find(
                                  (account) =>
                                    account.id === active().account_id,
                                )?.limits?.windows
                            }
                          />
                        )}
                      </For>
                    </Show>
                  </div>
                )}
              </Show>
              <Show when={!props.nextSaid && value().next}>
                {(next) => (
                  <p>
                    <span class="ov-badge">{text.next}</span>{" "}
                    <ClientName client={next().client}>
                      {props.name(next().account_id)}
                    </ClientName>
                    {" · "}
                    <span {...modelIdAttributes(next().model)}>
                      {modelName(next().model)}
                    </span>
                    {" · "}
                    {(() => {
                      const { client, transition } = next();
                      const label = text[transition];
                      return typeof label === "function"
                        ? label(strings.accounts.clients[client])
                        : label;
                    })()}
                  </p>
                )}
              </Show>
              <Show when={reason()}>
                {(reason) => (
                  <p role="status">
                    {text.blocked(props.role, blockedReason(reason()))}
                    {/* An overloaded model has no reset to name. */}
                    <Show
                      when={
                        reason() === value().reason &&
                        reason() !== "capacity_block" &&
                        value().retry_at
                      }
                    >
                      {(at) => (
                        <>
                          {" · "}
                          {(reason() === "account_held"
                            ? strings.core.pickPolicy.expires
                            : text.reset)(strings.usage.moment(at()))}
                        </>
                      )}
                    </Show>
                    <Show when={actionHref()}>
                      {(href) => (
                        <>
                          {" · "}
                          <a
                            href={href()}
                            onClick={(event) => followInApp(event, href())}
                          >
                            {reason() === "signed_out"
                              ? text.signIn
                              : reason() === "account_held"
                                ? strings.core.pickPolicy.lift
                                : text.edit}
                          </a>
                        </>
                      )}
                    </Show>
                  </p>
                )}
              </Show>
            </>
          );
        }}
      </Show>
    </div>
  );
}

export function PlanGate(props: {
  value: Gate;
  windows?: readonly Common_AccountLimitWindow[] | undefined;
}) {
  const gate = () => props.value.gate;
  const amount = () => gate().percent;
  const matchedWindow = () =>
    props.windows?.find((window) => window.name === gate().window);
  const windowName = () => {
    const window = matchedWindow();
    if (window) return windowLabel(window, true);
    const name = gate().window;
    if (props.value.kind === "five_hour_share" || name === "five_hour")
      return text.shortWindow;
    if (props.value.kind === "project_share" || name === "seven_day")
      return text.weekWindow;
    return strings.usage.limits.names.other;
  };
  const totalWindow = () =>
    matchedWindow() ? windowName() : windowName().toLowerCase();
  const accountLeft = () => {
    if (props.value.kind === "overflow_maximum") return null;
    const window = matchedWindow();
    const used = window ? window.used_percent : props.value.vendor_percent;
    return used !== null || window?.reached
      ? text.total(used ?? 0, totalWindow(), window?.reached)
      : null;
  };
  const accountLine = () => {
    const measured = amount();
    if (measured === null) return null;
    const cap = props.value.limit_percent;
    const window = windowName();
    if (props.value.kind !== "overflow_maximum")
      return text.use(window, measured, cap);
    return cap === null
      ? text.total(measured, totalWindow())
      : strings.quota.overflowUsed(measured, cap, window);
  };
  const note = () => {
    if (gate().state === "at") return text.spent;
    if (gate().state === "unknown") return text.noWindow;
    if (amount() === null && notCounted(props.value))
      return strings.accounts.unmeasured.notCounted;
  };
  return (
    <div class="account-plan-usage">
      <Show when={accountLine()}>{(line) => <span>{line()}</span>}</Show>
      <Show when={accountLeft()}>{(line) => <span>{line()}</span>}</Show>
      <Show when={note()}>{(line) => <span>{line()}</span>}</Show>
      <Show when={gate().resets_at}>
        {(at) => <span>{text.reset(strings.usage.moment(at()))}</span>}
      </Show>
    </div>
  );
}

/**
 * How the project picks accounts. `loading`: the core has not said yet, so no start may take an
 * account for granted. `unknown`: it could not say, and it picks the account itself.
 */
export type PlanMode = "loading" | "managed" | "none" | "unknown";

type PlanInput = {
  actions: () => AccountActions | null;
  projectId: () => string | undefined;
  /** A new value asks once more; the last answer stands until then. */
  asked?: () => unknown;
  /** The live connection, when the surrounding view follows reconnects. */
  version?: () => unknown;
};

export function usePlanMode(input: PlanInput): () => PlanMode {
  return usePlanRead(input).mode;
}

/**
 * What the plan does with an agent at a limit (accounts.md 3.4): the agent `waits` while the plan
 * switches no accounts, else it moves on its one client or can change it (ADE-620).
 */
export type PlanAtLimit = "waits" | "keeps_client" | "changes_client";

const atLimitOf = (plan: Plan): PlanAtLimit => {
  if (!plan.auto_move) return "waits";
  const clients = [...plan.allowed, ...plan.overflow].flatMap(
    ({ client }) => client ?? [],
  );
  return new Set(clients).size > 1 ? "changes_client" : "keeps_client";
};

export function usePlanRead(input: PlanInput) {
  const { projectId } = input;
  const scope = createMemo(() => [input.actions(), projectId()] as const, {
    equals: sameStamp,
  });
  const [read, setRead] = createSignal<{
    scope: ReturnType<typeof scope>;
    mode: PlanMode;
    result?: Result<"account.plan.get">;
    error?: CoreError;
  }>();
  const current = () => {
    const last = read();
    return last?.scope === scope() ? last : undefined;
  };
  let active = true;
  const pacer = createPacer(LIMITS_MS, async () => {
    const asked = untrack(scope);
    const [actions, project] = asked;
    if (!project || !actions?.planAvailable()) return;
    const connection = untrack(() => input.version?.());
    const wanted = () =>
      active &&
      untrack(scope) === asked &&
      untrack(() => input.version?.()) === connection;
    try {
      const saved = await actions.getPlan(project);
      if (!wanted()) return;
      setRead({
        scope: asked,
        mode: saved.mode === "managed" ? "managed" : "none",
        result: saved,
      });
    } catch (error) {
      if (wanted() && !notConnected(error))
        setRead({
          scope: asked,
          mode: "unknown",
          result: untrack(current)?.result,
          error: error instanceof CoreError ? error : undefined,
        });
    }
  });
  const inputs = createMemo(
    () => {
      const current = scope();
      const [actions, project] = current;
      return [
        current,
        project && actions?.projectRevision(project),
        input.asked?.(),
        input.version?.(),
      ] as const;
    },
    { equals: sameStamp },
  );
  createEffect(inputs, ([[actions, project]]) => {
    if (!project || !actions) setRead(undefined);
    pacer.poke();
  });
  onCleanup(() => {
    active = false;
    pacer.stop();
  });
  const mode = (): PlanMode => {
    if (!projectId() || !input.actions()?.planAvailable()) return "none";
    return current()?.mode ?? "loading";
  };
  return {
    mode,
    result: () => current()?.result,
    error: () => current()?.error,
    /** Unknown while the plan is not read. */
    atLimit: () => {
      const plan = current()?.result?.plan;
      return mode() === "managed" && plan ? atLimitOf(plan) : undefined;
    },
  };
}

export function useRoleAccountPlan(input: {
  actions: () => AccountActions | null;
  terminal: () => Common_Terminal | undefined;
  /** The project roster reads the mode once, without a role preview. */
  projectId?: () => string | undefined;
  /** A refused press: the core knows more now than its last answer here says. */
  refusal: () => unknown;
}) {
  const projectId =
    input.projectId ?? (() => input.terminal()?.project_id ?? undefined);
  const { mode, atLimit } = usePlanRead({
    actions: input.actions,
    projectId,
  });
  const enabled = () => mode() === "managed";
  const preview = usePlanPreview({
    actions: input.actions,
    projectId: () => (enabled() ? projectId() : undefined),
    roleId: () => input.terminal()?.agent?.role_id,
    version: () => {
      const tab = input.terminal();
      return [
        input.actions()?.list(),
        projectId() && input.actions()?.projectRevision(projectId()!),
        tab?.generation,
        tab?.state,
        tab?.agent?.session.verification,
        tab?.account_move_blocked?.block_id,
        tab && blockedByHold(tab),
        tab && blockedByOverload(tab),
        tab && blockedByReserve(tab),
        tab?.accounts?.[0]?.account_id,
        tab?.agent && input.actions()?.lastMoveEnd(tab.agent.role_id),
        input.refusal(),
      ] as const;
    },
  });
  const name = (id: string) =>
    input
      .actions()
      ?.list()
      .find((row) => row.id === id)?.label ?? text.removed;
  const outcome = (now: number) => {
    const shown = preview.result();
    const blocked = Boolean(input.terminal()?.account_move_blocked);
    return shown && switchLine(shown, name, now, blocked);
  };
  const otherModel = () => {
    const shown = preview.result();
    return shown && modelLine(shown);
  };
  return {
    mode,
    enabled,
    atLimit,
    preview,
    name,
    outcome,
    otherModel,
  };
}
