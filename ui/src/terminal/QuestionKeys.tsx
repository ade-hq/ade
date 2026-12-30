import { createEffect, For, onSettled } from "solid-js";
import { arriving, revealQuietly } from "../actions/arrival";
import { strings } from "../strings";
import { questionKeys, type QuestionKey } from "./keys";

/**
 * ADE-722: keys under an agent's question, so that one digit needs no on-screen
 * keyboard. They are keys and not answers: which answer a digit gives is the
 * client's to say. Only a phone shows them (terminal.css).
 */
export function QuestionKeys(props: {
  disabled: boolean;
  afterRefusal: boolean;
  /** A finger is down on the key. */
  begin: (key: QuestionKey) => void;
  /** The key is pressed, at `at` ms of the page's clock. */
  press: (key: QuestionKey, at: number) => void;
}) {
  const names: Partial<Record<QuestionKey, () => string>> = {
    "↑": () => strings.terminal.keys.up,
    "↓": () => strings.terminal.keys.down,
  };
  let row!: HTMLDivElement;
  createEffect(
    () => props.afterRefusal,
    (afterRefusal) =>
      onSettled(() => {
        // The refusal can put a status message above a row that is already open.
        // Keep the keys within reach while the person is at the terminal's end.
        const { top, height } = row.getBoundingClientRect();
        const view = window.visualViewport;
        const end = view ? view.offsetTop + view.height : window.innerHeight;
        const trace = (
          window as Window & {
            __ade1186PhoneKeys?: {
              mark: (source: string, details: object) => void;
            };
          }
        ).__ade1186PhoneKeys;
        const guardPassed = Boolean(height && top - height < end);
        const arrivalQuiet = guardPassed ? arriving() : null;
        const scrollYBefore = trace ? window.scrollY : undefined;
        const pageTopBefore = trace ? view?.pageTop : undefined;
        if (arrivalQuiet !== null)
          revealQuietly(row, { block: "nearest" }, arrivalQuiet);
        const scrollIntoViewCalled = arrivalQuiet === false;
        trace?.mark("keys-reveal", {
          afterRefusal,
          top,
          height,
          end,
          guardPassed,
          arrivalQuiet,
          scrollIntoViewCalled,
          scrollYBefore,
          pageTopBefore,
          scrolled:
            scrollIntoViewCalled &&
            (window.scrollY !== scrollYBefore ||
              view?.pageTop !== pageTopBefore ||
              row.getBoundingClientRect().top !== top),
        });
      }),
  );
  return (
    <div
      class="terminal-keys"
      role="group"
      aria-label={strings.terminal.keys.title}
      ref={(element) => (row = element)}
    >
      <For each={questionKeys}>
        {(key) => (
          <button
            type="button"
            disabled={props.disabled}
            aria-label={names[key]?.()}
            onPointerDown={() => props.begin(key)}
            // The focus stays where it is, and the keyboard as it is.
            onMouseDown={(event) => event.preventDefault()}
            onClick={(event) => props.press(key, event.timeStamp)}
          >
            {key}
          </button>
        )}
      </For>
    </div>
  );
}
