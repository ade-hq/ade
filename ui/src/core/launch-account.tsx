// The account a role starts on in a project with a plan (accounts.md 3.4): said before the press,
// sent with it, and what a refusal offers when the account the person chose cannot start.
import { Show, createEffect, createSignal } from "solid-js";
import type { AccountActions } from "../data/projects-source";
import { CoreError } from "../ipc/client";
import type { Args, Result } from "../ipc/wire";
import { strings } from "../strings";
import type { ProjectTerminalActions } from "./ProjectTerminals";

const text = strings.core.launchAccount;

type Asked = Args<"account.plan.preview">;
export type LaunchPreview = Result<"account.plan.preview">;
export type LaunchSession = "new" | "resume";
type Name = (accountId: string) => string;

export function accountName(actions: AccountActions | null, id: string) {
  return (
    actions?.list().find((account) => account.id === id)?.label ??
    strings.accounts.start.unknownAccount
  );
}

/**
 * What the core would start, asked while `args` gives a press to ask about. An answer stays only
 * for the press it was asked for: another one is never shown or sent in its place.
 */
export function createLaunchPreview(input: {
  actions: () => AccountActions | null;
  args: () => Asked | undefined;
  /** Whatever can change the answer besides the press itself. */
  version: () => unknown;
}) {
  const [answer, setAnswer] = createSignal<{
    key: string;
    preview?: LaunchPreview;
  }>();
  const key = () => {
    const args = input.args();
    return args && JSON.stringify(args);
  };
  createEffect(
    () => ({
      actions: input.actions(),
      key: key(),
      version: input.version(),
    }),
    ({ actions, key }) => {
      if (!actions || !key) return;
      let active = true;
      actions.previewPlan(JSON.parse(key) as Asked).then(
        (preview) => {
          if (active) setAnswer({ key, preview });
        },
        // The press goes without the account then, and the core still picks it.
        () => {
          if (active) setAnswer({ key });
        },
      );
      return () => {
        active = false;
      };
    },
  );
  const own = () => {
    const held = answer();
    return held && held.key === key() ? held : undefined;
  };
  return {
    preview: () => own()?.preview,
    loading: () => key() !== undefined && own() === undefined,
  };
}

/** The account the press starts on. `byPlan`: the person goes back to the plan. */
export function shownAccount(
  preview: LaunchPreview | undefined,
  byPlan = false,
): string | undefined {
  const choice = byPlan ? undefined : preview?.choice;
  return choice?.applies ? choice.account_id : preview?.next?.account_id;
}

/** What the press sends of the account it showed. */
export function shownArgs(preview: LaunchPreview | undefined) {
  const account = shownAccount(preview);
  return account ? { expect_account_id: account } : {};
}

/** The first item of an account list: the plan and the account it gives now. */
export function planItem(preview: LaunchPreview | undefined, name: Name) {
  if (!preview) return strings.accounts.plan.title;
  const next = preview.next;
  return next ? text.byPlan(name(next.account_id)) : text.byPlanNone;
}

export function choiceReason(reason: unknown, until: unknown): string {
  const words = text.reasons;
  const at = typeof until === "string" ? until : undefined;
  switch (reason) {
    case "vendor_limit_reached":
    case "restore_limit":
    case "reading_full":
    case "left_on_limit":
      return at ? words.limitUntil(at) : words.limit;
    case "ceiling_reached":
      return words.ceiling;
    case "share_reached":
      return words.share;
    case "overflow_maximum_exceeded":
      return words.reserve;
    case "vendor_limit_unknown":
    case "ceiling_unknown":
    case "share_unknown":
    case "overflow_maximum_unknown":
    case "reading_unknown":
      return words.unread;
    case "account_held":
      return at ? words.held(at) : words.unavailable;
    case "signed_out":
    case "expired":
      return words.signedOut;
    default:
      return words.unavailable;
  }
}

/** The line under an action, before the press. */
export function launchLine(
  preview: LaunchPreview | undefined,
  session: LaunchSession,
  current: string | undefined,
  name: Name,
): string | undefined {
  if (!preview) return undefined;
  const { choice, next } = preview;
  if (choice?.applies) {
    const account = name(choice.account_id);
    if (choice.reason)
      return text.chosenBlocked(
        account,
        choiceReason(choice.reason, choice.retry_at),
      );
    return session === "new"
      ? text.newChosen(account)
      : text.sameChosen(account);
  }
  if (!next) return text.byPlanNone;
  const account = name(next.account_id);
  if (session === "new") return text.newByPlan(account);
  if (choice) return text.sameNotCarried(account, name(choice.account_id));
  return current && current !== next.account_id
    ? text.sameMoved(account)
    : text.same(account);
}

function details(error: unknown): Record<string, unknown> {
  return error instanceof CoreError ? error.payload.details : {};
}

/** The account that would have started instead of the one the form showed. */
export function changedAccount(error: unknown): string | undefined {
  const { reason, account_id } = details(error);
  return reason === "account_changed" && typeof account_id === "string"
    ? account_id
    : undefined;
}

/** A refusal about the account in words; undefined for every other error. */
export function launchErrorText(error: unknown, name: Name) {
  const { reason, chosen_by, account_id, expected_account_id, ...rest } =
    details(error);
  if (typeof account_id !== "string") return undefined;
  if (chosen_by === "person")
    return text.refused(
      name(account_id),
      choiceReason(reason, rest.until ?? rest.resets_at ?? rest.retry_at),
    );
  return reason === "account_changed" && typeof expected_account_id === "string"
    ? text.changed(name(expected_account_id), name(account_id))
    : undefined;
}

/** The start or the relaunch that was refused, to send it again by the plan. */
export type AttemptedLaunch =
  | {
      op: "agent.start";
      args: Args<"agent.start">;
      onSuccess?: (result: Result<"agent.start">) => void;
    }
  | { op: "agent.relaunch"; args: Args<"agent.relaunch"> };

/** The person's account cannot start, or the account changed: nothing started, and what to do. */
export function LaunchRefusal(props: {
  controls: ProjectTerminalActions;
  error: unknown;
  line: string;
}) {
  const name = (id: string) => accountName(props.controls.accounts(), id);
  const role = () => {
    const { chosen_by, role_id } = details(props.error);
    return chosen_by === "person" && typeof role_id === "string"
      ? role_id
      : undefined;
  };
  const planned = createLaunchPreview({
    actions: props.controls.accounts,
    args: () => {
      const role_id = role();
      const attempted = props.controls.attemptedLaunch();
      if (!role_id || !attempted) return undefined;
      const project_id = props.controls.projectId();
      if (attempted.op === "agent.start")
        return { project_id, role_id, session: "new" };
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
    version: () => props.controls.accounts()?.list(),
  });
  const next = () => planned.preview()?.next?.account_id;
  const startByPlan = (account: string) => {
    const attempted = props.controls.attemptedLaunch();
    if (!attempted) return;
    const plan = { by_plan: true, expect_account_id: account };
    if (attempted.op === "agent.start")
      props.controls.mutateRole(
        attempted.op,
        { ...attempted.args, ...plan },
        attempted.onSuccess,
      );
    else
      props.controls.mutateRole(attempted.op, { ...attempted.args, ...plan });
  };
  const hasTab = () =>
    props.controls.terminals().some((tab) => tab.agent?.role_id === role());
  return (
    <div class="core-error launch-refusal" role="alert">
      <p>{props.line}</p>
      <Show when={role()}>
        {(roleId) => (
          <>
            <Show
              when={next()}
              fallback={
                <Show when={planned.preview()}>
                  <p>{text.planNoRoom}</p>
                </Show>
              }
            >
              {(account) => (
                <>
                  <button
                    type="button"
                    class="primary"
                    disabled={props.controls.busy()}
                    onClick={() => startByPlan(account())}
                  >
                    {text.startByPlan(name(account()))}
                  </button>
                  <p class="muted">{text.startByPlanNote}</p>
                </>
              )}
            </Show>
            <Show when={hasTab()}>
              <button
                type="button"
                class="quiet"
                disabled={props.controls.busy()}
                onClick={() => props.controls.askAccount(roleId())}
              >
                {text.chooseAnother}
              </button>
            </Show>
          </>
        )}
      </Show>
    </div>
  );
}
