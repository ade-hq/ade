import { Show } from "solid-js";
import { strings } from "../strings";
import type { createModelOptions } from "./ModelPicker";
import "./hooks-question.css";

/**
 * Before a start: Codex will open with its own question about ADE's hooks
 * (homes.md 3.2). The core says so for the account the start would use.
 */
export function HooksQuestion(props: {
  live: Pick<ReturnType<typeof createModelOptions>, "options">;
}) {
  return (
    <Show when={props.live.options()?.codex_hooks_question}>
      <p class="hooks-question" role="status">
        {strings.terminal.role.hookStatus.beforeStart}
      </p>
    </Show>
  );
}
