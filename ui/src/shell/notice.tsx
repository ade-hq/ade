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

export interface Notice {
  say(text: string, forMs?: number): void;
  /** Read aloud only, for a sentence that already stands on screen. */
  announce(text: string): void;
}

const NoticeContext = createContext<Notice>({
  say: () => undefined,
  announce: () => undefined,
});

export function useNotice(): Notice {
  return useContext(NoticeContext);
}

export function NoticeProvider(props: { children: JSX.Element }) {
  const [text, setText] = createSignal<string | null>(null);
  // The same message twice in a row is announced again.
  const [serial, setSerial] = createSignal(0);
  let timer: ReturnType<typeof setTimeout> | undefined;
  onCleanup(() => clearTimeout(timer));
  // An object, so the same sentence twice in a row is a new line each time.
  const [spoken, setSpoken] = createSignal<{ text: string } | null>(null);
  let spokenTimer: ReturnType<typeof setTimeout> | undefined;
  onCleanup(() => clearTimeout(spokenTimer));
  const notice: Notice = {
    say(next, forMs = showFor) {
      clearTimeout(timer);
      setText(next);
      setSerial((value) => value + 1);
      timer = setTimeout(() => setText(null), forMs);
    },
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
