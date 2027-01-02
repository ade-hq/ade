// Reads one role tab's dialogue from the core and follows it (adapters.md 13.2,
// 13.4). The newest page comes first, older pages when the view asks, and what the
// core says has grown (`terminal.dialogue_updated`) is read from the end held.
import { createEffect, createSignal, onCleanup, untrack } from "solid-js";
import { CoreError, CoreSilent, type CoreClient } from "../ipc/client";
import type {
  Common_CodexDialogueSetup,
  Common_DialogueUnavailable,
  Common_dialogue_configure_codex_args,
  Speech_reply,
} from "../ipc/wire.generated";
import { createChangeEffect, same } from "../on-change";
import { createPacer } from "../usage/refresh";
import { createFeed } from "./feed";

/** Items the newest page and each older page ask for at least. */
const PAGE = 50;
const FOLLOW_PAGE = 200;
/** The most blocks held: older pages past it drop the newest ones. */
export const HELD_LIMIT = 600;

export type DialogueState =
  | { phase: "loading"; silent?: boolean }
  | {
      phase: "unavailable";
      reason: Common_DialogueUnavailable;
      codexSetup?: Common_CodexDialogueSetup;
    }
  | { phase: "empty" }
  | { phase: "failed"; silent?: boolean }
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
  /**
   * Changes when the core's state was installed afresh (a snapshot, after a journal
   * that no longer reached back): the newest page is read once, whatever the
   * session and the window held.
   */
  reread?: () => unknown;
}) {
  const feed = createFeed();
  const [replies, setReplies] = createSignal<ReadonlyMap<string, Speech_reply>>(
    new Map(),
  );
  function holdReplies(received: readonly Speech_reply[] = [], reset = false) {
    if (!received.length && reset) {
      setReplies(new Map());
      return;
    }
    setReplies((prior) => {
      const next = reset ? new Map<string, Speech_reply>() : new Map(prior);
      for (const [key, reply] of next) {
        if (reply.offset < start || reply.offset >= end) next.delete(key);
      }
      for (const reply of received) {
        if (reply.offset >= start && reply.offset < end)
          next.set(`${reply.offset}.${reply.n}`, reply);
      }
      return next;
    });
  }
  const [state, setState] = createSignal<DialogueState>({ phase: "loading" });
  const [older, setOlder] = createSignal(false);
  const [loadingOlder, setLoadingOlder] = createSignal(false);
  // False once the newest blocks were dropped to make room: the view then offers
  // the way back to the latest and nothing is appended to a list with a gap.
  const [atLatest, setAtLatest] = createSignal(true);
  // What the reader decides by, kept plain: a signal's write shows after the next
  // flush, and the reads below follow writes of the same turn.
  let phase: DialogueState["phase"] = "loading";
  let unavailable: Common_DialogueUnavailable | undefined;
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
  let generation: number | undefined;
  let start = 0;
  let end = 0;
  let reads: ReturnType<typeof createPacer> | undefined;
  let newest = false;
  let foreground = false;
  let started = false;
  let visit = new AbortController();

  /** What the core has told so far that asks for a read. */
  const told = () => [untrack(input.grown), untrack(input.nudge)] as const;

  async function load(
    client: CoreClient,
    id: string,
    token: number,
    background: boolean,
  ) {
    const [grown, nudge] = told();
    // What comes during the load can be newer than the page it brings (core-ipc.md 7.2).
    const overtaken = () => {
      const now = told();
      return !same(grown, now[0]) || !same(nudge, now[1]);
    };
    try {
      const result = await client.request(
        "dialogue.read",
        {
          terminal_id: id,
          limit: PAGE,
        },
        undefined,
        {
          read: true,
          background,
          signal: visit.signal,
          slow: () => {
            if (token === epoch) showState({ phase: "loading", silent: true });
          },
        },
      );
      if (token !== epoch) return;
      if (result.state === "unavailable") {
        session = undefined;
        generation = undefined;
        feed.reset([]);
        holdReplies([], true);
        showOlder(false);
        unavailable = result.reason ?? "file_unreadable";
        showState({
          phase: "unavailable",
          reason: unavailable,
          codexSetup: result.codex_setup,
        });
        if (overtaken()) reload(true);
        return;
      }
      unavailable = undefined;
      session = result.session_id;
      generation = result.generation;
      start = result.start ?? 0;
      end = result.end ?? 0;
      showOlder(result.older ?? false);
      showLatest(true);
      feed.reset(result.items ?? []);
      holdReplies(result.speech_replies, true);
      showState({ phase: "ready" });
      if (result.more || overtaken()) void reads?.poke();
    } catch (problem) {
      if (token !== epoch) return;
      // The terminal exists, but the core has no adapter record for its generation.
      if (
        problem instanceof CoreError &&
        problem.code === "not_found" &&
        problem.payload.details.kind === "role_tab"
      ) {
        showState({ phase: "empty" });
        if (overtaken()) reload(true);
      } else {
        showState({
          phase: "failed",
          ...(problem instanceof CoreSilent ? { silent: true } : {}),
        });
      }
    }
  }

  /** Starts over from the newest page. */
  function reload(background: boolean) {
    const client = untrack(input.client);
    epoch += 1;
    if (!background) {
      visit.abort();
      visit = new AbortController();
    }
    session = undefined;
    showAsking(false);
    if (!client) {
      showState({ phase: "loading" });
      return;
    }
    if (phase === "failed" || phase === "loading")
      showState({ phase: "loading" });
    newest = true;
    foreground ||= !background;
    void reads?.poke();
  }

  async function configureCodex(
    change: Common_dialogue_configure_codex_args["change"],
  ) {
    const client = input.client();
    const id = input.terminalId();
    if (!client) return;
    const setup = await client.request("dialogue.configure_codex", {
      terminal_id: id,
      change,
    });
    const current = state();
    if (
      client === input.client() &&
      id === input.terminalId() &&
      current.phase === "unavailable" &&
      current.codexSetup
    ) {
      epoch += 1;
      showState({ ...current, codexSetup: setup });
    }
  }

  async function follow() {
    const client = untrack(input.client);
    const id = untrack(input.terminalId);
    const token = epoch;
    if (!client || !onLatest || session === undefined) return;
    try {
      for (;;) {
        const result = await client.request(
          "dialogue.read",
          {
            terminal_id: id,
            after: end,
            limit: FOLLOW_PAGE,
          },
          undefined,
          { background: true, signal: visit.signal },
        );
        if (token !== epoch) return;
        if (
          result.state === "unavailable" ||
          result.session_id !== session ||
          result.generation !== generation
        ) {
          holdReplies([], true);
          reload(true);
          return;
        }
        feed.append(result.items ?? []);
        end = result.end ?? end;
        // Read page by page. While the owner is above the end, drop the
        // newest overflow and offer the way back to the latest.
        settle();
        holdReplies(result.speech_replies);
        if (!onLatest || !result.more) break;
      }
    } catch (problem) {
      if (token !== epoch) return;
      if (expired(problem)) reload(true);
      // The next growth or change of the agent reads again.
    }
  }

  /**
   * Holds the blocks to the limit. At the end, the oldest ones go, and the view
   * asks for them again as the owner scrolls up. While the owner reads above the
   * end, what they read must not move, so the newest ones go instead and the view
   * offers the way back to the latest; the view calls this again on its return.
   */
  function settle() {
    if (input.atEnd?.() ?? true) {
      const edge = feed.trimOldest(HELD_LIMIT);
      if (edge === null) return;
      start = edge;
      showOlder(true);
      return;
    }
    const cut = feed.trimNewest(HELD_LIMIT);
    if (cut === null) return;
    end = cut;
    showLatest(false);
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
      const result = await client.request(
        "dialogue.read",
        {
          terminal_id: untrack(input.terminalId),
          after: end,
          limit: 1,
        },
        undefined,
        { background: true, signal: visit.signal },
      );
      if (token !== epoch) return;
      if (
        result.state === "unavailable" ||
        result.session_id !== session ||
        result.generation !== generation
      ) {
        holdReplies([], true);
        reload(true);
      }
    } catch (problem) {
      if (token === epoch && expired(problem)) reload(true);
    }
  }

  async function loadOlder() {
    const client = untrack(input.client);
    if (!client || !hasOlder || askingOlder) return;
    const token = epoch;
    showAsking(true);
    try {
      const result = await client.request(
        "dialogue.read",
        {
          terminal_id: untrack(input.terminalId),
          before: start,
          limit: PAGE,
        },
        undefined,
        { read: true, signal: visit.signal },
      );
      if (token !== epoch) return;
      if (result.state === "unavailable" || result.session_id !== session) {
        reload(false);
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
      holdReplies(result.speech_replies);
    } catch (problem) {
      // The file was replaced or shortened below the held start: the newest page
      // is the way on. Any other failure is offered again on the next scroll to
      // the top.
      if (token === epoch && expired(problem)) reload(false);
    } finally {
      if (token === epoch) showAsking(false);
    }
  }

  // A new client or tab starts over.
  createChangeEffect(
    () => [input.client(), input.terminalId()] as const,
    ([client, id]) => {
      reads?.stop();
      foreground = false;
      reads = client
        ? createPacer(0, async () => {
            if (newest) {
              newest = false;
              const background = !foreground;
              foreground = false;
              await load(client, id, epoch, background);
            } else if (onLatest) await follow();
            else await probe();
          })
        : undefined;
      started = true;
      showState({ phase: "loading" });
      reload(false);
    },
  );
  // What grew reads what came after, while the newest blocks are held, and a file
  // that was not yet bound, present or readable is tried again.
  createChangeEffect(
    () => input.grown(),
    () => {
      if (!started) return;
      if (phase === "ready") {
        if (onLatest) void reads?.poke();
      } else if (
        phase === "empty" ||
        (phase === "unavailable" &&
          (unavailable === "session_pending" ||
            unavailable === "file_missing" ||
            unavailable === "file_unreadable"))
      ) {
        reload(true);
      }
    },
  );
  // A fresh install of the core's state reads the newest page once.
  let rereadSeen = false;
  createEffect(
    () => input.reread?.(),
    () => {
      if (!rereadSeen) {
        rereadSeen = true;
        return;
      }
      if (started && phase !== "loading") reload(true);
    },
  );
  // A change of the agent, or events that may have been lost, reads what came
  // after too, and while the owner is on older pages it only looks for a changed
  // session.
  createChangeEffect(
    () => input.nudge(),
    () => {
      if (!started) return;
      if (phase === "ready") {
        void reads?.poke();
      } else if (phase !== "loading") reload(true);
    },
  );
  onCleanup(() => {
    epoch += 1;
    visit.abort();
    reads?.stop();
  });

  return {
    feed,
    replies,
    state,
    older,
    loadingOlder,
    atLatest,
    loadOlder,
    settle,
    /** The way back to the newest page. */
    latest: () => reload(false),
    retry: () => reload(false),
    configureCodex,
  };
}
