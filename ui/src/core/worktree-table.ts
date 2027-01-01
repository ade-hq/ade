// ADE-935: what a row of «Worktree» says of its folder. The order never follows
// a state: the main copy first, then the folders by the time they were made.
import { createEffect, createSignal, type Accessor } from "solid-js";
import type { CoreActions, Worktree } from "../data/projects-source";
import { folderName } from "../format";
import type { CoreClient } from "../ipc/client";
import { folderAccess } from "../overview/folder-changes";
import { strings } from "../strings";
import { timed } from "../ade-1238";
import type { Task } from "../team/team-source";

/** Folders asked at the same time; the core reads four at once for everybody. */
const ASKED_AT_ONCE = 2;

const uuid = /[0-9a-f]{8}-(?:[0-9a-f]{4}-){3}[0-9a-f]{12}/i;

export function byMade(worktrees: readonly Worktree[]): Worktree[] {
  const made = (item: Worktree) =>
    item.created_at ? Date.parse(item.created_at) : Infinity;
  return [...worktrees].sort(
    (a, b) =>
      Number(b.location === "main") - Number(a.location === "main") ||
      (made(a) === made(b) ? 0 : made(a) - made(b)) ||
      (a.id < b.id ? -1 : 1),
  );
}

export interface FolderTitle {
  /** The task's key, before the words. */
  key?: string;
  words: string;
  /** Its other tasks. */
  more: number;
}

/** A folder is called by its task, then by its branch; never by an id. */
export function folderTitle(
  worktree: Pick<Worktree, "branch" | "location" | "path" | "task">,
  tasks: readonly Pick<Task, "id" | "title">[],
): FolderTitle {
  const name = folderName(worktree as Worktree);
  if (worktree.location === "main") return { words: name, more: 0 };
  const [task] = tasks;
  if (task) return { key: task.id, words: task.title, more: tasks.length - 1 };
  // Without a name of its own a branch is called as its folder.
  const readable = [worktree.branch, name].find(
    (words) => words && !uuid.test(words),
  );
  return { words: readable ?? strings.core.worktrees.people.noTask, more: 0 };
}

/**
 * What tells folders with one title apart, by their ids: when each was made, and
 * the branch where that is the same to the minute or not known.
 */
export function namesakeMarks(
  worktrees: readonly Worktree[],
  title: (worktree: Worktree) => string,
): ReadonlyMap<string, string> {
  const alike = new Map<string, Worktree[]>();
  for (const worktree of worktrees) {
    const called = title(worktree);
    alike.set(called, [...(alike.get(called) ?? []), worktree]);
  }
  const marks = new Map<string, string>();
  for (const group of alike.values()) {
    if (group.length < 2) continue;
    const made = group.map(({ created_at: at }) =>
      at ? strings.core.worktrees.cleanup.madeAt(at) : null,
    );
    group.forEach(({ id, branch }, index) => {
      const own = made[index];
      const mark =
        own && made.filter((other) => other === own).length === 1
          ? own
          : branch;
      if (mark) marks.set(id, mark);
    });
  }
  return marks;
}

/** Changed files that Git does not have; null when it cannot be known. */
export type Unsaved = number | null;

/**
 * Runs `ask` for every id, a few at a time, and says each answer as it comes, so
 * a folder that answers late holds back no answer but its own.
 */
export async function askEach(
  ids: readonly string[],
  ask: (id: string) => Promise<Unsaved>,
  said: (id: string, answer: Unsaved) => void,
  goesOn: () => boolean,
): Promise<void> {
  const left = [...ids];
  const next = async (): Promise<void> => {
    const id = left.shift();
    if (id === undefined || !goesOn()) return;
    const answer = await ask(id).catch(() => null);
    if (!goesOn()) return;
    said(id, answer);
    await next();
  };
  await Promise.all(Array.from({ length: ASKED_AT_ONCE }, next));
}

const changedIn = async (client: CoreClient, id: string) =>
  (await client.request("worktree.changes", { worktree_id: id })).total;

/**
 * What is not in Git yet, by folder. The page stands first and asks afterwards;
 * until a folder has answered it has no entry, and an earlier answer stays.
 */
export function createUnsaved(
  core: CoreActions,
  projectId: Accessor<string>,
  /** How many times Git was read since the tab is on the page. */
  listed: Accessor<number>,
) {
  const [answers, setAnswers] = createSignal<ReadonlyMap<string, Unsaved>>(
    new Map(),
  );
  createEffect(
    () => ({ project: projectId(), times: listed() }),
    ({ project, times }) => {
      const client = core.terminalClient();
      if (times === 0 || !client) return;
      const folders = byMade(core.worktrees(project) ?? []);
      const say = (id: string, answer: Unsaved) => {
        timed("unsaved", () =>
          setAnswers((all) => new Map(all).set(id, answer)),
        );
      };
      const readable = folderAccess(client, project) === undefined;
      const ready = folders.filter(
        (item) => readable && item.state === "ready",
      );
      for (const item of folders) if (!ready.includes(item)) say(item.id, null);
      let here = true;
      void askEach(
        ready.map((item) => item.id),
        (id) => changedIn(client, id),
        say,
        () => here && core.terminalClient() === client,
      );
      // Read again, or the page went: the rest is not asked.
      return () => {
        here = false;
      };
    },
  );
  return (id: string) => answers().get(id);
}
