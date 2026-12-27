import { Show, createSignal } from "solid-js";
import type { CoreClient } from "../ipc/client";
import type { Common_Terminal } from "../ipc/wire.generated";
import { strings } from "../strings";
import { heldLine } from "./letters-held";
import { RoleAction } from "./RoleTabHeader";

const text = strings.terminal.role.lettersHeld;

/** Why the letters of this tab wait, with the two ways out of it. */
export function LettersHeldLine(props: {
  terminal: Common_Terminal;
  client: CoreClient | null | undefined;
  busy: string | undefined;
  stop: { label: string; reason: string | undefined; run: () => void };
}) {
  const held = () => props.terminal.letters_held;
  /** The `id` of the one that was pressed. The core takes the line away. */
  const [pressed, setPressed] = createSignal<string>();
  const [failed, setFailed] = createSignal<string>();

  async function goOn() {
    const { client, terminal } = props;
    const id = terminal.letters_held?.id;
    if (!client || !id || pressed() === id) return;
    setPressed(id);
    setFailed(undefined);
    try {
      await client.request("agent.go_on", { terminal_id: terminal.id, id });
    } catch {
      // Where something else pays by now, its own line is here with another id.
      setPressed(undefined);
      setFailed(id);
    }
  }

  return (
    <Show when={held()}>
      {(now) => (
        <div class="role-tab-limit" data-letters-held={now().id}>
          <p role="status">
            {heldLine(now(), props.terminal.agent?.client)}
            <Show when={failed() === now().id}> {text.failed}</Show>
          </p>
          <Show when={props.client?.welcome.features.includes("letters_held")}>
            <RoleAction
              label={text.goOn}
              reason={pressed() === now().id ? text.going : props.busy}
              run={() => void goOn()}
              compact
            />
          </Show>
          <RoleAction
            label={props.stop.label}
            reason={props.stop.reason}
            run={props.stop.run}
            compact
          />
        </div>
      )}
    </Show>
  );
}
