import { createEffect, createMemo, createSignal, onCleanup } from "solid-js";
import { sameStamp } from "../data/kept";
import type { AccountActions } from "../data/projects-source";
import { CoreError } from "../ipc/client";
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
  waiting: boolean;
  next?: AccountResolution;
};

const text = strings.core.launchAccount;

/** How long a form waits for the account of its launch order before it lets go. */
export const DEFAULT_ACCOUNT_WAIT_MS = 5_000;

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

export const sameResolutionRequest = (a: ResolveLaunch, b: ResolveLaunch) =>
  requestKey(a) === requestKey(b);

export const legacyDefault = (
  accounts: AccountActions | null,
  client: ResolveLaunch["client"] | undefined,
) =>
  client &&
  accounts
    ?.list()
    .find((account) => account.client === client && account.is_default);

export function liveResolution(
  resolution: AccountResolution,
  actions: AccountActions | null,
) {
  const account = actions
    ?.list()
    .find((account) => account.id === resolution.account.id);
  return account ? { ...resolution, account } : resolution;
}

export function resolutionLine(
  resolution: AccountResolution,
  session: LaunchSession,
  name = resolution.account.label,
) {
  const source = resolution.binding.resolved_by;
  const labels = {
    role: text.roleAccount,
    project: text.projectAccount,
    client_default: text.defaultAccount,
  };
  return source === "explicit"
    ? session === "resume"
      ? text.sameChosen(name)
      : text.newChosen(name)
    : session === "resume"
      ? text.continuesOn(name, labels[source])
      : text.startsOn(name, labels[source]);
}

export function describeResolution(
  resolution: AccountResolution | undefined,
  session: LaunchSession,
  model?: string | null,
) {
  if (!hasBinding(resolution)) return undefined;
  return {
    line: resolutionLine(resolution, session),
    cost: accountCostHint(resolutionCostAccount(resolution, model)),
  };
}

export function resolutionCostAccount(
  resolution: AccountResolution | undefined,
  model?: string | null,
) {
  return hasBinding(resolution) && !isOwnServerModel(model ?? undefined)
    ? resolution.account
    : undefined;
}

/** The same refreshed answer feeds the retry sentence, the account line and the next press. */
export function createResolutionRetry(
  actions: () => Pick<AccountActions, "resolve"> | null,
) {
  const [retries, setRetries] = createSignal<ReadonlyMap<string, Retry>>(
    new Map(),
  );
  const timers = new Map<string, ReturnType<typeof setTimeout>>();
  onCleanup(() => {
    for (const timer of timers.values()) clearTimeout(timer);
  });
  const remember = (role: string, retry: Retry) =>
    setRetries((held) => new Map(held).set(role, retry));
  const retry = (error: unknown) =>
    error
      ? [...retries().values()].find((entry) => entry.error === error)
      : undefined;
  function refresh(error: unknown, previous: ShownResolution | undefined) {
    const id = changedAccount(error);
    const accounts = actions();
    const role = previous?.request.role_id;
    if (!previous || !role) return;
    if (
      !id &&
      !(
        error instanceof CoreError &&
        error.payload.details.reason === "account_changed"
      )
    )
      return;
    clearTimeout(timers.get(role));
    const pending: Retry = { error, previous, waiting: true };
    remember(role, pending);
    const finish = (next?: AccountResolution) => {
      if (retries().get(role) !== pending) return;
      clearTimeout(timers.get(role));
      timers.delete(role);
      const matches =
        accounts === actions() &&
        hasBinding(next) &&
        (!id || next.binding.account_id === id);
      remember(role, {
        ...pending,
        waiting: false,
        next: matches ? next : undefined,
      });
    };
    if (!accounts) return finish();
    timers.set(
      role,
      setTimeout(() => finish(), 5_000),
    );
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
    sameResolutionRequest(retry.previous.request, request) &&
    retry.previous.session === session
    ? retry
    : undefined;
}

/** A legacy lookup supplies text and an expectation for the request that produced them. */
export function createLegacyResolution(input: {
  actions: () => AccountActions | null;
  request: () => ResolveLaunch | undefined;
  session: () => LaunchSession;
  current?: () => string | undefined;
  refusal: () => unknown;
  retry: (error: unknown) => Retry | undefined;
  version?: () => unknown;
  /** `loading` ends after this long without an answer. A later answer still counts. */
  waitMs?: number;
  /** The form already resolved the order to populate its available programs. */
  order?: () => { resolution?: AccountResolution } | undefined;
}) {
  const key = createMemo(() => {
    const args = input.request();
    return args && JSON.stringify([requestKey(args), input.session()]);
  });
  const defaultAccount = createMemo(() => {
    const account = legacyDefault(input.actions(), input.request()?.client);
    return (
      account &&
      JSON.stringify([
        account.id,
        account.home.state,
        account.home.changed,
        account.sign_in.state,
        account.sign_in.method,
      ])
    );
  });
  const retried = () => {
    const error = input.refusal();
    return matchingResolutionRetry(
      input.retry(error),
      error,
      input.request(),
      input.session(),
    );
  };
  const [answer, setAnswer] = createSignal<{
    actions: AccountActions;
    key: string;
    connection: unknown;
    resolution: AccountResolution;
    refusal: unknown;
    readAt?: number;
  }>();
  const [revision, setRevision] = createSignal(0);
  const [waiting, setWaiting] = createSignal(false);
  const [settled, setSettled] = createSignal<readonly unknown[]>();
  const [waited, setWaited] = createSignal<readonly unknown[]>();
  const [refused, setRefused] = createSignal<{
    stamp: readonly unknown[];
    error: unknown;
  }>();
  let timer: ReturnType<typeof setTimeout> | undefined;
  const finishReading = () => {
    clearTimeout(timer);
    setWaiting(false);
  };
  onCleanup(() => clearTimeout(timer));
  const request = createMemo(
    () =>
      [
        input.actions(),
        key(),
        input.actions()?.shownConnection(),
        retried() !== undefined,
        input.order?.() !== undefined,
        defaultAccount(),
        input.version?.(),
        revision(),
      ] as const,
    { equals: sameStamp },
  );
  createEffect(request, (stamp) => {
    const [actions, key, connection, retry, hasOrder] = stamp;
    setAnswer((held) =>
      held?.actions === actions &&
      held?.key === key &&
      held.connection === connection
        ? { ...held, readAt: undefined }
        : undefined,
    );
    const args = input.request();
    if (!actions || !key || !args || retry || hasOrder) return finishReading();
    const refusal = input.refusal();
    let active = true;
    const wait =
      input.waitMs === undefined
        ? undefined
        : setTimeout(() => setWaited(stamp), input.waitMs);
    void actions.resolve(args).then(
      (resolution) => {
        clearTimeout(wait);
        if (!active || request() !== stamp) return;
        setAnswer(
          hasBinding(resolution) &&
            resolution.binding.client === args.client &&
            (!args.account_id ||
              resolution.binding.account_id === args.account_id)
            ? {
                actions,
                key,
                connection,
                resolution,
                refusal,
                readAt: performance.now(),
              }
            : undefined,
        );
        setSettled(stamp);
        finishReading();
      },
      (error: unknown) => {
        clearTimeout(wait);
        if (!active || request() !== stamp) return;
        setAnswer(undefined);
        setRefused({ stamp, error });
        setSettled(stamp);
        finishReading();
      },
    );
    return () => {
      active = false;
      clearTimeout(wait);
    };
  });
  const shown = (): ShownResolution | undefined => {
    const request = input.request();
    if (!request) return undefined;
    const held = answer();
    const retry = retried();
    const order = input.order?.();
    const resolution = retry
      ? (retry.next ?? retry.previous.resolution)
      : order
        ? order.resolution
        : held?.key === key() &&
            held?.actions === input.actions() &&
            held?.connection === input.actions()?.shownConnection()
          ? held.resolution
          : undefined;
    const session = input.session();
    return resolution &&
      hasBinding(resolution) &&
      (session === "new" || resolution.binding.account_id === input.current?.())
      ? {
          request,
          session,
          resolution: liveResolution(resolution, input.actions()),
        }
      : undefined;
  };
  const pending = () => {
    const stamp = request();
    const [actions, key, , retry, hasOrder] = stamp;
    return Boolean(
      actions && key && !retry && !hasOrder && settled() !== stamp,
    );
  };
  return {
    shown,
    waiting,
    pending,
    /** Asked and not answered, for at most `waitMs`. */
    loading: () => pending() && waited() !== request(),
    /** The core's own refusal of the current question. */
    refused: () => {
      const held = refused();
      return held?.stamp === request() ? held.error : undefined;
    },
    readAgain() {
      clearTimeout(timer);
      setWaiting(true);
      timer = setTimeout(finishReading, 5_000);
      setAnswer(undefined);
      setRevision((value) => value + 1);
    },
    afterRefusal: () =>
      answer()?.refusal === input.refusal() && answer()?.readAt !== undefined
        ? shown()
        : undefined,
    fresh(maxAge: number) {
      const held = answer();
      const at = held?.readAt;
      return at !== undefined &&
        performance.now() - at < maxAge &&
        held?.actions === input.actions() &&
        held?.connection === input.actions()?.shownConnection() &&
        held?.key === key() &&
        !retried() &&
        !input.order?.()
        ? shown()
        : undefined;
    },
    retry: retried,
  };
}
