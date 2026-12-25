import { invoke, isTauri } from "@tauri-apps/api/core";
import { Show, createSignal, createUniqueId, onSettled } from "solid-js";
import { Portal, type JSX } from "@solidjs/web";
import { canPickFolder, pickProgram } from "../accounts/folderPicker";
import { desktopWindow } from "../desktop";
import { Dropdown, type DropdownOption } from "../shell/Dropdown";
import { OpenIcon } from "../shell/icons";
import { useNotice } from "../shell/notice";
import { strings } from "../strings";
import { settingText } from "./settings-registry";

const text = strings.editor;
const key = "ade.desktop.editor.v1";

export interface EditorChoice {
  id: string;
  command?: string;
}

function readChoice(): EditorChoice | undefined {
  try {
    const value: unknown = JSON.parse(localStorage.getItem(key) ?? "null");
    if (typeof value !== "object" || value === null || !("id" in value)) return;
    const { id } = value;
    if (typeof id !== "string" || !id) return;
    if (id !== "other") return { id };
    if (
      "command" in value &&
      typeof value.command === "string" &&
      value.command.trim()
    )
      return { id, command: value.command };
  } catch {
    // An unavailable store or invalid preference leaves the editor unset.
  }
}

const [choice, setChoice] = createSignal(readChoice());
export { choice as editorChoice };

export function editorSupported(): boolean {
  return isTauri() && desktopWindow()?.editorSupported === true;
}

function selectEditor(editor: EditorChoice) {
  localStorage.setItem(key, JSON.stringify(editor));
  setChoice(editor);
}

function EditorForm(props: {
  initial?: EditorChoice;
  action: string;
  submit: (editor: EditorChoice) => void;
  cancel?: () => void;
}) {
  const [id, setId] = createSignal(props.initial?.id ?? "");
  const [command, setCommand] = createSignal(props.initial?.command ?? "");
  const [picking, setPicking] = createSignal(false);
  const [pickFailed, setPickFailed] = createSignal(false);
  const [options, setOptions] = createSignal<{ id: string; label: string }[]>(
    [],
  );
  const [loading, setLoading] = createSignal(true);
  const [error, setError] = createSignal<"detect" | "save">();
  const input = createUniqueId();
  const label = () => settingText("editor", "label");
  const unavailable = () =>
    id() && id() !== "other" && !options().some((option) => option.id === id());

  onSettled(() => {
    void invoke<{ id: string; label: string }[]>("editor_options")
      .then(setOptions, () => setError("detect"))
      .finally(() => setLoading(false));
  });

  const choices = (): DropdownOption<string>[] => [
    {
      value: "",
      label: loading() ? text.detecting : text.unset,
      disabled: true,
    },
    ...options().map(({ id, label }) => ({
      value: id,
      label:
        id === "system"
          ? text.system(label.replace("xdg-open", "xdg‑open"))
          : label,
    })),
    ...(unavailable()
      ? [{ value: id(), label: text.unavailable, disabled: true }]
      : []),
    { value: "other", label: text.other },
  ];
  const ready = () =>
    !!id() && !unavailable() && (id() !== "other" || !!command().trim());
  const changed = () =>
    id() !== props.initial?.id ||
    (id() === "other" && command().trim() !== props.initial?.command);

  async function chooseProgram() {
    setPicking(true);
    try {
      const path = await pickProgram(strings.desktopPickers.chooseProgram);
      setPickFailed(false);
      if (path !== null && id() === "other") setCommand(path);
    } catch {
      if (id() === "other") setPickFailed(true);
    } finally {
      setPicking(false);
    }
  }

  function submit(event: SubmitEvent) {
    event.preventDefault();
    if (picking() || !ready() || !changed()) return;
    const editor =
      id() === "other" ? { id: id(), command: command().trim() } : { id: id() };
    try {
      selectEditor(editor);
    } catch {
      setError("save");
      return;
    }
    props.submit(editor);
  }

  return (
    <form class="core-form editor-form" onSubmit={submit}>
      <Dropdown
        label={label()}
        value={id()}
        options={choices()}
        onChange={(value) => {
          setPickFailed(false);
          setId(value);
        }}
        disabled={loading()}
        anchored
      />
      <Show when={id() === "other"}>
        <label for={input}>{text.command}</label>
        <div class="core-path-picker">
          <input
            id={input}
            type="text"
            value={command()}
            spellcheck={false}
            onInput={(event) => {
              setPickFailed(false);
              setCommand(event.currentTarget.value);
            }}
          />
          <Show when={canPickFolder()}>
            <button type="button" disabled={picking()} onClick={chooseProgram}>
              {strings.desktopPickers.chooseProgram}
            </button>
          </Show>
        </div>
        <Show when={pickFailed()}>
          <p class="press-answer" role="alert">
            {strings.ownerPages.pickFailed}
          </p>
        </Show>
        <p class="muted">{text.commandHint}</p>
      </Show>
      <Show when={error()}>
        {(failure) => (
          <p role="alert">
            {failure() === "detect" ? text.detectFailed : text.saveFailed}
          </p>
        )}
      </Show>
      <div class="core-form-actions">
        <button
          type="submit"
          class="primary"
          disabled={picking() || !ready() || !changed()}
        >
          {props.action}
        </button>
        <Show when={props.cancel}>
          {(cancel) => (
            <button type="button" class="quiet" onClick={cancel()}>
              {strings.core.settings.cancel}
            </button>
          )}
        </Show>
      </div>
    </form>
  );
}

export function EditorSetting() {
  return (
    <Show when={editorSupported()}>
      <div class="settings-row editor-setting">
        <span class="settings-row-text">
          <span>{settingText("editor", "label")}</span>
          <span class="muted">{settingText("editor", "description")}</span>
        </span>
        <EditorForm initial={choice()} action={text.save} submit={() => {}} />
      </div>
    </Show>
  );
}

export function ChooseEditor(props: {
  choose: (editor: EditorChoice) => void;
  close: () => void;
}) {
  const heading = createUniqueId();
  let dialog: HTMLDialogElement | undefined;
  onSettled(() => dialog?.showModal());
  return (
    <dialog
      class="core-dialog editor-dialog"
      aria-labelledby={heading}
      ref={(element) => (dialog = element)}
      onClose={props.close}
    >
      <h2 id={heading}>{text.choose}</h2>
      <EditorForm
        action={strings.shell.header.openIde}
        submit={(editor) => {
          dialog?.close();
          props.choose(editor);
        }}
        cancel={() => dialog?.close()}
      />
    </dialog>
  );
}

export function OpenInIde(props: {
  folder: string;
  class?: string;
  targetName?: string;
}): JSX.Element {
  const notice = useNotice();
  const [target, setTarget] = createSignal<string>();
  const [opening, setOpening] = createSignal(false);

  async function open(editor: EditorChoice, folder: string) {
    setOpening(true);
    try {
      await invoke("open_editor", { ...editor, folder });
    } catch {
      notice.say(text.openFailed);
    } finally {
      setOpening(false);
    }
  }

  return (
    <>
      <button
        type="button"
        class={props.class ?? "ov-button editor-action"}
        data-action="project.openInEditor"
        disabled={opening()}
        title={props.folder}
        onClick={() => {
          const editor = choice();
          if (editor) void open(editor, props.folder);
          else setTarget(props.folder);
        }}
      >
        <OpenIcon />
        <span class="editor-action-label">
          {strings.shell.header.openIde}
          <Show when={props.targetName}>
            {" · "}
            <bdi translate="no">{props.targetName}</bdi>
          </Show>
        </span>
      </button>
      <Show when={target()} keyed>
        {(folder) => (
          <Portal>
            <ChooseEditor
              choose={(editor) => {
                setTarget(undefined);
                void open(editor, folder);
              }}
              close={() => setTarget(undefined)}
            />
          </Portal>
        )}
      </Show>
    </>
  );
}
