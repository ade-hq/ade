// The new task of a project's board that is not saved yet, for a page that is
// loaded again (ADE-696).
import { keepEntry, readKept, record } from "../core/kept-entry";
import { boardDraft, type BoardDraft } from "./board";

/** What was typed in a form its page took away. */
export interface Unsaved {
  initial: BoardDraft;
  draft: BoardDraft;
  /** A person's name not added yet. */
  person: string;
  /** Whether the owner chose the sprint, or it came with the form. */
  sprintChosen: boolean;
}

// A page loaded again can be a newer version: fields of another shape need a new number.
const keyOf = (projectId: string) => `ade.newTask.v1.${projectId}`;

export function keptNewTask(projectId: string): Unsaved | undefined {
  const saved = readKept(keyOf(projectId));
  if (!saved || !record(saved.draft)) return undefined;
  const initial = boardDraft();
  return {
    initial,
    draft: { ...initial, ...saved.draft },
    person: typeof saved.person === "string" ? saved.person : "",
    sprintChosen: saved.sprintChosen === true,
  };
}

/** A person has typed or chosen something in a new task that opened with `opened`. */
export const isChanged = (draft: BoardDraft, opened: BoardDraft) =>
  JSON.stringify({ ...draft, ...opened }) !== JSON.stringify(draft);

/** The form was on screen when the page went, not left with «Назад». */
export const newTaskWasOpen = (projectId: string) =>
  readKept(keyOf(projectId))?.open === true;

/** Without `unsaved` the task was saved or cancelled, or nothing is typed. */
export function keepNewTask(
  projectId: string,
  unsaved: Unsaved | undefined,
  open: boolean,
) {
  keepEntry(
    keyOf(projectId),
    unsaved &&
      JSON.stringify({
        open,
        draft: unsaved.draft,
        person: unsaved.person,
        sprintChosen: unsaved.sprintChosen,
      }),
  );
}
