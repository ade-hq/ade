import { Show, createSignal } from "solid-js";
import type { CoreActions, Project } from "../data/projects-source";
import { strings } from "../strings";
import { ErrorMessage, Progress, createAction } from "./parts";

const text = strings.core.settings;
const sandbox = strings.core.sandbox;

export function CreateSandbox(props: {
  core: CoreActions;
  exists: boolean;
  onCreated: (projectId: string) => void;
}) {
  const action = createAction(props.core);
  return (
    <Show
      when={
        props.core.sandboxAvailable() &&
        (!props.exists || action.running() || action.error())
      }
    >
      <div class="core-removal">
        <button
          type="button"
          class="quiet"
          data-action="project.sandbox"
          disabled={action.running()}
          onClick={() => {
            void action.run(async (track) => {
              const project = await props.core.createSandbox(track);
              props.onCreated(project.id);
            }, "shown");
          }}
        >
          {sandbox.create}
        </button>
        <Progress action={action} what={sandbox.creating} />
        <Show when={action.error()}>
          {(error) => <ErrorMessage error={error()} />}
        </Show>
      </div>
    </Show>
  );
}

export function CoreProjectRemoval(props: {
  core: CoreActions;
  project: Project;
  onRemoved: () => void;
}) {
  const action = createAction(props.core);
  const [confirming, setConfirming] = createSignal(false);
  const removeLabel = () =>
    props.project.sandbox ? sandbox.remove : text.remove;

  const remove = async () => {
    setConfirming(false);
    const removed = await action.run(
      (track) =>
        props.project.sandbox
          ? props.core.removeSandbox(props.project, track)
          : props.core.removeProject(props.project.id, track),
      "shown",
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
            data-action="project.remove"
            disabled={
              action.running() ||
              (props.project.sandbox && !props.core.sandboxAvailable())
            }
            onClick={() => setConfirming(true)}
          >
            {props.project.sandbox
              ? sandbox.remove
              : strings.overview.settings.remove}
          </button>
        }
      >
        <div class="core-confirm" role="group" aria-label={removeLabel()}>
          <p>
            {props.project.sandbox
              ? sandbox.confirm(props.project.path)
              : text.confirm(props.project.name)}
          </p>
          <button
            type="button"
            class={props.project.sandbox ? "danger" : undefined}
            onClick={() => void remove()}
          >
            {props.project.sandbox ? sandbox.confirmRemove : text.confirmRemove}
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
      <Progress
        action={action}
        what={props.project.sandbox ? sandbox.removing : text.removing}
      />
      <Show when={action.error()}>
        {(error) => <ErrorMessage error={error()} />}
      </Show>
    </div>
  );
}
