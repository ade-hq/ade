// The fields of a role's first message (projects.md 1.1), in the wizard and in «Добавить роль».
import { createUniqueId } from "solid-js";
import { Dropdown } from "../shell/Dropdown";
import { strings } from "../strings";
import {
  addedKinds,
  maxFirstMessage,
  shownMessage,
  type AddedKind,
  type Introduced,
} from "./first-message";

/** A text the role is given, with a line under it that says what becomes of it. */
export function RoleTextField(props: {
  label: string;
  hint: string;
  maxLength: number;
  value: string;
  onInput: (value: string) => void;
}) {
  const id = createUniqueId();
  const hint = createUniqueId();
  return (
    <div class="single-agent-field wizard-first-task-field">
      <label for={id}>{props.label}</label>
      <textarea
        id={id}
        class="role-input"
        rows="10"
        maxlength={props.maxLength}
        aria-describedby={hint}
        value={props.value}
        onInput={(event) => props.onInput(event.currentTarget.value)}
      />
      <p id={hint} class="role-hint">
        {props.hint}
      </p>
    </div>
  );
}

/** A role's first message: its introduction until the person changes it. */
export function FirstTaskField(props: {
  kind: Introduced;
  /** The core offers role control; without it there is no introduction. */
  control: boolean;
  prompt: string | null;
  hint: string;
  /** Said in place of `hint` while there is no message to send. */
  emptyHint?: string;
  onPrompt: (prompt: string) => void;
}) {
  const message = () => shownMessage(props.kind, props.prompt, props.control);
  return (
    <RoleTextField
      label={strings.team.roleForm.instruction}
      hint={message().trim() ? props.hint : (props.emptyHint ?? props.hint)}
      maxLength={maxFirstMessage}
      value={message()}
      onInput={props.onPrompt}
    />
  );
}

/** Whose introduction an added role starts from. It gives the role no rights. */
export function IntroductionField(props: {
  kind: AddedKind;
  disabled?: boolean;
  onKind: (kind: AddedKind) => void;
}) {
  const text = strings.wizard.core;
  const id = createUniqueId();
  const hint = createUniqueId();
  return (
    <div class="single-agent-field">
      <label for={id}>{text.introduction}</label>
      <Dropdown
        id={id}
        label={text.introduction}
        value={props.kind}
        describedBy={hint}
        disabled={props.disabled}
        options={addedKinds.map((value) => ({
          value,
          label: strings.control.sets[value],
        }))}
        onChange={props.onKind}
      />
      <p id={hint} class="role-hint">
        {text.introductionHint}
      </p>
    </div>
  );
}
