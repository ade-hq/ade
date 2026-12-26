// «Сохраняем…» under a control whose choice is on its way to the core. It appears after a second,
// since most saves are over by then, and lies over the control's lower edge, so nothing moves.
import { Show, createEffect, createSignal } from "solid-js";
import { strings } from "../strings";
import "./saving.css";

const SLOW_MS = 1_000;

/** The control stands in the nearest positioned box. */
export function Saving(props: { now: boolean }) {
  const [slow, setSlow] = createSignal(false);
  createEffect(
    () => props.now,
    (now) => {
      setSlow(false);
      if (!now) return;
      const timer = setTimeout(() => setSlow(true), SLOW_MS);
      return () => clearTimeout(timer);
    },
  );
  return (
    <Show when={props.now && slow()}>
      <span class="saving-mark" role="status">
        {strings.core.saving}
      </span>
    </Show>
  );
}
