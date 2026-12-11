// Reads one role tab's dialogue from the core and follows it (adapters.md 13.2,
// 13.4). The newest page comes first, older pages when the view asks, and what the
// core says has grown (`terminal.dialogue_updated`) is read from the end held.
import { createEffect, createSignal, onCleanup, untrack } from "solid-js";
import { CoreError, type CoreClient } from "../ipc/client";
import type { Common_DialogueUnavailable } from "../ipc/wire.generated";
import { createFeed } from "./feed";

/** Items the newest page and each older page ask for at least. */
const PAGE = 50;
const FOLLOW_PAGE = 200;
/** The most blocks held: older pages past it drop the newest ones. */
export const HELD_LIMIT = 600;

export type DialogueState =
  | { phase: "loading" }
  | { phase: "unavailable"; reason: Common_DialogueUnavailable }
  | { phase: "failed" }
  | { phase: "ready" };

function expired(problem: unknown): boolean {
  return problem instanceof CoreError && problem.code === "cursor_expired";
}

export function createDialogue(input: {
  client: () => CoreClient | undefined;
  terminalId: () => string;
  /** What the core last told of the tab's session file. */
  grown: () => unknown;
  /**
   * Changes when the tab's agent does, and when the core's events were taken up
   * again after a lag, a reconnect or an expired journal: an event may have been
   * lost, so a read is due.
   */
  nudge: () => unknown;
  /** Whether the view shows the end: only then are the oldest blocks dropped. */
  atEnd?: () => boolean;
}) {
  const feed = createFeed();
  const [state, setState] = createSignal<DialogueState>({ phase: "loading" });
  const [older, setOlder] = createSignal(false);
  const [loadingOlder, setLoadingOlder] = createSignal(false);
  // False once the newest blocks were dropped to make room: the view then offers
  // the way back to the latest and nothing is appended to a list with a gap.
  const [atLatest, setAtLatest] = createSignal(true);
  // What the reader decides by, kept plain: a signal's write shows after the next
  // flush, and the reads below follow writes of the same turn.
  let phase: DialogueState["phase"] = "loading";
  let hasOlder = false;
  let askingOlder = false;
  let onLatest = true;
  const showState = (next: DialogueState) => {
    phase = next.phase;
    setState(next);
  };
  const showOlder = (value: boolean) => {
    hasOlder = value;
    setOlder(value);
  };
  const showLatest = (value: boolean) => {
    onLatest = value;
    setAtLatest(value);
  };
  const showAsking = (value: boolean) => {
    askingOlder = value;
    setLoadingOlder(value);
  };
  let epoch = 0;
  let session: string | undefined;
  let start = 0;
  let end = 0;
  let following = false;
  let again = false;
  let started = false;

  async function load(client: CoreClient, id: string, token: number) {
    try {
      const result = await client.request("dialogue.read", {
        terminal_id: id,
        limit: PAGE,
      });
      if (token !== epoch) return;
      if (result.state === "unavailable") {
        session = undefined;
        feed.reset([]);
        showOlder(false);
        showState({
          phase: "unavailable",
          reason: result.reason ?? "file_unreadable",
        });
        return;
      }
      session = result.session_id;
      start = result.start ?? 0;
      end = result.end ?? 0;
      showOlder(result.older ?? false);
      showLatest(true);
      feed.reset(result.items ?? []);
      showState({ phase: "ready" });
      if (result.more) void follow();
    } catch {
      if (token === epoch) showState({ phase: "failed" });
    }
  }

  /** Starts over from the newest page. */
  function reload() {
    const client = untrack(input.client);
    const id = untrack(input.terminalId);
    epoch += 1;
    session = undefined;
    following = false;
    again = false;
    showAsking(false);
    if (!client) {
      showState({ phase: "loading" });
      return;
    }
    if (phase === "failed") showState({ phase: "loading" });
    void load(client, id, epoch);
  }

  async function follow() {
    if (following) {
      again = true;
      return;
    }
    const client = untrack(input.client);
    const id = untrack(input.terminalId);
    const token = epoch;
    if (!client || !onLatest || session === undefined) return;
    following = true;
    try {
      do {
        again = false;
        for (;;) {
          const result = await client.request("dialogue.read", {
            terminal_id: id,
            after: end,
            limit: FOLLOW_PAGE,
          });
          if (token !== epoch) return;
          if (result.state === "unavailable" || result.session_id !== session) {
            following = false;
            reload();
            return;
          }
          feed.append(result.items ?? []);
          end = result.end ?? end;
          if (!result.more) break;
        }
        settle();
      } while (again && token === epoch);
    } catch (problem) {
      if (token !== epoch) return;
      if (expired(problem)) {
        following = false;
        reload();
        return;
      }
      // The next growth or change of the agent reads again.
    } finally {
      if (token === epoch) following = false;
    }
  }

  /**
   * Holds the blocks to the limit by dropping the oldest ones, which the view asks
   * for again as the owner scrolls up. While the owner reads above the end nothing
   * is dropped, so what they read does not move; the view calls this on its return.
   */
  function settle() {
    if (!(input.atEnd?.() ?? true)) return;
    const edge = feed.trimOldest(HELD_LIMIT);
    if (edge === null) return;
    start = edge;
    showOlder(true);
  }

  /**
   * The owner reads older pages and the newest ones are not held: only a change of
   * session, of the file or a lost journal matters. One line is asked for, and
   * none of it is kept.
   */
  async function probe() {
    const client = untrack(input.client);
    if (!client || session === undefined) return;
    const token = epoch;
    try {
      const result = await client.request("dialogue.read", {
        terminal_id: untrack(input.terminalId),
        after: end,
        limit: 1,
      });
      if (token !== epoch) return;
      if (result.state === "unavailable" || result.session_id !== session) {
        reload();
      }
    } catch (problem) {
      if (token === epoch && expired(problem)) reload();
    }
  }

  async function loadOlder() {
    const client = untrack(input.client);
    if (!client || !hasOlder || askingOlder) return;
    const token = epoch;
    showAsking(true);
    try {
      const result = await client.request("dialogue.read", {
        terminal_id: untrack(input.terminalId),
        before: start,
        limit: PAGE,
      });
      if (token !== epoch) return;
      if (result.state === "unavailable" || result.session_id !== session) {
        reload();
        return;
      }
      start = result.start ?? start;
      showOlder(result.older ?? false);
      feed.prepend(result.items ?? []);
      const cut = feed.trimNewest(HELD_LIMIT);
      if (cut !== null) {
        end = cut;
        showLatest(false);
      }
    } catch (problem) {
      // The file was replaced or shortened below the held start: the newest page
      // is the way on. Any other failure is offered again on the next scroll to
      // the top.
      if (token === epoch && expired(problem)) reload();
    } finally {
      if (token === epoch) showAsking(false);
    }
  }

  // A new client or tab starts over.
  createEffect(
    () => ({ client: input.client(), id: input.terminalId() }),
    () => {
      started = true;
      reload();
    },
  );
  // What grew reads what came after, while the newest blocks are held.
  createEffect(
    () => input.grown(),
    () => {
      if (started && phase === "ready" && onLatest) void follow();
    },
  );
  // A change of the agent, or events that may have been lost, reads what came
  // after too, and while the owner is on older pages it only looks for a changed
  // session.
  createEffect(
    () => input.nudge(),
    () => {
      if (!started) return;
      if (phase === "ready") {
        if (onLatest) void follow();
        else void probe();
      } else if (phase !== "loading") reload();
    },
  );
  onCleanup(() => {
    epoch += 1;
  });

  return {
    feed,
    state,
    older,
    loadingOlder,
    atLatest,
    loadOlder,
    settle,
    /** The way back to the newest page. */
    latest: reload,
    retry: reload,
  };
}
