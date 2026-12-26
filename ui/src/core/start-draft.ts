// What a person has chosen in a form that starts an agent (ADE-670). The page
// keeps it outside the form, which leaves the page without a connection and on
// another tab. A start or closing the form ends it. `kept-forms.ts` stores the
// start form and «Добавить роль» for a page that is loaded again, and «Заменить
// агента» is stored here.
import { createEffect, createSignal, untrack, type Signal } from "solid-js";
import { keepEntry, keptKeys, readKept, record } from "./kept-entry";
import type { ClientPick, ModelNames } from "./launch-account";
import type { RoleLaunchDefaults } from "./CoreRoleForm";
import type {
  Common_Account,
  Common_AccountClient,
  Common_LocalDestination,
  Common_RolePermission,
  Terminals_PastSession,
} from "../ipc/wire.generated";
import { strings } from "../strings";
import type { Introduced } from "../team/first-message";
import type { RoleArea } from "../team/team-source";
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

/** Each value of a form as a signal, and a way back to the first ones. */
type Draft<Values> = { [Name in keyof Values]: Signal<Values[Name]> } & {
  clear: () => void;
};

function createDraft<Values extends object>(
  first: Values,
  saved: Partial<Values> = {},
): Draft<Values> {
  const fields = Object.entries({ ...first, ...saved }).map(
    ([name, value]) => [name, createSignal<unknown>(value)] as const,
  );
  return {
    ...(Object.fromEntries(fields) as Omit<Draft<Values>, "clear">),
    clear() {
      for (const [name, [, set]] of fields)
        set(() => first[name as keyof Values]);
    },
  } as Draft<Values>;
}

const valuesOf = <Values extends object>(draft: Draft<Values>) =>
  Object.fromEntries(
    Object.entries(draft).flatMap(([name, field]) =>
      typeof field === "function"
        ? []
        : [[name, (field as Signal<unknown>)[0]()]],
    ),
  ) as Values;

type StartValues = {
  local: boolean;
  destination: Common_LocalDestination | undefined;
  opened: boolean;
  client: ClientPick | undefined;
  planAsked: boolean;
  managed: boolean;
  account: Choice | undefined;
  folder: Choice | undefined;
  sandbox: "off" | "worktree" | undefined;
  language: RoleLanguage | undefined;
  permission: Common_RolePermission | undefined;
  named: ModelNames | undefined;
  session: SessionChoice | undefined;
};

export const createStartDraft = (saved?: Partial<StartValues>) =>
  createDraft<StartValues>(
    {
      local: false,
      destination: undefined,
      opened: false,
      client: undefined,
      planAsked: false,
      managed: false,
      account: undefined,
      folder: undefined,
      sandbox: undefined,
      language: undefined,
      permission: undefined,
      named: undefined,
      session: undefined,
    },
    saved,
  );

export type StartDraft = ReturnType<typeof createStartDraft>;

type RoleValues = {
  local: boolean;
  destination: Common_LocalDestination | undefined;
  /** «Добавить роль» is open for a new session, not for one that runs already. */
  opened: boolean;
  /** The role's key once it was sent: the same role again, when the answer is lost. */
  key: string | undefined;
  area: RoleArea;
  name: string;
  client: ClientPick | undefined;
  account: Choice | undefined;
  folder: Choice | undefined;
  sandbox: "off" | "worktree" | undefined;
  language: RoleLanguage | undefined;
  permission: Common_RolePermission | undefined;
  managed: boolean;
  named: ModelNames | undefined;
  /** A manual pick. Without one, the area and the current team decide. */
  kind: Introduced | undefined;
  task: string | null;
};

const newRole: RoleValues = {
  local: false,
  destination: undefined,
  opened: false,
  key: undefined,
  area: "other",
  name: "",
  client: undefined,
  account: undefined,
  folder: undefined,
  sandbox: undefined,
  language: undefined,
  permission: undefined,
  managed: false,
  named: undefined,
  kind: undefined,
  task: null,
};

/** What stands in «Добавить роль». */
export const createRoleDraft = (saved?: Partial<RoleValues>) =>
  createDraft(newRole, saved);

export type RoleDraft = ReturnType<typeof createRoleDraft>;

/** A person has typed or chosen something: opening the form alone is nothing. */
export function roleChanged(role: RoleDraft) {
  const now = { ...valuesOf(role), opened: newRole.opened };
  return (Object.keys(newRole) as (keyof RoleValues)[]).some(
    (name) => now[name] !== newRole[name],
  );
}

type ReplaceValues = {
  client: Common_AccountClient;
  /** The account in the field; empty leaves the choice to the role and the order. */
  account: string;
  /** The account that the person picked; empty is «По плану». */
  picked: string | undefined;
  model: string;
  effort: string;
  context: "resume" | "new" | undefined;
  when: "wait" | "now" | undefined;
  note: boolean | undefined;
  confirm: boolean | undefined;
  ownerNote: string;
};

type ReplaceProfile = Pick<StartValues, "sandbox" | "language" | "permission">;
type ReplaceForm = ReplaceValues & ReplaceProfile;

/** The agent that a replacement form is for: a resumed one goes on with its session. */
type ReplacedAgent = { generation: number; session: string | null };

// A page loaded again can be a newer version: fields of another shape need a new number.
const replaceKeys = (projectId: string) => `ade.replaceForm.v1.${projectId}.`;

/** The place of a header and its role, without the generation. */
const placeOf = (form: string) => form.slice(0, form.lastIndexOf(":"));

/**
 * What stands in the open «Заменить агента». The header that shows the form
 * leaves the page without a connection; the form is open again with it, until
 * the person closes it, chooses another tab or the agent is replaced (ADE-673).
 * With a project the form is also there when the page is loaded again, once a
 * person has typed or chosen something in it (ADE-696).
 */
export function createReplaceDraft(projectId?: string) {
  const keys = projectId === undefined ? undefined : replaceKeys(projectId);
  let open: string | undefined;
  let fields: Draft<ReplaceValues> | undefined;
  /** The form of the page before this one, until its header asks for it. */
  let left = keys === undefined ? undefined : readLeft(keys);
  let saved: Partial<ReplaceValues> = {};
  /** What the form opened with, on the page before this one too. */
  let first: Partial<ReplaceValues> = {};
  const profile = createDraft<ReplaceProfile>(
    { sandbox: undefined, language: undefined, permission: undefined },
    left?.profile,
  );
  const drop = (form: string) => {
    if (keys !== undefined) keepEntry(keys + placeOf(form), undefined);
  };
  return {
    profile,
    /**
     * `form` is the place of the header, its role and the generation. An update
     * of adehq ends the agent and resumes it as the next generation, so a page
     * loaded again also knows the agent by its session.
     */
    isOpen(form: string, session: string | null = null) {
      if (open === form) return true;
      if (!left || placeOf(form) !== left.place) return false;
      const { agent, first: opened, fields: values } = left;
      left = undefined;
      if (
        form !== `${placeOf(form)}:${agent.generation}` &&
        (session === null || session !== agent.session)
      ) {
        drop(form);
        return false;
      }
      open = form;
      saved = values;
      first = opened;
      return true;
    },
    open(form: string) {
      // One form is open at a time, so this one takes the place of any other.
      if (keys !== undefined)
        for (const key of keptKeys(keys)) keepEntry(key, undefined);
      left = undefined;
      saved = {};
      first = {};
      open = form;
      fields = undefined;
      profile.clear();
    },
    close(form: string) {
      drop(form);
      if (open !== undefined && placeOf(open) === placeOf(form))
        open = undefined;
    },
    /**
     * Another tab of «Терминалы» is chosen: the form goes with its header. The
     * one of role `to` has just come back there after the page was loaded.
     */
    leaveTab(to?: string) {
      if (
        !open?.startsWith("terminals:") ||
        placeOf(open) === `terminals:${to}`
      )
        return;
      drop(open);
      open = undefined;
    },
    /**
     * Stores the open form as it changes, for a page that is loaded again, and
     * nothing while it stands as it opened. `shown` fills in what the form shows
     * for a value that nobody has set, so a choice taken back is none.
     */
    keep(
      agent: () => ReplacedAgent,
      shown: (values: ReplaceForm) => ReplaceForm,
    ) {
      if (keys === undefined) return;
      createEffect(
        () => {
          if (!fields) return undefined;
          const values = valuesOf(fields);
          const chosen = valuesOf(profile);
          const now = shown({ ...values, ...chosen });
          const opened = shown({
            ...values,
            ...first,
            sandbox: undefined,
            language: undefined,
            permission: undefined,
          });
          return (Object.keys(now) as (keyof ReplaceForm)[]).some(
            (name) => now[name] !== opened[name],
          )
            ? JSON.stringify({
                agent: agent(),
                first,
                fields: values,
                profile: chosen,
              })
            : undefined;
        },
        (now) => {
          if (open !== undefined) keepEntry(keys + placeOf(open), now);
        },
      );
    },
    /** `start` is what the form opens with. */
    fields(
      start: () => Pick<
        ReplaceValues,
        "client" | "account" | "model" | "effort"
      >,
    ) {
      if (!fields) {
        const opened: ReplaceValues = {
          picked: undefined,
          context: undefined,
          when: undefined,
          note: undefined,
          confirm: undefined,
          ownerNote: "",
          ...start(),
          ...first,
        };
        first = opened;
        fields = createDraft(opened, saved);
      }
      return fields;
    },
  };
}

function readLeft(keys: string) {
  const [key] = keptKeys(keys);
  const form = key === undefined ? undefined : readKept(key);
  if (key === undefined || !form || !record(form.agent)) return undefined;
  return {
    place: key.slice(keys.length),
    agent: form.agent as ReplacedAgent,
    first: (record(form.first) ? form.first : {}) as Partial<ReplaceValues>,
    fields: (record(form.fields) ? form.fields : {}) as Partial<ReplaceValues>,
    profile: (record(form.profile)
      ? form.profile
      : {}) as Partial<ReplaceProfile>,
  };
}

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
      : strings.handover.program.clientMismatch(
          strings.accounts.clients[account.client],
        ),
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
