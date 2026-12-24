import { For, Show, createEffect, createSignal } from "solid-js";
import { ClientName } from "../clients/ClientMark";
import { modelIdAttributes, modelName } from "../clients/model-name";
import { holdsHref } from "../core/holds";
import {
  blockedByHold,
  blockedByOverload,
  blockedByReserve,
} from "../core/moves";
import { ErrorMessage } from "../core/parts";
import type { AccountActions } from "../data/projects-source";
import type { Result } from "../ipc/wire";
import type {
  Common_Account,
  Common_AccountClient,
  Common_AccountPlan as Plan,
  Common_AccountPlanGate as Gate,
  Common_Terminal,
} from "../ipc/wire.generated";
import { followInApp, settingsHref } from "../shell/section-list";
import { strings } from "../strings";
import "./account-plan.css";

const text = strings.accounts.plan;

export function accountSettingsId(accountId: string) {
  return `account-${accountId}`;
}

export function roleTitle(title: string) {
  const worker = /^(?:Worker|Воркер|Исполнитель) (\d+)$/.exec(title);
  return worker?.[1] ? text.worker(worker[1]) : title;
}

/** `client`: whose account it is, for a reason that names the client. */
export function planReason(reason: string, client?: Common_AccountClient) {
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
        : text.noCandidate;
    case "billing_unverified":
      return text.billing;
    case "account_held":
      return text.held;
    case "capacity_block":
      return text.overloaded;
    case "project_paused":
      return text.paused;
    default:
      return text.noCandidate;
  }
}

/** The client that the reason of the whole plan speaks of: it is the reason of one of its accounts. */
export function reasonClient(
  {
    reason,
    skipped,
  }: Pick<Result<"account.plan.preview">, "reason" | "skipped">,
  accounts: readonly Pick<Common_Account, "id" | "client">[],
) {
  const id = skipped.find((row) => row.reason === reason)?.account_id;
  return accounts.find((account) => account.id === id)?.client;
}

export function usePlanPreview(input: {
  actions: () => AccountActions | null;
  projectId: () => string | undefined;
  roleId: () => string | undefined;
  plan?: () => Plan | undefined;
  version: () => unknown;
}) {
  const [result, setResult] = createSignal<Result<"account.plan.preview">>();
  const [error, setError] = createSignal<unknown>();
  const [loading, setLoading] = createSignal(false);
  const scope = () => ({
    actions: input.actions(),
    project_id: input.projectId(),
    role_id: input.roleId(),
  });
  let previousScope: ReturnType<typeof scope> | undefined;
  createEffect(
    () => ({
      request: scope(),
      plan: input.plan?.(),
      version: input.version(),
    }),
    ({ request, plan }) => {
      const { actions, project_id, role_id } = request;
      if (
        actions !== previousScope?.actions ||
        project_id !== previousScope?.project_id ||
        role_id !== previousScope?.role_id
      ) {
        setResult(undefined);
      }
      previousScope = request;
      setError(undefined);
      setLoading(!!actions && !!project_id && !!role_id);
      if (!actions || !project_id || !role_id) return;
      let active = true;
      const timer = setTimeout(() => {
        void actions
          .previewPlan({ project_id, role_id, ...(plan ? { plan } : {}) })
          .then(
            (reply) => {
              if (!active) return;
              setResult(reply);
              setLoading(false);
            },
            (problem: unknown) => {
              if (!active) return;
              setResult(undefined);
              setError(() => problem);
              setLoading(false);
            },
          );
      }, 200);
      return () => {
        active = false;
        clearTimeout(timer);
      };
    },
  );
  const accounts = () => input.actions()?.list() ?? [];
  return { result, error, loading, accounts };
}

export function AccountPlanStatus(props: {
  preview: ReturnType<typeof usePlanPreview>;
  role: string;
  name: (account: string) => string;
  showUsage?: boolean;
  showBlocked?: boolean;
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
        {(error) => <ErrorMessage error={error()} plain />}
      </Show>
      <Show when={props.preview.result()}>
        {(value) => {
          const activeLimit = () =>
            value().limits.find(
              (row) => row.account_id === value().active?.account_id,
            );
          const reason = () =>
            props.showBlocked !== false ||
            activeLimit()?.gates.some((gate) => gate.gate.state === "at")
              ? value().reason
              : undefined;
          const actionHref = () => {
            if (reason() === "account_held") return holdsHref();
            if (reason() !== "signed_out") return props.editHref;
            const id = value().skipped.find(
              (row) => row.reason === "signed_out",
            )?.account_id;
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
                        {(gate) => <PlanGate value={gate} />}
                      </For>
                    </Show>
                  </div>
                )}
              </Show>
              <Show when={value().next}>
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
                    {text[next().transition]}
                  </p>
                )}
              </Show>
              <Show when={reason()}>
                {(reason) => (
                  <p role="status">
                    {text.blocked(
                      props.role,
                      planReason(
                        reason(),
                        reasonClient(value(), props.preview.accounts()),
                      ),
                    )}
                    {/* An overloaded model has no reset to name. */}
                    <Show
                      when={reason() !== "capacity_block" && value().retry_at}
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

export function PlanGate(props: { value: Gate }) {
  const gate = () => props.value.gate;
  const amount = () => gate().percent;
  const windowName = () =>
    props.value.kind === "five_hour_share" ? text.shortWindow : text.weekWindow;
  return (
    <div class="account-plan-usage">
      <Show when={amount() !== null}>
        <span>
          {props.value.kind === "overflow_maximum"
            ? text.total(strings.number(amount() ?? 0))
            : text.use(
                windowName(),
                strings.number(amount() ?? 0),
                props.value.limit_percent === null
                  ? null
                  : strings.number(props.value.limit_percent),
              )}
        </span>
      </Show>
      <Show
        when={
          props.value.kind !== "overflow_maximum" &&
          props.value.vendor_percent !== null
        }
      >
        <span>
          {text.total(strings.number(props.value.vendor_percent ?? 0))}
        </span>
      </Show>
      <Show
        when={
          gate().state === "at" ||
          gate().state === "unknown" ||
          amount() === null
        }
      >
        <span>
          {gate().state === "at"
            ? text.spent
            : gate().state === "unknown"
              ? text.noWindow
              : text.unknown}
        </span>
      </Show>
      <Show when={gate().resets_at}>
        {(at) => <span>{text.reset(strings.usage.moment(at()))}</span>}
      </Show>
    </div>
  );
}

/** A role header and its dialogue share the same projected, durable outcome. */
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
  const [read, setRead] = createSignal<{
    project: string;
    mode: PlanMode;
    atLimit?: PlanAtLimit;
  }>();
  const { projectId } = input;
  createEffect(
    () => {
      const actions = input.actions();
      const project = projectId();
      return {
        actions: actions?.planAvailable() ? actions : null,
        project,
        revision: project && actions?.projectRevision(project),
        asked: input.asked?.(),
      };
    },
    ({ actions, project }) => {
      if (!project || !actions) {
        setRead(undefined);
        return;
      }
      let active = true;
      const answer = (mode: PlanMode, plan?: Plan | null) => {
        if (active)
          setRead({
            project,
            mode,
            atLimit: plan ? atLimitOf(plan) : undefined,
          });
      };
      void actions.getPlan(project).then(
        (saved) =>
          saved.mode === "managed"
            ? answer("managed", saved.plan)
            : answer("none"),
        () => answer("unknown"),
      );
      return () => {
        active = false;
      };
    },
  );
  const mode = (): PlanMode => {
    const project = projectId();
    if (!project || !input.actions()?.planAvailable()) return "none";
    const last = read();
    return last?.project === project ? last.mode : "loading";
  };
  return {
    mode,
    /** Unknown while the plan is not read. */
    atLimit: () => (mode() === "managed" ? read()?.atLimit : undefined),
  };
}

export function useRoleAccountPlan(input: {
  actions: () => AccountActions | null;
  terminal: () => Common_Terminal | undefined;
}) {
  const projectId = () => input.terminal()?.project_id ?? undefined;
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
      ] as const;
    },
  });
  const name = (id: string) =>
    input
      .actions()
      ?.list()
      .find((row) => row.id === id)?.label ?? text.removed;
  const outcome = () => {
    const result = preview.result()?.outcome;
    if (!result) return undefined;
    if (!result.done) {
      const role = strings.terminal.role;
      if (result.failure === "rolled_back") return role.moveRolledBack;
      if (result.failure === "old_lost") return role.moveOldLost;
      return result.transition === "handover"
        ? text.handoverFailed
        : role.moveFailed;
    }
    const to = result.to_account_id
      ? name(result.to_account_id)
      : text.unavailable;
    const from = result.from_account_id
      ? name(result.from_account_id)
      : text.unavailable;
    return result.share_percent === null
      ? text.switched(to, from)
      : text.switchedShare(to, from, strings.number(result.share_percent));
  };
  return {
    mode,
    enabled,
    atLimit,
    preview,
    name,
    outcome,
  };
}
