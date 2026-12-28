import { createEffect, createMemo, createSignal, onCleanup } from "solid-js";
import type { AccountActions } from "../data/projects-source";
import { CoreError } from "../ipc/client";
import type { Args, Result } from "../ipc/wire";
import { strings } from "../strings";
import { reasonText } from "./errors";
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
  next?: AccountResolution;
};

const text = strings.core.launchAccount;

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

/** The first press on an unnamed account only reads the launch order. */
export function createStartAccountCheck(
  actions: () => AccountActions | null,
  request: () => ResolveLaunch | undefined,
) {
  const args = createMemo(request, {
    equals: (a, b) => (a && b ? sameResolutionRequest(a, b) : a === b),
  });
  const defaultId = createMemo(
    () => legacyDefault(actions(), args()?.client)?.id,
  );
  const scope = createMemo(() => {
    const owner = actions();
    const current = args();
    if (!owner || !current?.project_id) return undefined;
    owner.projectRevision(current.project_id);
    defaultId();
    return { owner, args: current };
  });
  const [result, setResult] = createSignal<{
    check: { scope: NonNullable<ReturnType<typeof scope>> };
    waiting: boolean;
    resolution?: AccountResolution;
    refusal?: CoreError;
  }>();
  const current = () => {
    const answer = result();
    return answer?.check.scope === scope() ? answer : undefined;
  };
  let timer: ReturnType<typeof setTimeout> | undefined;
  onCleanup(() => {
    clearTimeout(timer);
    setResult(undefined);
  });
  return {
    check() {
      const context = scope();
      if (!context || current()?.waiting) return;
      clearTimeout(timer);
      const check = { scope: context };
      setResult({ check, waiting: true });
      const finish = (resolution?: AccountResolution, refusal?: CoreError) => {
        if (current()?.check !== check) return;
        clearTimeout(timer);
        setResult({
          check,
          waiting: false,
          resolution: hasBinding(resolution) ? resolution : undefined,
          refusal,
        });
      };
      timer = setTimeout(finish, DEFAULT_ACCOUNT_WAIT_MS);
      void context.owner
        .resolve(context.args)
        .then(finish, (error: unknown) =>
          finish(undefined, error instanceof CoreError ? error : undefined),
        );
    },
    waiting: () => Boolean(current()?.waiting),
    choose: () => {
      const answer = current();
      return Boolean(answer && !answer.waiting && !answer.resolution);
    },
    advice: () => {
      const refusal = current()?.refusal;
      return refusal && reasonText(refusal.code, refusal.payload.details);
    },
    resolution: () => {
      const resolution = current()?.resolution;
      return resolution && liveResolution(resolution, actions());
    },
  };
}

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
    if (!id || !previous || !role) return;
    const pending: Retry = { error, previous };
    remember(role, pending);
    if (!accounts) return;
    const finish = (next?: AccountResolution) => {
      if (retries().get(role) !== pending) return;
      const matches =
        accounts === actions() &&
        hasBinding(next) &&
        next.binding.account_id === id;
      if (!matches) return;
      remember(role, {
        ...pending,
        next,
      });
    };
    void accounts.resolve(previous.request).then(finish, () => undefined);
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

/** A legacy lookup supplies the shown account, or records that it could not name one. */
export function createLegacyResolution(input: {
  actions: () => AccountActions | null;
  request: () => ResolveLaunch | undefined;
  session: () => LaunchSession;
  current?: () => string | undefined;
  refusal: () => unknown;
  retry: (error: unknown) => Retry | undefined;
  version?: () => unknown;
  /** Release the form while continuing to listen for a late answer. */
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
    resolution: AccountResolution | undefined;
  }>();
  const own = () => {
    const held = answer();
    return held?.key === key() && held?.actions === input.actions()
      ? held
      : undefined;
  };
  createEffect(
    () => ({
      actions: input.actions(),
      key: key(),
      defaultAccount: defaultAccount(),
      version: input.version?.(),
      retry: retried() !== undefined,
      hasOrder: input.order?.() !== undefined,
    }),
    ({ actions, key, retry, hasOrder }) => {
      setAnswer((held) =>
        held?.actions === actions && held?.key === key ? held : undefined,
      );
      const args = input.request();
      if (!actions || !key || !args || retry || hasOrder) return;
      let active = true;
      const wait =
        input.waitMs === undefined
          ? undefined
          : setTimeout(() => {
              setAnswer(
                (held) => held ?? { actions, key, resolution: undefined },
              );
            }, input.waitMs);
      const finish = (resolution?: AccountResolution) => {
        clearTimeout(wait);
        if (!active) return;
        setAnswer({
          actions,
          key,
          resolution: hasBinding(resolution) ? resolution : undefined,
        });
      };
      void actions.resolve(args).then(finish, () => finish());
      return () => {
        active = false;
        clearTimeout(wait);
      };
    },
  );
  const shown = (): ShownResolution | undefined => {
    const request = input.request();
    if (!request) return undefined;
    const retry = retried();
    const order = input.order?.();
    const resolution = retry
      ? (retry.next ?? retry.previous.resolution)
      : order
        ? order.resolution
        : own()?.resolution;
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
  return {
    shown,
    retrying: () => retried() !== undefined,
    loading: () =>
      Boolean(input.actions() && key()) &&
      !input.order?.() &&
      !retried() &&
      !own(),
  };
}
