// Which window of the browser holds the phone's connection (ADE-748). All windows
// share the phone's key, and the relay delivers only to the newest socket of a
// key, so two that connect silence each other in turn. The browser's own lock
// decides: only its holder connects. The browser hands the lock on when a window
// closes or crashes, so the windows need no messages and no time limits.

/** One key means one lock, whichever core and relay a window is on. */
export const CONNECTION_LOCK = "ade.remote.connection.v1";

/** What the turn needs of the browser; the unit cases bring their own. */
export interface TurnWindow {
  locks: Pick<LockManager, "request">;
  document: EventTarget &
    Pick<Document, "hasFocus"> & {
      readonly visibilityState: DocumentVisibilityState;
    };
  window: EventTarget;
}

export interface TurnEvents {
  /** This window may connect from now on. */
  gained(): void;
  /** Another window has the connection: this one lets go and does not dial. */
  lost(): void;
}

export interface Turn {
  /** Whether this window may have a connection. */
  mine(): boolean;
  /** The person turns to this window: it takes the connection, wherever it is. */
  take(): void;
  /** The page goes away; `take` brings it back. */
  leave(): void;
  stop(): void;
}

/** Without the browser's locks every window connects, as before ADE-748. */
const always: Turn = {
  mine: () => true,
  take: () => undefined,
  leave: () => undefined,
  stop: () => undefined,
};

type Claim = {
  /**
   * `asked`: the browser answers at once. `queued`: behind the holder. `kept`:
   * given back by a hidden window and asked for again in the same moment.
   */
  state: "asked" | "queued" | "held" | "kept";
  /** Gives the lock back, or takes the request out of the queue. */
  end(): void;
};

/** `browser` is undefined where there are no locks (no https, or an old browser). */
export function createTurn(
  browser: TurnWindow | undefined,
  events: TurnEvents,
): Turn {
  if (!browser) return always;
  const { locks, document, window } = browser;
  /** The one request that counts; an older one gives its lock back at once. */
  let claim: Claim | undefined;
  /** The browser refuses its locks altogether. */
  let refused = false;
  const visible = () => document.visibilityState !== "hidden";
  const mine = () =>
    refused || claim?.state === "held" || claim?.state === "kept";

  function request(state: Exclude<Claim["state"], "held">, steal = false) {
    const queued = new AbortController();
    const own: Claim = { state, end: () => queued.abort() };
    claim = own;
    locks
      .request(
        CONNECTION_LOCK,
        steal
          ? { steal }
          : state === "queued"
            ? { signal: queued.signal }
            : { ifAvailable: true },
        (lock) => {
          if (claim !== own) return;
          if (!lock) {
            // Seen again while the browser still answered the hidden window.
            away(visible());
            return;
          }
          const kept = own.state === "kept";
          own.state = "held";
          const released = new Promise<void>((resolve) => {
            own.end = resolve;
          });
          if (!kept) {
            events.gained();
            // Hidden before the browser answered: a window that waits goes first.
            if (state === "queued" || steal) hide();
          }
          return released;
        },
      )
      .then(
        () => {
          // A hidden window gave it back. Whoever waits has it by now.
          if (claim === own && own.state === "kept") request("kept");
        },
        (problem: unknown) => {
          if (claim !== own) return;
          // Taken by another window, whose turn is the later one unless this one
          // was given up only for being hidden.
          if (problem instanceof DOMException && problem.name === "AbortError")
            away(own.state === "kept" && visible());
          else {
            claim = undefined;
            refused = true;
            events.gained();
          }
        },
      );
  }

  /** Another window has it. A window in view waits for it, without dialling. */
  function away(returned: boolean) {
    claim = undefined;
    events.lost();
    if (returned) take();
    else if (visible()) request("queued");
  }

  /**
   * The person turns to a window that has the lock, or is about to. Another one's
   * request may be under way at that moment: it is the older turn, yet it would
   * take the lock. This empty request is answered behind it. Once for each turn,
   * so no two windows can take the lock back and forth.
   */
  function confirm(own: Claim) {
    locks
      .request(CONNECTION_LOCK, { ifAvailable: true }, () => undefined)
      .then(
        () => {
          const lost = claim !== own && claim?.state === "queued";
          if (lost && visible() && document.hasFocus()) take();
        },
        () => undefined,
      );
  }

  function take() {
    if (refused) return;
    if (claim && claim.state !== "queued") {
      // A free lock would be this request's for a moment, and `kept` needs it.
      if (claim.state !== "kept") confirm(claim);
      return;
    }
    const waited = claim;
    claim = undefined;
    waited?.end();
    // A window opened in the background leaves the one in view its connection.
    request("asked", visible());
  }

  function leave() {
    const own = claim;
    claim = undefined;
    own?.end();
  }

  /** A hidden window never waits, and keeps the lock only if nobody else does. */
  function hide() {
    if (visible()) return;
    if (claim?.state === "queued") leave();
    else if (claim?.state === "held") {
      claim.state = "kept";
      claim.end();
    }
  }

  const seen = () => {
    if (visible()) take();
    else hide();
  };
  const focused = () => take();
  document.addEventListener("visibilitychange", seen);
  window.addEventListener("focus", focused);

  return {
    mine,
    take,
    leave,
    stop() {
      document.removeEventListener("visibilitychange", seen);
      window.removeEventListener("focus", focused);
      leave();
    },
  };
}
