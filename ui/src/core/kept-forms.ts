// A phone unloads a page that is in the background, and the page starts anew when
// the person comes back. What stood in the open start forms of a project is kept
// for that in `sessionStorage`, until the form is closed or an agent has started
// (ADE-673). Another project has a key of its own and does not see it.
import { createEffect, createSignal } from "solid-js";
import { keepEntry, readKept, record } from "./kept-entry";
import type { ClientPick } from "./launch-account";
import {
  createRoleDraft,
  createStartDraft,
  roleChanged,
  type RoleDraft,
  type StartDraft,
} from "./start-draft";

// A page loaded again can be a newer version: fields of another shape need a new number.
const keyOf = (projectId: string) => `ade.startForms.v1.${projectId}`;

/** The values that are set; nothing for a form in which none is. */
function setIn(draft: StartDraft | RoleDraft) {
  const values = Object.entries(draft).flatMap(([name, field]) => {
    // A server choice needs its live catalogue. Keep it only in the open page.
    if (
      typeof field === "function" ||
      name === "local" ||
      name === "destination"
    )
      return [];
    const value: unknown = field[0]();
    return value === undefined || value === false ? [] : [[name, value]];
  });
  return values.length
    ? (Object.fromEntries(values) as Record<string, unknown>)
    : undefined;
}

/** The forms of one project that start an agent, as they were left. */
export function createKeptForms(projectId: string) {
  const saved = readKept(keyOf(projectId)) ?? {};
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
  const pm = createRoleDraft(values("pm"));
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
        role: roleChanged(role) ? setIn(role) : undefined,
        pm: roleChanged(pm) ? setIn(pm) : undefined,
        client:
          forms.overview.opened[0]() || forms.terminals.opened[0]()
            ? client[0]()
            : undefined,
      }),
    (now) => keepEntry(keyOf(projectId), now === "{}" ? undefined : now),
  );
  return { ...forms, role, pm, client };
}
