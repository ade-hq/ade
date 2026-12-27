import {
  Show,
  createEffect,
  createSignal,
  createUniqueId,
  onSettled,
} from "solid-js";
import type { JSX } from "@solidjs/web";
import { ModelPicker, createModelOptions } from "../clients/ModelPicker";
import { strings } from "../strings";
import { Progress } from "./parts";
import type { ProjectTerminalActions } from "./ProjectTerminals";
import type { TerminalAgentChoice } from "./terminal-agent-menu";

export function TerminalAgentPrompt(props: {
  choices: TerminalAgentChoice;
  needsModel: boolean;
  title: string;
  label: string;
  controls: ProjectTerminalActions;
  start: (model?: string) => Promise<boolean> | undefined;
  operationError: () => JSX.Element;
  close: () => void;
  restoreFocus?: () => void;
}) {
  const heading = createUniqueId();
  const [model, setModel] = createSignal("");
  const [pressed, setPressed] = createSignal(false);
  const models = createModelOptions(props.controls.accounts, () => {
    const account = props.choices.account;
    return props.needsModel && account
      ? {
          client: account.client,
          account_id: account.id,
          project_id: props.controls.projectId(),
        }
      : undefined;
  });
  const ready = () =>
    props.choices.state === "ready" &&
    (!props.needsModel ||
      /^[a-z\d][\w.:@+[\]-]*\/[\w.:/@+[\]-]+$/i.test(model().trim())) &&
    !props.controls.busy();
  const cancel = () => {
    const restore = props.restoreFocus;
    props.close();
    restore?.();
  };
  let dialog: HTMLDialogElement | undefined;
  let cancelButton: HTMLButtonElement | undefined;
  onSettled(() => {
    if (dialog?.isConnected) dialog.showModal();
  });
  createEffect(
    () => props.choices.terms,
    () => {
      if (props.choices.changed) onSettled(() => cancelButton?.focus());
    },
  );
  return (
    <dialog
      class="core-dialog terminal-session-dialog"
      aria-labelledby={heading}
      ref={(element) => (dialog = element)}
      onCancel={(event) => {
        event.preventDefault();
        cancel();
      }}
    >
      <form
        class="core-form"
        onSubmit={async (event) => {
          event.preventDefault();
          if (!ready()) return;
          setPressed(true);
          if (await props.start(props.needsModel ? model().trim() : undefined))
            props.close();
        }}
      >
        <h2 id={heading}>{props.title}</h2>
        <Show when={props.choices.changed}>
          <p>{strings.terminal.agentTermsChanged}</p>
        </Show>
        <p>{props.choices.hint}</p>
        <Show when={props.choices.cost}>{(cost) => <p>{cost()}</p>}</Show>
        <Show when={props.needsModel}>
          <ModelPicker
            live={models}
            model={model()}
            disabled={props.controls.busy()}
            onModel={setModel}
            typedHint={strings.modelPicker.identifierForm}
          />
        </Show>
        <div class="core-form-actions">
          <button type="submit" class="primary" disabled={!ready()}>
            {props.label}
          </button>
          <button
            type="button"
            class="quiet"
            ref={(element) => (cancelButton = element)}
            autofocus={Boolean(
              props.choices.confirmKey || props.choices.changed,
            )}
            onClick={cancel}
          >
            {strings.terminal.role.cancel}
          </button>
        </div>
        <Show when={pressed() && props.controls.action.running()}>
          <Progress
            action={props.controls.action}
            what={strings.terminal.launching}
          />
        </Show>
        <Show when={pressed()}>{props.operationError()}</Show>
      </form>
    </dialog>
  );
}
