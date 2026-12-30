// The error of a start. When the account the person chose cannot start, or it changed since the form
// showed it, nothing has started, and the person decides what to do (accounts.md 3.4).
import type { JSX } from "@solidjs/web";
import { createEffect, createSignal, onSettled, Show } from "solid-js";
import { accountErrorText } from "../accounts/errors";
import { projectLimitPolicyHref } from "../accounts/LimitPolicySettings";
import { ExtraChargesDialog } from "../accounts/ExtraCharges";
import { moveChargeCheck } from "../accounts/extra-charges";
import {
  refusedCeiling,
  standingCeiling,
  unmeasured,
} from "../accounts/unmeasured";
import type { AccountActions } from "../data/projects-source";
import { requireFreshEnter } from "../shell/press";
import { followInApp } from "../shell/section-list";
import { strings } from "../strings";
import { useWaiting } from "../waiting/waiting";
import type { ErrorTexts } from "./errors";
import {
  byHandText,
  overloadedText,
  planRefusalText,
  slowedText,
} from "./holds";
import {
  accountName,
  askedClient,
  changedAccount,
  resumeAfterChange,
  createLaunchPreview,
  details,
  isOverloaded,
  isPaused,
  launchErrorText,
  namedArgs,
  type AttemptedLaunch,
} from "./launch-account";
import {
  ActionError,
  ErrorMessage,
  createAction,
  useCore,
  type AnswerView,
} from "./parts";
import type { ProjectTerminalActions } from "./ProjectTerminals";

const text = strings.core.launchAccount;

/** The person's account cannot start, or the account changed: nothing started, and what to do. */
function LaunchRefusal(props: {
  controls: ProjectTerminalActions;
  error: unknown;
  line: string;
  /** The refused request; without it the refusal offers no start by the plan. */
  attempted: AttemptedLaunch | undefined;
  /** Sends the request again by the plan, on the account the button names. */
  byPlan: (plan: ByPlan) => void;
  chooseAccount?: (roleId: string) => void;
  place?: AnswerView["place"];
  onPlanOffered?: (offered: boolean) => void;
  children?: JSX.Element;
  /** The line's cause is gone: it takes the text's own colour. */
  settled?: boolean;
}) {
  const name = (id: string) => accountName(props.controls.accounts(), id);
  /** The person had gone back to the plan, and it gives another account by now. */
  const moved = () =>
    props.attempted?.args.by_plan ? changedAccount(props.error) : undefined;
  const resume = () => resumeAfterChange(props.attempted, props.error);
  const refusedRole = () => {
    const { chosen_by, role_id } = details(props.error);
    return chosen_by === "person" && typeof role_id === "string"
      ? role_id
      : undefined;
  };
  const role = () => {
    const attempted = props.attempted;
    return moved() && attempted?.op === "agent.relaunch"
      ? attempted.args.role_id
      : refusedRole();
  };
  const planned = createLaunchPreview({
    actions: props.controls.accounts,
    args: () => {
      const role_id = resume()?.role ?? refusedRole();
      const attempted = props.attempted;
      if (!role_id || !attempted) return undefined;
      const project_id = props.controls.projectId();
      // The button sends the model of the refused start again, so the account is the one for it.
      if (attempted.op === "agent.start")
        return {
          project_id,
          role_id,
          session: "new",
          ...askedClient(attempted.args),
          ...namedArgs(attempted.args),
        };
      const { session, client, model, effort } = attempted.args;
      return {
        project_id,
        role_id,
        session,
        ...(client ? { client } : {}),
        ...(model ? { model } : {}),
        ...(effort ? { effort } : {}),
      };
    },
    version: () => [props.controls.accounts()?.list(), props.error],
  });
  const next = () => {
    const retry = resume();
    return retry
      ? retry.offer(planned.currentPreview())
      : (moved() ?? planned.preview()?.next?.account_id);
  };
  createEffect(
    () => Boolean(next()),
    (offered) => {
      props.onPlanOffered?.(offered);
      return () => props.onPlanOffered?.(false);
    },
  );
  /** The role, when it has a tab whose header opens the list of accounts. */
  const tabRole = () => {
    const id = role();
    return id &&
      props.controls.terminals().some((tab) => tab.agent?.role_id === id)
      ? id
      : undefined;
  };
  return (
    <div
      class="core-error launch-refusal press-answer"
      role="alert"
      ref={(element) => props.place?.(element)}
    >
      <p class={props.settled ? "core-error-settled" : undefined}>
        {props.line}
      </p>
      {props.children}
      <Show
        when={next()}
        fallback={
          <Show when={!resume() && planned.preview()}>
            <p>
              {isPaused(planned.preview())
                ? tabRole()
                  ? strings.core.paused.noPlan
                  : strings.core.paused.noPlanHere
                : isOverloaded(planned.preview())
                  ? text.planOverloaded(
                      planned.preview()?.retry_at ?? undefined,
                    )
                  : text.planNoRoom}
            </p>
          </Show>
        }
      >
        {(account) => (
          <>
            <button
              type="button"
              class="primary"
              disabled={props.controls.busy()}
              ref={requireFreshEnter}
              onClick={() =>
                props.byPlan({
                  by_plan: true,
                  expect_account_id: account(),
                })
              }
            >
              {text.startByPlan(name(account()))}
            </button>
            <Show when={!resume()}>
              <p class="muted">{text.startByPlanNote}</p>
            </Show>
          </>
        )}
      </Show>
      <Show when={tabRole()}>
        {(id) => (
          <button
            type="button"
            class="quiet"
            disabled={props.controls.busy()}
            onClick={() =>
              (props.chooseAccount ?? props.controls.askAccount)(id())
            }
          >
            {text.chooseAnother}
          </button>
        )}
      </Show>
    </div>
  );
}

type ByPlan = { by_plan: true; expect_account_id: string };

/** Takes off a ceiling that nothing can check; the person then starts again. */
function RemoveCeiling(props: { accounts: AccountActions; accountId: string }) {
  const action = createAction(useCore());
  return (
    <>
      <button
        type="button"
        class="quiet"
        disabled={action.running()}
        onClick={() =>
          void action.run(() =>
            props.accounts.update({
              account_id: props.accountId,
              limit_ceiling_percent: null,
            }),
          )
        }
      >
        {strings.accounts.unmeasured.remove}
      </button>
      <ActionError action={action} texts={accountErrorText} />
    </>
  );
}

/** The error of a start or a relaunch: a refusal about its account offers what to do. */
export function StartError(props: {
  controls: ProjectTerminalActions;
  error: unknown;
  texts?: ErrorTexts;
  note?: string;
  /** Both for a request that did not go through `mutateRole`, as a replacement does not. */
  attempted?: AttemptedLaunch;
  byPlan?: (plan: ByPlan) => void;
  chooseAccount?: (roleId: string) => void;
  openAccountPicker?: () => void;
  /** Where the answer to a press stands: `place` of its createAnswerView. */
  place?: AnswerView["place"];
  /** Whether the refusal has a button that starts by the plan, for the form around it. */
  onPlanOffered?: (offered: boolean) => void;
}) {
  const waiting = useWaiting();
  createEffect(
    () => details(props.error).reason,
    (reason) => {
      if (
        reason === "codex_hooks_pending" ||
        reason === "codex_hook_proof_pending"
      )
        void waiting?.refreshCodexStarts();
    },
  );
  const attempted = () =>
    props.byPlan ? props.attempted : props.controls.attemptedLaunch();
  const listed = () => props.controls.accounts()?.list() ?? [];
  const moveCheck = () => moveChargeCheck(details(props.error), listed());
  const [checkingCharges, setCheckingCharges] = createSignal<string>();
  let chargesOpener: HTMLButtonElement | undefined;
  let refusal: HTMLElement | undefined;
  const place = (element: HTMLElement) => {
    refusal = element;
    element.tabIndex = -1;
    props.place?.(element);
  };
  /** The account whose ceiling, which nothing can check, refused this start. */
  const ceilingRefusal = (of: Record<string, unknown>) => {
    const { account_id, reason } = of;
    if (reason !== "ceiling_unknown") return undefined;
    const account = listed().find((each) => each.id === account_id);
    return unmeasured(account) ? account : undefined;
  };
  /** That account while its ceiling still stands. */
  const ceilingHeld = () => {
    const account = ceilingRefusal(details(props.error));
    return standingCeiling(account) === null ? undefined : account?.id;
  };
  /**
   * In place of the refusal's sentence once that account has no ceiling at all. It reads the
   * details it is given: words that stand without them would keep the core's message under them.
   */
  const lifted = (of: Record<string, unknown>) => {
    const account = ceilingRefusal(of);
    return account && account.limit_ceiling_percent == null
      ? strings.accounts.unmeasured.lifted
      : undefined;
  };
  const accountPicker = () => {
    if (props.openAccountPicker) return props.openAccountPicker;
    const launch = attempted();
    if (launch?.op !== "agent.relaunch") return undefined;
    const id = launch.args.role_id;
    return () => (props.chooseAccount ?? props.controls.askAccount)(id);
  };
  const copyTarget = () => {
    const { reason, account_id } = details(props.error);
    return reason === "claude_copy_approval" && typeof account_id === "string"
      ? accountName(props.controls.accounts(), account_id)
      : undefined;
  };
  const limitPolicyHref = () => {
    const { reason, project_id } = details(props.error);
    if (
      reason !== "project_threshold_reached" ||
      !props.controls.accounts()?.limitPolicy?.available()
    )
      return undefined;
    return projectLimitPolicyHref(
      typeof project_id === "string" ? project_id : props.controls.projectId(),
    );
  };
  const remedy = () => (
    <>
      <Show when={limitPolicyHref()}>
        {(href) => (
          <a href={href()} onClick={(event) => followInApp(event, href())}>
            {strings.accounts.limitPolicy.openSettings}
          </a>
        )}
      </Show>
      <Show when={copyTarget() ? accountPicker() : undefined}>
        {(open) => (
          <button
            type="button"
            class="quiet"
            ref={requireFreshEnter}
            onClick={() => open()()}
          >
            {strings.handover.title}
          </button>
        )}
      </Show>
      <Show when={details(props.error).choose_full_account === true}>
        <Show
          when={accountPicker()}
          fallback={<p>{text.chooseFullAccountHint}</p>}
        >
          {(open) => (
            <button type="button" class="quiet" onClick={() => open()()}>
              {text.chooseFullAccount}
            </button>
          )}
        </Show>
      </Show>
      <Show when={ceilingHeld()}>
        {(id) => (
          <Show when={props.controls.accounts()}>
            {(accounts) => (
              <RemoveCeiling accounts={accounts()} accountId={id()} />
            )}
          </Show>
        )}
      </Show>
    </>
  );
  /** A refusal stops nothing, so the role's earlier agent may still work. */
  const running = () => {
    const launch = attempted();
    const id =
      launch?.op === "agent.relaunch"
        ? launch.args.role_id
        : details(props.error).role_id;
    return (
      typeof id === "string" &&
      props.controls
        .terminals()
        .some((tab) => tab.agent?.role_id === id && tab.state === "running")
    );
  };
  const replacing = () => {
    const launch = attempted();
    return launch?.op === "agent.relaunch" && launch.replaces === true;
  };
  const resolutionRetry = () =>
    props.controls.launchResolutionRetry(props.error);
  const line = () => {
    const retry = resolutionRetry();
    if (retry?.next)
      return strings.core.launchAccount.resolvedChanged(
        retry.previous.resolution.account.label,
        retry.next.account.label,
      );
    const copy = copyTarget();
    if (copy) return strings.terminal.role.chooseCopyAccount(copy);
    const refusal = details(props.error);
    if (refusal.choose_full_account === true) {
      const retryAt =
        typeof refusal.retry_at === "string" ? refusal.retry_at : undefined;
      return refusal.reason === "no_default"
        ? text.noPlanLimits(retryAt)
        : strings.core.planRefused.limits(running(), retryAt, replacing());
    }
    const words = launchErrorText(
      props.error,
      (id) => accountName(props.controls.accounts(), id),
      running(),
      replacing(),
      (id) => listed().find((account) => account.id === id)?.client,
    );
    return words && (lifted(details(props.error)) ?? words);
  };
  const texts: ErrorTexts = (code, details) =>
    lifted(details) ??
    (details.what === "local_role" &&
    details.reason === "local_server" &&
    attempted()?.op === "agent.relaunch" &&
    !running()
      ? strings.terminal.single.local.stopped
      : undefined) ??
    refusedCeiling(code, details, listed()) ??
    // A note says by itself that the earlier agent works on.
    (running() && !props.note
      ? (overloadedText(code, details, true, replacing()) ??
        slowedText(code, details, true, replacing()) ??
        planRefusalText(code, details, true, replacing()))
      : undefined) ??
    props.texts?.(code, details);
  const settled = () => Boolean(lifted(details(props.error)));
  const again = (plan: ByPlan) => {
    if (props.byPlan) {
      props.byPlan(plan);
      return;
    }
    const launch = attempted();
    if (launch?.op === "agent.start")
      props.controls.mutateRole(
        launch.op,
        { ...launch.args, ...plan },
        launch.onSuccess,
      );
    else if (launch)
      props.controls.mutateRole(
        launch.op,
        { ...launch.args, ...plan },
        undefined,
        undefined,
        launch.replaces,
      );
  };
  const standardRefusal = () => (
    <Show
      when={line()}
      fallback={
        <ErrorMessage
          error={props.error}
          texts={texts}
          note={props.note}
          place={place}
          settled={settled()}
        >
          <Show when={byHandText(details(props.error), listed())}>
            {(line) => <p>{line()}</p>}
          </Show>
          {remedy()}
        </ErrorMessage>
      }
    >
      {(words) => (
        <LaunchRefusal
          controls={props.controls}
          error={props.error}
          line={words()}
          attempted={attempted()}
          byPlan={again}
          chooseAccount={props.chooseAccount}
          place={place}
          onPlanOffered={props.onPlanOffered}
          settled={settled()}
        >
          {remedy()}
        </LaunchRefusal>
      )}
    </Show>
  );
  return (
    <>
      <Show when={moveCheck()} fallback={standardRefusal()}>
        {(check) => (
          <div
            class="core-error launch-refusal press-answer"
            role="alert"
            ref={place}
          >
            <p>{check().line}</p>
            <Show when={props.note}>{(note) => <p>{note()}</p>}</Show>
            <button
              type="button"
              class="quiet"
              aria-haspopup="dialog"
              onClick={({ currentTarget }) => {
                chargesOpener = currentTarget;
                setCheckingCharges(check().accountId);
              }}
            >
              {strings.accounts.extraCharges.check}
            </button>
          </div>
        )}
      </Show>
      <Show when={checkingCharges() ? props.controls.accounts() : undefined}>
        {(actions) => (
          <ExtraChargesDialog
            actions={actions()}
            accountId={checkingCharges()}
            onClose={() => {
              setCheckingCharges(undefined);
              onSettled(() =>
                (chargesOpener?.isConnected ? chargesOpener : refusal)?.focus({
                  preventScroll: true,
                }),
              );
            }}
          />
        )}
      </Show>
    </>
  );
}
