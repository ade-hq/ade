// What a person has chosen in a form that starts an agent (ADE-670). The page
// keeps it outside the form, which leaves the page without a connection and on
// another tab. A start or closing the form ends it; nothing is stored.
import { createSignal } from "solid-js";
import type { ClientPick, ModelNames } from "./launch-account";
import type { RoleLaunchDefaults } from "./CoreRoleForm";
import type {
  Common_AccountClient,
  Common_RolePermission,
  Terminals_PastSession,
} from "../ipc/wire.generated";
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
    /** The hand-run agent that the person takes over, by its terminal and session. */
    adopted: createSignal<{ of: string; defaults: RoleLaunchDefaults }>(),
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
      fields.adopted[1](undefined);
    },
  };
}

export type StartDraft = ReturnType<typeof createStartDraft>;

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
