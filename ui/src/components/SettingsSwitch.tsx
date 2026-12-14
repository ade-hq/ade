import { Show } from "solid-js";

export function SettingsSwitch(props: {
  label: string;
  hint?: string;
  checked: boolean;
  onChange: (checked: boolean) => void;
  disabled?: boolean;
  class?: string;
}) {
  return (
    <label class={["settings-switch", props.class]}>
      <span class="settings-switch-text">
        <span>{props.label}</span>
        <Show when={props.hint}>
          {(hint) => <span class="muted">{hint()}</span>}
        </Show>
      </span>
      <input
        type="checkbox"
        role="switch"
        checked={props.checked}
        disabled={props.disabled}
        onChange={(event) => {
          const next = event.currentTarget.checked;
          event.currentTarget.checked = props.checked;
          props.onChange(next);
        }}
      />
    </label>
  );
}
