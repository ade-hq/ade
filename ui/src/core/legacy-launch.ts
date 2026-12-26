import { createEffect, createMemo, createSignal } from "solid-js";
import type { AccountActions } from "../data/projects-source";
import type { Args, Result } from "../ipc/wire";
import { strings } from "../strings";
import {
  accountCostHint,
  changedAccount,
  type LaunchSession,
} from "./launch-account";
import { isOwnServerModel } from "./roster-model";

export type AccountResolution = Result<"account.resolve">;
export type ResolveLaunch = Args<"account.resolve">;
export type ShownResolution = {
  request: ResolveLaunch;
  session: LaunchSession;
  resolution: AccountResolution;
};
type Retry = {
  error: unknown;
  previous: ShownResolution;
  pending: boolean;
  next?: AccountResolution;
};

const text = strings.core.launchAccount;

export function hasBinding(
  resolution: AccountResolution | undefined,
): resolution is AccountResolution {
  const binding = resolution?.binding;
  return Boolean(
    binding?.account_id &&
    binding.account_id === resolution?.account?.id &&
    ["explicit", "role", "project", "client_default"].includes(
      binding.resolved_by,
    ),
  );
}

function requestKey(args: ResolveLaunch) {
  return JSON.stringify([
    args.project_id,
    args.role_id,
    args.client,
    args.account_id,
  ]);
}

export function describeResolution(
  resolution: AccountResolution | undefined,
  session: LaunchSession,
  model?: string | null,
) {
  if (!hasBinding(resolution)) return undefined;
  const { account, binding } = resolution;
  const source = binding.resolved_by;
  const labels = {
    role: text.roleAccount,
    project: text.projectAccount,
    client_default: text.defaultAccount,
  };
  const line =
    source === "explicit"
      ? session === "resume"
        ? text.sameChosen(account.label)
        : text.newChosen(account.label)
      : session === "resume"
        ? text.continuesOn(account.label, labels[source])
        : text.startsOn(account.label, labels[source]);
  return {
    line,
    cost: isOwnServerModel(model ?? undefined)
      ? undefined
      : accountCostHint(account),
  };
}

/** The same refreshed answer feeds the retry sentence, the account line and the next press. */
export function createResolutionRetry(actions: () => AccountActions | null) {
  const [retry, setRetry] = createSignal<Retry>();
  function refresh(error: unknown, previous: ShownResolution | undefined) {
    const id = changedAccount(error);
    const accounts = actions();
    if (!id || !accounts || !previous) return;
    const pending: Retry = { error, previous, pending: true };
    setRetry(pending);
    const finish = (next?: AccountResolution) => {
      if (retry() !== pending) return;
      const matches =
        accounts === actions() &&
        hasBinding(next) &&
        next.binding.account_id === id &&
        (previous.session === "new" ||
          previous.resolution.binding.account_id === id);
      setRetry({
        ...pending,
        pending: false,
        next: matches ? next : undefined,
      });
    };
    void accounts.resolve(previous.request).then(finish, () => finish());
  }
  return { retry, refresh };
}

export function matchingResolutionRetry(
  retry: Retry | undefined,
  error: unknown,
  request: ResolveLaunch | undefined,
  session: LaunchSession,
) {
  return retry &&
    retry.error === error &&
    request &&
    requestKey(retry.previous.request) === requestKey(request) &&
    retry.previous.session === session
    ? retry
    : undefined;
}

/** A legacy lookup supplies text and an expectation. It never controls launch admission. */
export function createLegacyResolution(input: {
  actions: () => AccountActions | null;
  request: () => ResolveLaunch | undefined;
  session: () => LaunchSession;
  current?: () => string | undefined;
  refusal: () => unknown;
  retry: () => Retry | undefined;
  version?: () => unknown;
  /** The form already resolved the order to populate its available programs. */
  order?: () => { resolution?: AccountResolution } | undefined;
}) {
  const key = createMemo(() => {
    const args = input.request();
    return args && requestKey(args);
  });
  const retried = () => {
    const retry = input.retry();
    return retry &&
      retry.error === input.refusal() &&
      requestKey(retry.previous.request) === key() &&
      retry.previous.session === input.session()
      ? retry
      : undefined;
  };
  const [answer, setAnswer] = createSignal<{
    actions: AccountActions;
    key: string;
    resolution: AccountResolution;
  }>();
  createEffect(
    () => ({
      actions: input.actions(),
      key: key(),
      version: input.version?.(),
      retry: retried() !== undefined,
      hasOrder: input.order?.() !== undefined,
    }),
    ({ actions, key, retry, hasOrder }) => {
      setAnswer(undefined);
      const args = input.request();
      if (!actions || !key || !args || retry || hasOrder) return;
      let active = true;
      void actions.resolve(args).then(
        (resolution) => {
          if (active && hasBinding(resolution))
            setAnswer({ actions, key, resolution });
        },
        () => undefined,
      );
      return () => {
        active = false;
      };
    },
  );
  const shown = (): ShownResolution | undefined => {
    const request = input.request();
    if (!request) return undefined;
    const held = answer();
    const retry = retried();
    const order = input.order?.();
    const resolution = retry
      ? retry.next
      : order
        ? order.resolution
        : held?.key === key() && held?.actions === input.actions()
          ? held.resolution
          : undefined;
    const session = input.session();
    return resolution &&
      hasBinding(resolution) &&
      (session === "new" || resolution.binding.account_id === input.current?.())
      ? { request, session, resolution }
      : undefined;
  };
  return { shown, retrying: () => retried() !== undefined };
}
