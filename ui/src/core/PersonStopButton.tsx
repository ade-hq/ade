import { Show, createSignal, onSettled } from "solid-js";
import { focusQuietly } from "../actions/arrival";
import { requireFreshEnter } from "../shell/press";
import type { CoreActions } from "../data/projects-source";
import { strings } from "../strings";

export function PersonStopButton(props: {
  run: NonNullable<CoreActions["projectAgents"]>;
  projectId: string;
  action: "stop_all" | "start_all";
}) {
  const [busy, setBusy] = createSignal(false);
  const [failed, setFailed] = createSignal(false);
  const text = strings.personStop;
  const [asked, setAsked] = createSignal<string>();
  let cancel: HTMLButtonElement | undefined;
  let trigger: HTMLButtonElement | undefined;
  function dismiss() {
    setAsked(undefined);
    onSettled(() => focusQuietly(trigger));
  }
  function begin() {
    if (props.action === "start_all") return void press();
    setFailed(false);
    setAsked(props.projectId);
    onSettled(() => focusQuietly(cancel));
  }
  async function press() {
    if (busy()) return;
    if (props.action === "stop_all" && asked() !== props.projectId) return;
    setAsked(undefined);
    setBusy(true);
    setFailed(false);
    try {
      const result = await props.run(props.projectId, props.action);
      setFailed(result.failures.length > 0);
    } catch {
      setFailed(true);
    } finally {
      setBusy(false);
    }
  }
  return (
    <>
      <Show
        when={asked() === props.projectId}
        fallback={
          <button
            ref={(el) => (trigger = el)}
            type="button"
            class="ov-button"
            disabled={busy()}
            onClick={begin}
          >
            {props.action === "stop_all" ? text.stopAll : text.startAll}
          </button>
        }
      >
        <div
          class="core-confirm"
          role="group"
          aria-label={text.stopAll}
          ref={requireFreshEnter}
          onKeyDown={(event) => {
            if (event.key === "Escape") {
              event.stopPropagation();
              dismiss();
            }
          }}
        >
          <p>{text.question}</p>
          <button type="button" class="danger" onClick={() => void press()}>
            {text.yes}
          </button>
          <button
            ref={(el) => (cancel = el)}
            type="button"
            class="quiet"
            onClick={dismiss}
          >
            {strings.terminal.role.cancel}
          </button>
        </div>
      </Show>
      <Show when={failed()}>
        <span role="alert">{text.failed}</span>
      </Show>
    </>
  );
}
