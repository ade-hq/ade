// Removing a project from ADE's list on the real source (`project.remove`),
// in the «Настройки» tab. It touches no file, branch or worktree.
import { Show, createSignal } from "solid-js";
import type { CoreActions, Project } from "../data/projects-source";
import { strings } from "../strings";
import { ErrorMessage, Progress, createAction } from "./parts";

const text = strings.core.settings;

export function CoreProjectRemoval(props: {
  core: CoreActions;
  project: Project;
  onRemoved: () => void;
}) {
  const action = createAction(props.core);
  const [confirming, setConfirming] = createSignal(false);

  const remove = async () => {
    setConfirming(false);
    const removed = await action.run((track) =>
      props.core.removeProject(props.project.id, track),
    );
    if (removed) props.onRemoved();
  };

  return (
    <div class="core-removal">
      <Show
        when={confirming()}
        fallback={
          <button
            type="button"
            class="ov-button quiet"
            disabled={action.running()}
            onClick={() => setConfirming(true)}
          >
            {strings.overview.settings.remove}
          </button>
        }
      >
        <div class="core-confirm" role="group" aria-label={text.remove}>
          <p>{text.confirm(props.project.name)}</p>
          <button type="button" onClick={() => void remove()}>
            {text.confirmRemove}
          </button>
          <button
            type="button"
            class="quiet"
            onClick={() => setConfirming(false)}
          >
            {text.cancel}
          </button>
        </div>
      </Show>
      <Progress action={action} what={text.removing} />
      <Show when={action.error()}>
        {(error) => <ErrorMessage error={error()} />}
      </Show>
    </div>
  );
}
