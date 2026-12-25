import {
  For,
  Show,
  createEffect,
  createSignal,
  createUniqueId,
} from "solid-js";
import type { CoreClient } from "../ipc/client";
import type { Result } from "../ipc/wire";
import { strings } from "../strings";
import { copyText } from "../terminal/clipboard";

const text = strings.terminal.dialogue.composer;
type Waiting = NonNullable<Result<"dialogue.turn">["waiting"]>;

/** A terminal and a read-only Dialogue have no composer to put a message into. */
export function PreviousMessages(props: {
  client: () => CoreClient | undefined;
  terminalId: string;
  generation: number;
}) {
  const [messages, setMessages] = createSignal<Waiting>([]);
  const [removing, setRemoving] = createSignal<string>();
  const [notice, setNotice] = createSignal<string>();
  const [busy, setBusy] = createSignal(false);
  const prefix = createUniqueId();

  async function read(remove?: string) {
    const client = props.client();
    if (!client) return;
    const generation = props.generation;
    setBusy(true);
    try {
      const result = await client.request("dialogue.turn", {
        terminal_id: props.terminalId,
        expect_generation: generation,
        action: remove
          ? { kind: "forget_waiting", id: remove }
          : { kind: "status" },
      });
      if (props.generation === generation && client === props.client()) {
        setMessages(result.waiting?.filter((item) => item.previous) ?? []);
        setRemoving(undefined);
        setNotice(undefined);
      }
    } catch {
      if (remove && props.generation === generation)
        setNotice(text.actionFailed);
    } finally {
      if (props.generation === generation) setBusy(false);
    }
  }

  createEffect(
    () => [props.client(), props.generation] as const,
    () => {
      setMessages([]);
      setRemoving(undefined);
      setNotice(undefined);
      void read();
    },
  );

  async function copy(message: Waiting[number]) {
    let body = message.full_text ?? message.text;
    if (message.cut && !message.full_text) {
      const client = props.client();
      if (!client) return;
      try {
        const result = await client.request("dialogue.turn", {
          terminal_id: props.terminalId,
          expect_generation: props.generation,
          action: { kind: "status", id: message.id },
        });
        const full = result.waiting?.find(
          (item) => item.id === message.id,
        )?.full_text;
        if (!full) {
          setNotice(text.changed);
          return;
        }
        body = full;
      } catch {
        setNotice(text.actionFailed);
        return;
      }
    }
    const copied = await copyText(body);
    setNotice(copied ? strings.terminal.programCopy.copied : text.copyFailed);
  }

  return (
    <Show when={messages().length}>
      <details class="previous-messages">
        <summary>{text.previousCount(messages().length)}</summary>
        <ul class="managed-waiting">
          <For each={messages()} keyed={(item) => item.id}>
            {(item) => {
              let remove: HTMLButtonElement | undefined;
              let cancel: HTMLButtonElement | undefined;

              function ask() {
                setRemoving(item().id);
                queueMicrotask(() => {
                  if (!cancel?.isConnected) return;
                  cancel.parentElement?.scrollIntoView({ block: "nearest" });
                  cancel.focus({ preventScroll: true });
                });
              }

              function keep() {
                setRemoving(undefined);
                queueMicrotask(() => {
                  if (remove?.isConnected) remove.focus();
                });
              }

              return (
                <li>
                  <span id={`${prefix}-${item().id}`}>
                    {item().full_text ?? item().text}
                    {item().cut && !item().full_text ? "…" : ""}
                  </span>
                  <Show
                    when={removing() === item().id}
                    fallback={
                      <>
                        <button
                          type="button"
                          class="quiet"
                          aria-describedby={`${prefix}-${item().id}`}
                          onClick={() => void copy(item())}
                        >
                          {text.copyWaiting}
                        </button>
                        <button
                          ref={(button) => {
                            remove = button;
                          }}
                          type="button"
                          class="quiet"
                          aria-describedby={`${prefix}-${item().id}`}
                          disabled={busy()}
                          onClick={ask}
                        >
                          {text.removeWaiting}
                        </button>
                      </>
                    }
                  >
                    <div class="managed-actions">
                      <span>{text.confirmRemove}</span>
                      <button
                        ref={(button) => {
                          cancel = button;
                        }}
                        type="button"
                        class="quiet"
                        disabled={busy()}
                        onClick={keep}
                      >
                        {text.cancel}
                      </button>
                      <button
                        type="button"
                        class="quiet"
                        disabled={busy()}
                        onClick={() => void read(item().id)}
                      >
                        {text.confirm}
                      </button>
                    </div>
                  </Show>
                </li>
              );
            }}
          </For>
        </ul>
        <Show when={notice()}>
          <p role="status">{notice()}</p>
        </Show>
      </details>
    </Show>
  );
}
