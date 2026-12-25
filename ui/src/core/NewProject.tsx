// The real source registers an existing Git repository by path, on a core
// without `create_project`; with it «Уже есть репозиторий» in the wizard does.
import { Show, createSignal, createUniqueId } from "solid-js";
import type { JSX } from "@solidjs/web";
import { isTauri } from "@tauri-apps/api/core";
import { canPickFolder, pickFolder } from "../accounts/folderPicker";
import type { CoreActions } from "../data/projects-source";
import { PlusIcon } from "../shell/icons";
import { strings } from "../strings";
import { ActionError, Progress, createAction, useCore } from "./parts";

const text = strings.core.newProject;

function NewProjectDialog(props: { core: CoreActions }) {
  const action = createAction(props.core);
  const [path, setPath] = createSignal("");
  const [picking, setPicking] = createSignal(false);
  const [pickFailed, setPickFailed] = createSignal(false);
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
    setPickFailed(false);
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

  const chooseFolder = async () => {
    const started = opening;
    setPicking(true);
    try {
      const folder = await pickFolder(strings.desktopPickers.projectFolder);
      if (dialog?.open && opening === started) {
        setPickFailed(false);
        if (folder !== null) {
          action.clear();
          setPath(folder);
        }
      }
    } catch {
      if (dialog?.open && opening === started) setPickFailed(true);
    } finally {
      setPicking(false);
    }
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
      <button
        type="button"
        class="primary"
        data-new-project=""
        disabled={!props.core.terminalClient()}
        onClick={show}
      >
        <PlusIcon />
        {text.title}
      </button>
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
          <div class="core-path-picker">
            <input
              id={pathId}
              name="path"
              type="text"
              autocomplete="off"
              spellcheck={false}
              translate="no"
              aria-describedby={hintRoot() ? hintId : undefined}
              value={path()}
              onInput={(event) => {
                setPickFailed(false);
                setPath(event.currentTarget.value);
              }}
            />
            <Show when={canPickFolder()}>
              <button
                type="button"
                disabled={picking() || action.running()}
                onClick={chooseFolder}
              >
                {strings.desktopPickers.chooseFolder}
              </button>
            </Show>
          </div>
          <Show when={pickFailed()}>
            <p class="press-answer" role="alert">
              {strings.ownerPages.pickFailed}
            </p>
          </Show>
          <Show when={hintRoot()}>
            {(root) => (
              <p id={hintId} class="muted">
                {text.hint(root())}
              </p>
            )}
          </Show>
          <Progress action={action} what={text.adding} />
          <div class="core-form-actions">
            <button
              type="submit"
              class="primary"
              disabled={picking() || action.running()}
            >
              {text.submit}
            </button>
            <button type="button" class="quiet" onClick={close}>
              {text.cancel}
            </button>
          </div>
          <ActionError action={action} />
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
