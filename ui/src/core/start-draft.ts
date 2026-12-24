// What a person has chosen in a form that starts an agent (ADE-670). The page
// keeps it outside the form, which leaves the page without a connection and on
// another tab. A start or closing the form ends it; nothing is stored.
import { createSignal, untrack } from "solid-js";
import type { ClientPick, ModelNames } from "./launch-account";
import type { RoleLaunchDefaults } from "./CoreRoleForm";
import type {
  Common_Account,
  Common_AccountClient,
  Common_RolePermission,
  Terminals_PastSession,
} from "../ipc/wire.generated";
import { strings } from "../strings";
import type { RoleLanguage } from "./answer-language";

/** Chosen from a list that can change: the name tells which one is gone. */
export type Choice = { id: string; name: string };

/** The session that the person chose, apart from the one the form offers. */
export type SessionChoice = {
  client: Common_AccountClient;
  fresh: boolean;
  row?: Pick<Terminals_PastSession, "session_id" | "account_id" | "title">;
  carry: boolean;
};

export function createStartDraft() {
  const fields = {
    opened: createSignal(false),
    client: createSignal<ClientPick>(),
    planAsked: createSignal(false),
    managed: createSignal(false),
    account: createSignal<Choice>(),
    folder: createSignal<Choice>(),
    sandbox: createSignal<"off" | "worktree">(),
    language: createSignal<RoleLanguage>(),
    permission: createSignal<Common_RolePermission>(),
    named: createSignal<ModelNames>(),
    session: createSignal<SessionChoice>(),
  };
  return {
    ...fields,
    clear() {
      fields.opened[1](false);
      fields.client[1](undefined);
      fields.planAsked[1](false);
      fields.managed[1](false);
      fields.account[1](undefined);
      fields.folder[1](undefined);
      fields.sandbox[1](undefined);
      fields.language[1](undefined);
      fields.permission[1](undefined);
      fields.named[1](undefined);
      fields.session[1](undefined);
    },
  };
}

export type StartDraft = ReturnType<typeof createStartDraft>;

/**
 * The form that starts an agent in place of a hand-run one. Its choices are its
 * own: they end when the person dismisses it, or another terminal is offered.
 */
export function createHandDraft() {
  const form = createStartDraft();
  const [adopted, setAdopted] = createSignal<{
    of: string;
    defaults: RoleLaunchDefaults;
  }>();
  const clear = () => {
    form.clear();
    setAdopted(undefined);
  };
  /** `of` is the terminal with its session that the page offers now. */
  const offer = (of: string) => {
    const now = untrack(adopted);
    if (now && now.of !== of) clear();
  };
  return {
    form,
    clear,
    offer,
    adopt(of: string, defaults: RoleLaunchDefaults) {
      offer(of);
      setAdopted({ of, defaults });
    },
    /** What the person has agreed to start, for this offer only. */
    pending(of: string): RoleLaunchDefaults | undefined {
      const now = adopted();
      return now?.of === of ? now.defaults : undefined;
    },
  };
}

export type HandDraft = ReturnType<typeof createHandDraft>;

export function accountChoice(
  listed: readonly { id: string; label: string }[],
  id: string,
): Choice | undefined {
  const account = listed.find((each) => each.id === id);
  return account && { id, name: account.label };
}

export function folderChoice(
  listed: readonly { id: string; path: string }[],
  id: string,
): Choice | undefined {
  const folder = listed.find((each) => each.id === id);
  return folder && { id, name: folder.path };
}

/** The choice that its list no longer has. Without a list nobody knows. */
export function goneChoice(
  choice: Choice | undefined,
  listed: readonly { id: string }[] | undefined,
): Choice | undefined {
  return choice && listed && !listed.some(({ id }) => id === choice.id)
    ? choice
    : undefined;
}

/**
 * The named account that the form does not offer now. Its field goes on naming
 * it, and nothing starts: the default account is another choice. `why` waits
 * until it is known whose accounts the form offers.
 */
export function goneAccount(
  choice: Choice | undefined,
  listed: readonly Pick<Common_Account, "id" | "client">[] | undefined,
  offer: {
    known: boolean;
    clients: readonly Common_AccountClient[];
    /** The plan gives the client: the form has the accounts of all of them. */
    byPlan: boolean;
    /** Filled in by the page: on another client it does not apply, as nobody chose it. */
    given?: Choice;
  },
): (Choice & { why?: string }) | undefined {
  if (!choice || !listed) return undefined;
  const account = listed.find(({ id }) => id === choice.id);
  if (!account) return { ...choice, why: strings.accounts.plan.removed };
  if (offer.clients.includes(account.client) || choice === offer.given)
    return undefined;
  if (!offer.known) return choice;
  return {
    ...choice,
    why: offer.byPlan
      ? strings.accounts.plan.clientUnavailable
      : strings.handover.resumeReasons.client_mismatch,
  };
}

/** Its field goes on naming it, and nothing can choose it again. */
export const goneOption = (gone: Choice | undefined) =>
  gone ? [{ value: gone.id, label: gone.name, disabled: true }] : [];

/**
 * What a newly read list of past sessions stands on: the person's own choice,
 * or else the newest session that nobody has open. A choice that the list no
 * longer has gives none: another session is another conversation.
 */
export function sessionOf(
  sessions: readonly Terminals_PastSession[],
  own: SessionChoice | undefined,
  asksFresh = false,
) {
  const newest = sessions.find((row) => !row.live);
  const same =
    own?.row &&
    sessions.find(
      (row) =>
        row.session_id === own.row?.session_id &&
        row.account_id === own.row.account_id,
    );
  if (own?.fresh) return { chosen: same ?? newest, fresh: true, carry: false };
  if (same) return { chosen: same, fresh: false, carry: own.carry };
  if (own?.row) return { chosen: undefined, fresh: false, carry: false };
  return { chosen: newest, fresh: !newest || asksFresh, carry: false };
}
