import { For, Show, createSignal, createUniqueId } from "solid-js";
import { CoreError, type CoreClient } from "../ipc/client";
import type { Result } from "../ipc/wire";
import { createChangeEffect } from "../on-change";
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

  function show(result: Result<"dialogue.turn">, message?: string) {
    setMessages(result.waiting?.filter((item) => item.previous) ?? []);
    setRemoving(undefined);
    setNotice(message);
  }

  async function read(remove?: string) {
    const client = props.client();
    if (!client) return;
    const generation = props.generation;
    const current = () =>
      props.generation === generation && client === props.client();
    const tab = {
      terminal_id: props.terminalId,
      expect_generation: generation,
    };
    let changed = false;
    setBusy(true);
    try {
      const result = await client
        .request("dialogue.turn", {
          ...tab,
          action: remove
            ? { kind: "forget_waiting", id: remove }
            : { kind: "status" },
        })
        .catch((cause: unknown) => {
          if (
            !remove ||
            !current() ||
            !(cause instanceof CoreError) ||
            cause.payload.details.reason !== "turn_changed"
          )
            throw cause;
          changed = true;
          setMessages((items) => items.filter((item) => item.id !== remove));
          setRemoving(undefined);
          setNotice(text.changed);
          return client.request("dialogue.turn", {
            ...tab,
            action: { kind: "status" },
          });
        });
      if (current()) show(result, changed ? text.changed : undefined);
    } catch {
      if (remove && current() && !changed) setNotice(text.actionFailed);
    } finally {
      if (current()) setBusy(false);
    }
  }

  createChangeEffect(
    () => [props.client(), props.generation],
    () => {
      setMessages([]);
      setRemoving(undefined);
      setNotice(undefined);
      void read();
    },
  );

  async function copy(message: Waiting[number]) {
    const client = props.client();
    const generation = props.generation;
    const current = () =>
      props.generation === generation && client === props.client();
    let body = message.full_text ?? message.text;
    if (message.cut && !message.full_text) {
      if (!client) return;
      try {
        const result = await client.request("dialogue.turn", {
          terminal_id: props.terminalId,
          expect_generation: generation,
          action: { kind: "status", id: message.id },
        });
        if (!current()) return;
        const full = result.waiting?.find(
          (item) => item.id === message.id,
        )?.full_text;
        if (!full) {
          show(result, text.changed);
          return;
        }
        body = full;
      } catch {
        if (current()) setNotice(text.actionFailed);
        return;
      }
    }
    const copied = await copyText(body);
    if (current())
      setNotice(copied ? strings.terminal.programCopy.copied : text.copyFailed);
  }

  const status = () => (
    <Show when={notice()}>
      <p class="previous-notice" role="status">
        {notice()}
      </p>
    </Show>
  );

  return (
    <Show when={messages().length} fallback={status()}>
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
        {status()}
      </details>
    </Show>
  );
}
