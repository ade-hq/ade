// What became of the role that «Добавить роль» sent, and what the next press of
// that form does. A role whose agent never ran gives its place to the role of the
// next press: the core would start it again under its first name, with the choices
// the person has taken back since (ADE-689).
import { createEffect } from "solid-js";
import { CoreError, prepareOperation, type CoreClient } from "../ipc/client";
import type {
  Common_AdapterRole,
  Common_Terminal,
} from "../ipc/wire.generated";
import type { Introduced } from "../team/first-message";
import { shownRoleTitle } from "../team/role-titles";
import type { RoleArea } from "../team/team-source";

type Roles = readonly Pick<Common_AdapterRole, "id" | "key" | "removed_at">[];
type Terminals = readonly Pick<
  Common_Terminal,
  "agent" | "state" | "exit" | "generation"
>[];

type TeamRole = Pick<
  Common_AdapterRole,
  "id" | "key" | "control" | "removed_at"
>;

export function hasSet(role: TeamRole, set: Introduced) {
  return role.removed_at === null && (role.control?.set ?? role.key) === set;
}

export function onlyPm(roles: readonly TeamRole[], id: string) {
  const pms = roles.filter((role) => hasSet(role, "pm"));
  return pms.length === 1 && pms[0]?.id === id;
}

/** A failed first start frees its name, key and place in the team together. */
export function availableTeam<T extends TeamRole>(
  key: string | undefined,
  roles: readonly T[],
  terminals: Terminals,
) {
  const sent = sentRole(key, roles, terminals);
  return roles.filter(
    (role) =>
      role.removed_at === null &&
      !(sent?.state === "neverRan" && sent.id === role.id),
  );
}

export function roleChoice(
  team: readonly TeamRole[],
  area: RoleArea,
  picked: Introduced | undefined,
) {
  const kinds: Introduced[] = ["lead", "worker", "reviewer"];
  if (!team.some((role) => hasSet(role, "pm"))) kinds.unshift("pm");
  const automatic =
    area === "development" && !team.some((role) => hasSet(role, "lead"))
      ? "lead"
      : "worker";
  return { kinds, kind: picked && kinds.includes(picked) ? picked : automatic };
}

/** The owner gets the set of the key, or worker for a generated key (control.md 282). */
export function roleKey(
  kind: Introduced,
  team: readonly TeamRole[],
  generated: () => string,
) {
  return (kind === "pm" || kind === "lead") &&
    !team.some((role) => role.key === kind)
    ? kind
    : generated();
}

export function roleRights(key: string, set: Introduced) {
  const implied = key === "pm" || key === "lead" ? key : "worker";
  return set === implied ? {} : { control: { set } };
}

/** The role that stands under `key`, as the page shows it now. */
export function sentRole(
  key: string | undefined,
  roles: Roles,
  terminals: Terminals,
) {
  const role = roles.find(
    (each) => each.key === key && each.removed_at === null,
  );
  const tab = role && terminals.find(({ agent }) => agent?.role_id === role.id);
  if (!role || !tab) return undefined;
  const { id } = role;
  // Started once more, from its own tab: without the first task, if its first
  // start failed. The form keeps that task and has no more to do with the role.
  if (tab.generation > 1) return { id, state: "restarted" } as const;
  if (tab.state === "starting") return { id, state: "starting" } as const;
  return tab.state === "exited" && tab.exit?.reason === "spawn_failed"
    ? ({ id, state: "neverRan" } as const)
    : ({ id, state: "started" } as const);
}

/** The team as the form sees it: the name of a role that gives its place is free. */
export function teamAround(
  key: string | undefined,
  roles: readonly (Roles[number] &
    Pick<Common_AdapterRole, "title" | "legacy_title">)[],
  terminals: Terminals,
) {
  return availableTeam(key, roles, terminals).map((role) => ({
    name: shownRoleTitle(role),
    state: "idle" as const,
  }));
}

/** A refusal before admission made no role. A lost reply may have made one. */
export function keyAfterRefusal(key: string, roles: Roles, error: unknown) {
  if (
    error instanceof CoreError &&
    !error.payload.admitted &&
    !roles.some((role) => role.key === key && role.removed_at === null)
  )
    return undefined;
  return key;
}

/** The key of the next press, and the role to remove before its start. */
export function nextPress(
  key: string | undefined,
  roles: Roles,
  terminals: Terminals,
  fresh: () => string,
): { key: string; instead?: string } {
  const sent = sentRole(key, roles, terminals);
  if (sent?.state === "neverRan") return { key: fresh(), instead: sent.id };
  // The same key again after a lost answer, so that no second role is made.
  return { key: (sent?.state === "restarted" ? undefined : key) ?? fresh() };
}

/** A role whose agent never ran, for the start that takes its place. */
export interface GivesPlace {
  roleId: string;
  /** The place is free: from here on the form is that of a new role. */
  removed: () => void;
}

/** Sends `start` once the place is free; a refused removal ends it before that. */
export async function startInPlace<T>(
  client: CoreClient,
  track: (opId: string) => void,
  instead: GivesPlace | undefined,
  start: () => Promise<T>,
): Promise<T> {
  if (instead) {
    const removal = prepareOperation("role.remove", {
      role_id: instead.roleId,
    });
    track(removal.opId);
    await removal.attempt(client);
    instead.removed();
  }
  return start();
}

/**
 * Closes the form of a role that has its agent. The core's own answer closes it
 * in an ordinary start; this is for an answer that never came.
 */
export function closeWhenStarted(
  key: () => string | undefined,
  page: {
    waits: () => boolean;
    roles: () => Roles;
    terminals: () => Terminals;
    close: (key: string) => void;
  },
) {
  createEffect(
    () => {
      const sent = key();
      return !page.waits() &&
        sentRole(sent, page.roles(), page.terminals())?.state === "started"
        ? sent
        : undefined;
    },
    (started) => {
      if (started !== undefined) page.close(started);
    },
  );
}
