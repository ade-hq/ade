import {
  For,
  Show,
  createEffect,
  createSignal,
  createUniqueId,
} from "solid-js";
import { strings } from "../strings";
import { settingText } from "./settings-registry";

export const closeBehaviors = ["keep", "stop", "ask"] as const;
export type CloseBehavior = (typeof closeBehaviors)[number];
export type CloseChoice = Exclude<CloseBehavior, "ask"> | "stopWithoutReturn";

export type ClosePrompt =
  | { state: "ask"; error?: boolean }
  | { state: "stopping"; count: number }
  | { state: "restoring" }
  | {
      state: "failed";
      /** The core refused before it stopped anything and says that agents run. */
      agentsRunning?: boolean;
      failures: readonly {
        title: string;
        interrupted: boolean;
        reason: string;
      }[];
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
    <div
      class="settings-group window-close-setting"
      role="group"
      aria-labelledby={group}
    >
      <h4 id={group}>{settingText("close_behavior", "label")}</h4>
      <p class="muted">{settingText("close_behavior", "description")}</p>
      <div class="settings-group" role="radiogroup" aria-labelledby={group}>
        <For each={closeBehaviors}>
          {(behavior) => {
            const label = createUniqueId();
            const hint = createUniqueId();
            return (
              <label class="settings-row">
                <span class="settings-row-text">
                  <span id={label}>{text.choices[behavior]}</span>
                  <span id={hint} class="muted">
                    {text.phone[behavior]}
                  </span>
                </span>
                <input
                  type="radio"
                  name={group}
                  value={behavior}
                  checked={(draft() ?? props.behavior) === behavior}
                  disabled={props.disabled || pending()}
                  aria-labelledby={label}
                  aria-describedby={hint}
                  onChange={() => void choose(behavior)}
                />
              </label>
            );
          }}
        </For>
      </div>
      <Show when={failed()}>
        <p class="settings-row" role="alert">
          {text.saveFailed}
        </p>
      </Show>
    </div>
  );
}

export function WindowCloseDialog(props: {
  prompt: ClosePrompt | null;
  choose: (choice: CloseChoice, remember: boolean) => void;
  closeAnyway: () => void;
  cancel: () => void;
}) {
  const heading = createUniqueId();
  const choiceHints = { keep: createUniqueId(), stop: createUniqueId() };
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
      class="core-dialog window-close-dialog"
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
            <div class="window-close-heading">
              <h2 id={heading} tabindex="-1" autofocus>
                {text.title}
              </h2>
              <Show when={prompt.state === "ask"}>
                <button
                  type="button"
                  class="icon-button"
                  aria-label={text.cancelClose}
                  onClick={props.cancel}
                >
                  <span aria-hidden="true">×</span>
                </button>
              </Show>
            </div>
            {prompt.state === "stopping" ? (
              <p role="status">{text.stopping(prompt.count)}</p>
            ) : prompt.state === "restoring" ? (
              <p role="status">{text.restoring}</p>
            ) : prompt.state === "failed" ? (
              <>
                <p role="alert">
                  {prompt.agentsRunning
                    ? text.agentsRunning
                    : prompt.failures.length
                      ? text.couldNotStop
                      : text.stopFailed}
                </p>
                <Show when={prompt.failures.length}>
                  <ul>
                    <For each={prompt.failures}>
                      {(failure) => (
                        <li>
                          {failure.title}
                          <Show when={failure.reason === "draft_possible"}>
                            {" · "}
                            {text.unsentText}
                          </Show>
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
                    {prompt.agentsRunning ? text.keepOpen : text.leaveWorking}
                  </button>
                  <button type="button" onClick={props.closeAnyway}>
                    {prompt.agentsRunning
                      ? text.closeLeavingAgents
                      : text.closeAnyway}
                  </button>
                </div>
              </>
            ) : (
              <>
                <Show when={prompt.error}>
                  <p role="alert">{text.saveFailed}</p>
                </Show>
                <label class="settings-switch">
                  {text.remember}
                  <input
                    type="checkbox"
                    role="switch"
                    checked={remember()}
                    onChange={(event) =>
                      setRemember(event.currentTarget.checked)
                    }
                  />
                </label>
                <div class="window-close-actions">
                  <For each={["keep", "stop"] as const}>
                    {(choice) => (
                      <div>
                        <button
                          type="button"
                          class={choice === "keep" ? "primary" : undefined}
                          aria-describedby={choiceHints[choice]}
                          onClick={() => props.choose(choice, remember())}
                        >
                          {text.choices[choice]}
                        </button>
                        <p class="muted" id={choiceHints[choice]}>
                          {text.phone[choice]}
                        </p>
                      </div>
                    )}
                  </For>
                  <button
                    type="button"
                    onClick={() => props.choose("stopWithoutReturn", false)}
                  >
                    {text.stopWithoutReturn}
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
