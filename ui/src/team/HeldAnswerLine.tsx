import { Show, onSettled } from "solid-js";
import { strings } from "../strings";
import type { HeldAnswer } from "./held-answer";
import { watchLine } from "./line-view";

/**
 * What the turn after the answer may cost, beside its button. A line that has
 * gone leaves its place empty, so nothing moves up under a finger.
 */
export function HeldAnswerLine(props: { id: string; held: HeldAnswer }) {
  return (
    <Show when={props.held.line() || props.held.placed()}>
      <Line id={props.id} held={props.held} />
    </Show>
  );
}

function Line(props: { id: string; held: HeldAnswer }) {
  let line: HTMLElement | undefined;
  onSettled(() => {
    if (!line) return;
    const { held } = props;
    const view = watchLine(line);
    held.watched(view);
    return () => {
      view.stop();
      held.watched(undefined);
    };
  });
  return (
    <p
      ref={(element) => (line = element)}
      id={props.id}
      class="answer-held"
      role="status"
      data-gone={props.held.line() ? undefined : ""}
    >
      {strings.team.task.answer.silent}
    </p>
  );
}
