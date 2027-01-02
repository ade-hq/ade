// Which client and which account a replacement can go to (handover.md 5.1). The launch order names
// one account and never goes on to the next (accounts.md 3.1), so a refusal of that one does not
// say that the client's other accounts cannot start.
import { createEffect, createMemo, createSignal, onCleanup } from "solid-js";
import { paidByKey } from "../accounts/clients";
import { refusedHome } from "../accounts/home-state";
import { notAsked, refusedStart, type Start } from "../accounts/StartAccounts";
import type { AccountActions } from "../data/projects-source";
import type { Args, Result } from "../ipc/wire";
import type {
  Common_Account,
  Common_AccountClient,
} from "../ipc/wire.generated";
import { strings } from "../strings";
import { isLimitReason } from "./holds";

const text = strings.handover.clientReasons;

export type ReplaceTarget =
  /** What the launch order gives the role. */
  | { account: Common_Account }
  /** Why it gives nothing, and the client's accounts that can start when they are named. */
  | { refused: Start; others: readonly Common_Account[] };

/** The registry's own part of the question; the core answers the rest. */
export const mayStart = (account: Common_Account) =>
  refusedHome(account) === null &&
  account.sign_in.state !== "signed_out" &&
  account.sign_in.state !== "expired";

/** What the core says of a client for this role, and of its other accounts after a refusal. */
export async function askTarget(
  actions: Pick<AccountActions, "list" | "resolve">,
  args: Omit<Args<"account.resolve">, "account_id">,
  onResolved?: (resolution: Result<"account.resolve">) => void,
): Promise<ReplaceTarget> {
  try {
    const resolution = await actions.resolve(args);
    onResolved?.(resolution);
    return { account: resolution.account };
  } catch (error) {
    const refused = refusedStart(actions, error);
    if (refused.kind !== "none" && refused.kind !== "unusable")
      return { refused, others: [] };
    const asked = await Promise.all(
      actions
        .list()
        .filter((each) => each.client === args.client && mayStart(each))
        .map((each) =>
          actions.resolve({ ...args, account_id: each.id }).then(
            () => ({ account: each, why: undefined }),
            (cause: unknown) => ({
              account: each,
              why: refusedStart(actions, cause),
            }),
          ),
        ),
    );
    const others = asked.flatMap(({ account, why }) => (why ? [] : account));
    // The order's refusal can come before the core looks for the program or at the limits. An
    // account that the plan takes last is no part of the order, and only its own answer says that
    // it is at a limit.
    const whys = others.length ? [] : asked.map(({ why }) => why);
    const said =
      whys.find(
        (why) => why?.kind === "unusable" && isLimitReason(why.reason),
      ) ??
      whys.find(
        (why) => why?.kind === "notInstalled" || why?.kind === "failed",
      );
    return { refused: said ?? refused, others };
  }
}

/**
 * Why a client cannot take the role: none of its accounts can start. `planned`: the project's plan
 * names the account, and says itself that all of them are at a limit and until when.
 */
export function clientReason(
  target: ReplaceTarget | undefined,
  registered: readonly Common_Account[],
  planned: boolean,
): string | undefined {
  if (!target) return text.unknown;
  if ("account" in target || target.others.length) return undefined;
  const { refused } = target;
  switch (refused.kind) {
    case "notInstalled":
      return text.notInstalled;
    case "none":
    case "unusable": {
      if (
        planned &&
        refused.kind === "unusable" &&
        isLimitReason(refused.reason)
      )
        return undefined;
      if (registered.length > 1) return text.allUnusable;
      const only =
        registered[0]?.label ??
        (refused.kind === "unusable" ? refused.label : undefined);
      return only === undefined ? text.none : text.unusable(only);
    }
    default:
      return text.unknown;
  }
}

/**
 * The account that a replacement names by itself: the only one that can start. One that can cost
 * money, or whose spending nobody has checked (accounts.md 1.4), is for the person to take.
 * `registered`: the accounts as they are now, since `others` can be older than a change of them.
 */
export function soleAccount(
  others: readonly Common_Account[],
  registered: readonly Common_Account[],
): Common_Account | undefined {
  if (others.length !== 1) return undefined;
  const only = registered.find(({ id }) => id === others[0]!.id);
  return only?.kind === "subscription" &&
    only.overage === "none" &&
    !paidByKey(only)
    ? only
    : undefined;
}

/**
 * The answer for each client, asked again when the accounts change, the window gets the focus or
 * another connection comes. Until then a lost question leaves the last answer (ADE-658).
 */
export function createReplaceTargets(input: {
  actions: () => AccountActions | null;
  connection: () => unknown;
  projectId: () => string;
  roleId: () => string;
  clients: () => readonly Common_AccountClient[];
}) {
  const [targets, setTargets] = createSignal<
    ReadonlyMap<Common_AccountClient, ReplaceTarget>
  >(new Map());
  const [resolutions, setResolutions] = createSignal<
    ReadonlyMap<Common_AccountClient, Result<"account.resolve">>
  >(new Map());
  const [focus, setFocus] = createSignal(0);
  const focused = () => setFocus((count) => count + 1);
  window.addEventListener("focus", focused);
  onCleanup(() => window.removeEventListener("focus", focused));
  // Both come from the terminal's snapshot, which every status update replaces.
  const roleId = createMemo(() => input.roleId());
  const clients = createMemo(() => input.clients(), {
    equals: (before, after) => before.join() === after.join(),
  });
  createEffect(
    () => {
      const actions = input.actions();
      const project_id = input.projectId();
      return {
        actions,
        project_id,
        role_id: roleId(),
        clients: clients(),
        version: [actions?.list(), actions?.projectRevision(project_id)],
        connection: input.connection(),
        focus: focus(),
      };
    },
    ({ actions, project_id, role_id, clients }) => {
      if (!actions) return;
      let live = true;
      for (const client of clients)
        void askTarget(
          actions,
          { client, role_id, project_id },
          (resolution) => {
            if (live)
              setResolutions((held) => new Map(held).set(client, resolution));
          },
        ).then((target) => {
          if (!live || ("refused" in target && target.refused === notAsked))
            return;
          setTargets((held) => new Map(held).set(client, target));
          if ("refused" in target)
            setResolutions((held) => {
              const next = new Map(held);
              next.delete(client);
              return next;
            });
        });
      return () => {
        live = false;
      };
    },
  );
  return Object.assign(
    (client: Common_AccountClient) => targets().get(client),
    { resolution: (client: Common_AccountClient) => resolutions().get(client) },
  );
}
