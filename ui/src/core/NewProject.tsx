// The real source registers an existing Git repository by path, on a core
// without `create_project`; with it «Уже есть репозиторий» in the wizard does.
import { Show, createSignal, createUniqueId } from "solid-js";
import type { JSX } from "@solidjs/web";
import { isTauri } from "@tauri-apps/api/core";
import type { CoreActions } from "../data/projects-source";
import { PlusIcon } from "../shell/icons";
import { strings } from "../strings";
import { ErrorMessage, Progress, createAction, useCore } from "./parts";

const text = strings.core.newProject;

function NewProjectDialog(props: { core: CoreActions; hidden: boolean }) {
  const action = createAction(props.core);
  const [path, setPath] = createSignal("");
  const [hintRoot, setHintRoot] = createSignal<string | null>(null);
  const titleId = createUniqueId();
  const pathId = createUniqueId();
  const hintId = createUniqueId();
  let dialog: HTMLDialogElement | undefined;
  let opening = 0;

  const show = () => {
    if (!dialog || dialog.open) return;
    const localOwner =
      isTauri() &&
      props.core.terminalClient()?.welcome.principal.kind === "owner";
    const root = localOwner ? props.core.projectsRoot() : null;
    opening += 1;
    setHintRoot(root);
    setPath(root ? `${root}/` : "");
    action.clear();
    dialog.showModal();
  };

  const close = () => {
    setHintRoot(null);
    setPath("");
    dialog?.close();
  };

  const submit = async (event: SubmitEvent) => {
    event.preventDefault();
    const value = path().trim();
    if (!value) return;
    const submittedFrom = opening;
    const done = await action.run((track) =>
      props.core.registerProject(value, track),
    );
    if (done && dialog?.open && opening === submittedFrom) close();
  };

  return (
    <>
      <Show when={!props.hidden}>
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
      </Show>
      <dialog
        class="core-dialog"
        aria-labelledby={titleId}
        ref={(element) => (dialog = element)}
        onCancel={(event) => {
          event.preventDefault();
          close();
        }}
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
            aria-describedby={hintRoot() ? hintId : undefined}
            value={path()}
            onInput={(event) => setPath(event.currentTarget.value)}
          />
          <Show when={hintRoot()}>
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
            <button type="button" class="quiet" onClick={close}>
              {text.cancel}
            </button>
          </div>
        </form>
      </dialog>
    </>
  );
}

export function NewProjectButton(props: {
  /** Leaves out the button; an open dialog keeps what was typed. */
  hidden: boolean;
  fallback: JSX.Element;
}) {
  const core = useCore();
  return (
    // A core with `create_project` adds through «Новый проект» (projects.md).
    <Show
      when={core && !core.creation() ? core : null}
      fallback={props.fallback}
    >
      {(actions) => <NewProjectDialog core={actions()} hidden={props.hidden} />}
    </Show>
  );
}
