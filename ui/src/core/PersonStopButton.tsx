import { Show, createSignal } from "solid-js";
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
  async function press() {
    if (busy()) return;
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
      <button
        type="button"
        class="ov-button"
        disabled={busy()}
        onClick={() => void press()}
      >
        {props.action === "stop_all" ? text.stopAll : text.startAll}
      </button>
      <Show when={failed()}>
        <span role="alert">{text.failed}</span>
      </Show>
    </>
  );
}
