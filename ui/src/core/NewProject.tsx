// The real source registers an existing Git repository by path, on a core
// without `create_project`; with it «Уже есть репозиторий» in the wizard does.
import { Show, createSignal, createUniqueId } from "solid-js";
import type { JSX } from "@solidjs/web";
import type { CoreActions } from "../data/projects-source";
import { PlusIcon } from "../shell/icons";
import { strings } from "../strings";
import { ErrorMessage, Progress, createAction, useCore } from "./parts";

const text = strings.core.newProject;

function NewProjectDialog(props: { core: CoreActions }) {
  const action = createAction(props.core);
  const [path, setPath] = createSignal("");
  const titleId = createUniqueId();
  const pathId = createUniqueId();
  const hintId = createUniqueId();
  let dialog: HTMLDialogElement | undefined;

  const show = () => {
    const root = props.core.projectsRoot();
    setPath(root ? `${root}/` : "");
    action.clear();
    dialog?.showModal();
  };

  const submit = async (event: SubmitEvent) => {
    event.preventDefault();
    const value = path().trim();
    if (!value) return;
    const done = await action.run((track) =>
      props.core.registerProject(value, track),
    );
    if (done) dialog?.close();
  };

  return (
    <>
      <button
        type="button"
        class="primary"
        data-new-project=""
        disabled={props.core.connection().state !== "live"}
        onClick={show}
      >
        <PlusIcon />
        {text.title}
      </button>
      <dialog
        class="core-dialog"
        aria-labelledby={titleId}
        ref={(element) => (dialog = element)}
      >
        <form class="core-form" onSubmit={(event) => void submit(event)}>
          <h2 id={titleId}>{text.title}</h2>
          <label for={pathId}>{text.path}</label>
          <input
            id={pathId}
            name="path"
            type="text"
            autocomplete="off"
            spellcheck={false}
            translate="no"
            aria-describedby={hintId}
            value={path()}
            onInput={(event) => setPath(event.currentTarget.value)}
          />
          <Show when={props.core.projectsRoot()}>
            {(root) => (
              <p id={hintId} class="muted">
                {text.hint(root())}
              </p>
            )}
          </Show>
          <Progress action={action} what={text.adding} />
          <Show when={action.error()}>
            {(error) => <ErrorMessage error={error()} />}
          </Show>
          <div class="core-form-actions">
            <button type="submit" class="primary" disabled={action.running()}>
              {text.submit}
            </button>
            <button type="button" class="quiet" onClick={() => dialog?.close()}>
              {text.cancel}
            </button>
          </div>
        </form>
      </dialog>
    </>
  );
}

export function NewProjectButton(props: { fallback: JSX.Element }) {
  const core = useCore();
  return (
    // A core with `create_project` adds through «Новый проект» (projects.md).
    <Show
      when={core && !core.creation() ? core : null}
      fallback={props.fallback}
    >
      {(actions) => <NewProjectDialog core={actions()} />}
    </Show>
  );
}
