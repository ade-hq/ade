// One short message at the bottom of the window: what a control that does
// nothing yet would do, or what a demo action changed. A polite live region,
// so a screen reader reads it without moving focus. The same region reads a
// sentence that already stands elsewhere on screen, unseen here.
import {
  Show,
  createContext,
  createSignal,
  onCleanup,
  useContext,
} from "solid-js";
import type { JSX } from "@solidjs/web";

const showFor = 4000;
/** For the answer to a press that came too late: the person looks elsewhere at first. */
export const lateFor = 10_000;

/** One message that has been said. It never touches a later one. */
export interface Said {
  /** Other words in its place while it still stands, and how long from now. */
  change(text: string, forMs?: number): void;
}

export interface Notice {
  /** `gone` runs once, when its time is over or another message takes its place. */
  say(text: string, forMs?: number, gone?: () => void): Said;
  /** Read aloud only, for a sentence that already stands on screen. */
  announce(text: string): void;
}

const NoticeContext = createContext<Notice>({
  say: () => ({ change: () => undefined }),
  announce: () => undefined,
});

export function useNotice(): Notice {
  return useContext(NoticeContext);
}

/** The one message at the bottom of the window. */
export function createSaid() {
  const [text, setText] = createSignal<string | null>(null);
  // The same message twice in a row is announced again.
  const [serial, setSerial] = createSignal(0);
  let timer: ReturnType<typeof setTimeout> | undefined;
  let standing: { text: string; gone?: () => void } | undefined;
  const ends = () => {
    clearTimeout(timer);
    const { gone } = standing ?? {};
    standing = undefined;
    gone?.();
  };
  const draws = (next: string) => {
    setText(next);
    setSerial((value) => value + 1);
  };
  const stands = (forMs: number) => {
    clearTimeout(timer);
    timer = setTimeout(() => {
      setText(null);
      ends();
    }, forMs);
  };
  const say: Notice["say"] = (next, forMs = showFor, gone) => {
    ends();
    const mine = { text: next, gone };
    standing = mine;
    draws(next);
    stands(forMs);
    return {
      change(words, forMs) {
        if (standing !== mine || mine.text === words) return;
        mine.text = words;
        draws(words);
        if (forMs !== undefined) stands(forMs);
      },
    };
  };
  return { text, serial, say, ends };
}

export function NoticeProvider(props: { children: JSX.Element }) {
  const { text, serial, say, ends } = createSaid();
  onCleanup(ends);
  // An object, so the same sentence twice in a row is a new line each time.
  const [spoken, setSpoken] = createSignal<{ text: string } | null>(null);
  let spokenTimer: ReturnType<typeof setTimeout> | undefined;
  onCleanup(() => clearTimeout(spokenTimer));
  const notice: Notice = {
    say,
    announce(next) {
      clearTimeout(spokenTimer);
      setSpoken({ text: next });
      spokenTimer = setTimeout(() => setSpoken(null), showFor);
    },
  };
  return (
    <NoticeContext value={notice}>
      {props.children}
      <div
        class="notice-region"
        role="status"
        aria-live="polite"
        aria-atomic="false"
      >
        <Show when={text()} keyed>
          {(message) => (
            <p class="notice" data-serial={serial()}>
              {message}
            </p>
          )}
        </Show>
        <Show when={spoken()} keyed>
          {(message) => (
            <p class="visually-hidden" data-announced="">
              {message.text}
            </p>
          )}
        </Show>
      </div>
    </NoticeContext>
  );
}
