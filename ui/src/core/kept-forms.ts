// A phone unloads a page that is in the background, and the page starts anew when
// the person comes back. What stood in the open start forms of a project is kept
// for that in `sessionStorage`, until the form is closed or an agent has started
// (ADE-673). Another project has a key of its own and does not see it.
import { createEffect, createSignal } from "solid-js";
import type {
  Common_AdapterRole,
  Common_Terminal,
} from "../ipc/wire.generated";
import type { ClientPick } from "./launch-account";
import {
  createRoleDraft,
  createStartDraft,
  type RoleDraft,
  type StartDraft,
} from "./start-draft";

// A page loaded again can be a newer version: fields of another shape need a new number.
const keyOf = (projectId: string) => `ade.startForms.v1.${projectId}`;

function record(value: unknown): value is Record<string, unknown> {
  return typeof value === "object" && value !== null && !Array.isArray(value);
}

function read(projectId: string): Record<string, unknown> {
  try {
    const saved: unknown = JSON.parse(
      sessionStorage.getItem(keyOf(projectId)) ?? "",
    );
    return record(saved) ? saved : {};
  } catch {
    return {};
  }
}

/** The values that are set; nothing for a form in which none is. */
function setIn(draft: StartDraft | RoleDraft) {
  const values = Object.entries(draft).flatMap(([name, field]) => {
    if (typeof field === "function") return [];
    const value: unknown = field[0]();
    return value === undefined || value === false ? [] : [[name, value]];
  });
  return values.length
    ? (Object.fromEntries(values) as Record<string, unknown>)
    : undefined;
}

/**
 * Whether the role that a form sent under `key` has had its agent. The core also
 * has a role whose agent could not be started: its form stays with the person.
 */
export function roleStarted(
  key: string,
  roles: readonly Pick<Common_AdapterRole, "id" | "key">[],
  terminals: readonly Pick<Common_Terminal, "agent" | "state" | "exit">[],
) {
  const role = roles.find((each) => each.key === key);
  return terminals.some(
    ({ agent, state, exit }) =>
      role !== undefined &&
      agent?.role_id === role.id &&
      state !== "starting" &&
      exit?.reason !== "spawn_failed",
  );
}

/** The forms of one project that start an agent, as they were left. */
export function createKeptForms(projectId: string) {
  const saved = read(projectId);
  const values = (name: string) => {
    const form = saved[name];
    return record(form) ? form : {};
  };
  const forms = {
    overview: createStartDraft(values("overview")),
    agents: createStartDraft(values("agents")),
    terminals: createStartDraft(values("terminals")),
  };
  const role = createRoleDraft(values("role"));
  /** The client picked for the project's one agent, on «Обзор» and «Терминалы». */
  const client = createSignal<ClientPick | undefined>(
    record(saved.client) ? (saved.client as ClientPick) : undefined,
  );
  createEffect(
    () =>
      JSON.stringify({
        overview: setIn(forms.overview),
        agents: setIn(forms.agents),
        terminals: setIn(forms.terminals),
        role: role.opened[0]() ? setIn(role) : undefined,
        client:
          forms.overview.opened[0]() || forms.terminals.opened[0]()
            ? client[0]()
            : undefined,
      }),
    (now) => {
      try {
        // First, so that a full storage keeps no older choices than the form's.
        sessionStorage.removeItem(keyOf(projectId));
        if (now !== "{}") sessionStorage.setItem(keyOf(projectId), now);
      } catch {
        // Without storage the forms last until the page is loaded again.
      }
    },
  );
  return { ...forms, role, client };
}
