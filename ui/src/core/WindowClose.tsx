import {
  For,
  Show,
  createEffect,
  createSignal,
  createUniqueId,
} from "solid-js";
import { strings } from "../strings";

export const closeBehaviors = ["keep", "stop", "ask"] as const;
export type CloseBehavior = (typeof closeBehaviors)[number];
export type CloseChoice = Exclude<CloseBehavior, "ask">;

export type ClosePrompt =
  | { state: "ask"; error?: boolean }
  | { state: "stopping"; count: number }
  | { state: "restoring" }
  | {
      state: "failed";
      failures: readonly { title: string; interrupted: boolean }[];
    };

const text = strings.windowClose;

export function WindowCloseSetting(props: {
  behavior: CloseBehavior;
  disabled?: boolean;
  save: (behavior: CloseBehavior) => Promise<void>;
}) {
  const group = createUniqueId();
  const [pending, setPending] = createSignal(false);
  const [failed, setFailed] = createSignal(false);
  const [draft, setDraft] = createSignal<CloseBehavior | null>(null);

  async function choose(behavior: CloseBehavior) {
    setPending(true);
    setDraft(behavior);
    setFailed(false);
    try {
      await props.save(behavior);
    } catch {
      setFailed(true);
    } finally {
      setDraft(null);
      setPending(false);
    }
  }

  return (
    <fieldset
      class="settings-group window-close-setting"
      disabled={props.disabled || pending()}
    >
      <legend>{text.title}</legend>
      <For each={closeBehaviors}>
        {(behavior) => {
          const hint = createUniqueId();
          return (
            <label class="settings-row">
              <input
                type="radio"
                name={group}
                value={behavior}
                checked={(draft() ?? props.behavior) === behavior}
                aria-describedby={hint}
                onChange={() => void choose(behavior)}
              />
              <span class="settings-row-text">
                <span>{text.choices[behavior]}</span>
                <span id={hint} class="muted">
                  {text.phone[behavior]}
                </span>
              </span>
            </label>
          );
        }}
      </For>
      <Show when={failed()}>
        <p class="settings-row" role="alert">
          {text.saveFailed}
        </p>
      </Show>
    </fieldset>
  );
}

export function WindowCloseDialog(props: {
  prompt: ClosePrompt | null;
  choose: (choice: CloseChoice, remember: boolean) => void;
  closeAnyway: () => void;
  cancel: () => void;
}) {
  const heading = createUniqueId();
  const [remember, setRemember] = createSignal(false);
  let dialog: HTMLDialogElement | undefined;
  createEffect(
    () => props.prompt,
    (prompt) => {
      if (prompt) {
        if (dialog && !dialog.open) {
          setRemember(false);
          dialog.showModal();
        }
      } else if (dialog?.open) dialog.close();
    },
  );

  return (
    <dialog
      ref={(element) => (dialog = element)}
      class="core-dialog"
      aria-labelledby={heading}
      onCancel={(event) => {
        event.preventDefault();
        if (
          props.prompt?.state !== "stopping" &&
          props.prompt?.state !== "restoring"
        )
          props.cancel();
      }}
    >
      <Show when={props.prompt} keyed>
        {(prompt) => (
          <div class="core-form">
            <h2 id={heading}>{text.title}</h2>
            {prompt.state === "stopping" ? (
              <p role="status">{text.stopping(prompt.count)}</p>
            ) : prompt.state === "restoring" ? (
              <p role="status">{text.restoring}</p>
            ) : prompt.state === "failed" ? (
              <>
                <p role="alert">
                  {prompt.failures.length ? text.couldNotStop : text.stopFailed}
                </p>
                <Show when={prompt.failures.length}>
                  <ul>
                    <For each={prompt.failures}>
                      {(failure) => (
                        <li>
                          {failure.title}
                          <Show when={failure.interrupted}>
                            {" · "}
                            {text.interruptSent}
                          </Show>
                        </li>
                      )}
                    </For>
                  </ul>
                </Show>
                <div class="core-form-actions">
                  <button type="button" class="primary" onClick={props.cancel}>
                    {text.leaveWorking}
                  </button>
                  <button type="button" onClick={props.closeAnyway}>
                    {text.closeAnyway}
                  </button>
                </div>
              </>
            ) : (
              <>
                <Show when={prompt.error}>
                  <p role="alert">{text.saveFailed}</p>
                </Show>
                <label class="window-close-remember">
                  <input
                    type="checkbox"
                    checked={remember()}
                    onChange={(event) =>
                      setRemember(event.currentTarget.checked)
                    }
                  />
                  {text.remember}
                </label>
                <div class="core-form-actions">
                  <button
                    type="button"
                    class="primary"
                    onClick={() => props.choose("keep", remember())}
                  >
                    {text.choices.keep}
                  </button>
                  <button
                    type="button"
                    onClick={() => props.choose("stop", remember())}
                  >
                    {text.choices.stop}
                  </button>
                </div>
              </>
            )}
          </div>
        )}
      </Show>
    </dialog>
  );
}
