// ADE-935: the folders are judged all together and one by one, and the answers
// can come in another order than they were asked for.
import { createRoot, createSignal, flush } from "solid-js";
import { expect, test } from "vitest";
import type { CoreActions, Worktree } from "../data/projects-source";
import { deferred, type CoreClient } from "../ipc/client";
import { createCleanup } from "./WorktreeCleanup";
import type { CleanupFolder } from "./worktree-cleanup";

const worktree: Worktree = {
  id: "a",
  project_id: "project",
  path: "/projects/.worktrees/payments/a",
  location: "sibling",
  task: "a",
  branch: "feature/a",
  state: "ready",
};
const free: CleanupFolder = {
  worktree_id: "a",
  branch: "feature/a",
  head: "1",
  holds: null,
  reason: null,
  details: {},
  task_ids: [],
  partly_removed: false,
};
const inUse: CleanupFolder = {
  ...free,
  holds: "all",
  reason: "in_use",
  details: { terminal_ids: ["tab"] },
};

/** A connection whose answers come when the case says so. */
function connection() {
  const plans: ((folder: CleanupFolder) => Promise<void>)[] = [];
  const client = {
    request: () => {
      const answer = deferred<object>();
      plans.push(async (folder) => {
        answer.resolve({
          mode: "suggest",
          days: 3,
          folders: [folder],
          next: null,
          last_pass: null,
        });
        await new Promise((done) => setTimeout(done));
        flush();
      });
      return answer.promise;
    },
  } as unknown as CoreClient;
  return { client, plans };
}

async function page() {
  const first = connection();
  const shown = createRoot((dispose) => {
    const [client, setClient] = createSignal(first.client);
    const [listed, setListed] = createSignal(1);
    const core = {
      terminalClient: client,
      worktrees: () => [worktree],
      cleanupPass: () => undefined,
      terminal: () => undefined,
    };
    const cleanup = createCleanup({
      core: core as unknown as CoreActions,
      projectId: "project",
      get listed() {
        return listed();
      },
      tasks: [],
      title: ({ id }) => id,
    });
    return { dispose, cleanup, setClient, setListed };
  });
  flush();
  await first.plans[0]!(free);
  expect(shown.cleanup.row("a")?.folder.reason).toBeNull();
  return { ...shown, first };
}

test("a late answer about one folder does not replace a newer reading of all", async () => {
  const { cleanup, dispose, first, setListed } = await page();
  const late = cleanup.judge("a");
  setListed(2);
  flush();
  expect(first.plans).toHaveLength(3);
  await first.plans[2]!(inUse);
  expect(cleanup.row("a")?.folder.reason).toBe("in_use");

  await first.plans[1]!(free);
  expect((await late)?.reason).toBe("in_use");
  expect(cleanup.row("a")?.folder.reason).toBe("in_use");
  dispose();
});

test("a late reading of all does not replace a newer answer about one folder", async () => {
  const { cleanup, dispose, first, setListed } = await page();
  setListed(2);
  flush();
  const newer = cleanup.judge("a");
  expect(first.plans).toHaveLength(3);
  await first.plans[2]!(inUse);
  expect((await newer)?.reason).toBe("in_use");

  await first.plans[1]!(free);
  expect(cleanup.row("a")?.folder.reason).toBe("in_use");
  dispose();
});

test("a folder judged on an earlier connection is judged again on this one", async () => {
  const { cleanup, dispose, first, setClient } = await page();
  const answer = cleanup.judge("a");
  const next = connection();
  setClient(() => next.client);
  flush();
  await first.plans[1]!(free);
  expect(next.plans).toHaveLength(1);
  await next.plans[0]!(inUse);
  expect((await answer)?.reason).toBe("in_use");
  expect(cleanup.row("a")?.folder.reason).toBe("in_use");
  dispose();
});
