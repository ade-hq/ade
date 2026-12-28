import { Show } from "solid-js";
import { strings } from "../strings";
import type { HeldAnswer } from "./held-answer";

/**
 * What the turn after the answer may cost, beside its button. A line that has
 * gone leaves its place empty, so nothing moves up under a finger.
 */
export function HeldAnswerLine(props: { id: string; held: HeldAnswer }) {
  return (
    <Show when={props.held.line() || props.held.placed()}>
      <p
        id={props.id}
        class="answer-held"
        role="status"
        data-gone={props.held.line() ? undefined : ""}
      >
        {strings.team.task.answer.silent}
      </p>
    </Show>
  );
}
