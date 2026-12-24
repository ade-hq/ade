import { Show } from "solid-js";
import type { Common_AccountClient } from "../ipc/wire.generated";
import { strings } from "../strings";
import { unmeasuredName } from "./unmeasured";

const text = strings.accounts.unmeasured;

/**
 * In the place of the ceiling of a subscription whose use is never measured (accounts.md 4.4):
 * only the pause, and a ceiling above 0 that already stands, with its removal where it can be.
 */
export function UnmeasuredCeiling(props: {
  client: Common_AccountClient;
  /** The ceiling above 0 that stands, if any. */
  standing: number | null;
  paused: boolean;
  disabled?: boolean;
  pause: (on: boolean) => void;
  remove?: () => void;
}) {
  return (
    <>
      <p class="muted">{text.note(unmeasuredName(props.client))}</p>
      <Show when={props.standing}>
        {(percent) => (
          <>
            <p role="status">{text.standing(percent())}</p>
            <Show when={props.remove}>
              <button
                type="button"
                class="quiet"
                disabled={props.disabled}
                onClick={() => props.remove?.()}
              >
                {text.remove}
              </button>
            </Show>
          </>
        )}
      </Show>
      <label class="accounts-check">
        <input
          type="checkbox"
          checked={props.paused}
          disabled={props.disabled}
          onChange={(event) => props.pause(event.currentTarget.checked)}
        />
        {text.pause}
      </label>
      <p class="muted">{text.pauseNote}</p>
    </>
  );
}
