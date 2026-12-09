// One short message at the bottom of the window: what a control that does
// nothing yet would do, or what a demo action changed. A polite live region,
// so a screen reader reads it without moving focus.
import {
  Show,
  createContext,
  createSignal,
  onCleanup,
  useContext,
} from "solid-js";
import type { JSX } from "@solidjs/web";

const showFor = 4000;

export interface Notice {
  say(text: string): void;
}

const NoticeContext = createContext<Notice>({ say: () => undefined });

export function useNotice(): Notice {
  return useContext(NoticeContext);
}

export function NoticeProvider(props: { children: JSX.Element }) {
  const [text, setText] = createSignal<string | null>(null);
  // The same message twice in a row is announced again.
  const [serial, setSerial] = createSignal(0);
  let timer: ReturnType<typeof setTimeout> | undefined;
  onCleanup(() => clearTimeout(timer));
  const notice: Notice = {
    say(next) {
      clearTimeout(timer);
      setText(next);
      setSerial((value) => value + 1);
      timer = setTimeout(() => setText(null), showFor);
    },
  };
  return (
    <NoticeContext value={notice}>
      {props.children}
      <div class="notice-region" role="status" aria-live="polite">
        <Show when={text()} keyed>
          {(message) => (
            <p class="notice" data-serial={serial()}>
              {message}
            </p>
          )}
        </Show>
      </div>
    </NoticeContext>
  );
}
