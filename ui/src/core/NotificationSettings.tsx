import { Show, createSignal, createUniqueId, onSettled } from "solid-js";
import type { CoreClient } from "../ipc/client";
import type { Result } from "../ipc/wire";
import { strings } from "../strings";
import { ErrorMessage, useCore } from "./parts";

const text = strings.notifications;
type Status = Result<"notifications.status">;

export function NotificationSettings() {
  const core = useCore();
  return (
    <Show when={core?.terminalClient()} keyed>
      {(client) => (
        <Show when={client.welcome.principal.kind === "owner"}>
          <OwnerNotifications client={client} />
        </Show>
      )}
    </Show>
  );
}

function OwnerNotifications(props: { client: CoreClient }) {
  const heading = createUniqueId();
  const [status, setStatus] = createSignal<Status>();
  const [busy, setBusy] = createSignal(false);
  const [error, setError] = createSignal<{ cause: unknown }>();
  const waiting = () => {
    const pairing = status()?.pairing;
    return pairing?.state === "waiting" ? pairing : undefined;
  };
  const failing = () => {
    const pairing = status()?.pairing;
    return pairing?.state === "failed" ? pairing : undefined;
  };

  async function act(get: () => Promise<Status>) {
    if (busy()) return;
    setBusy(true);
    setError(undefined);
    try {
      setStatus(await get());
    } catch (cause) {
      setError({ cause });
    } finally {
      setBusy(false);
    }
  }

  function refresh() {
    void act(() => props.client.request("notifications.status", {}));
  }

  onSettled(() => {
    refresh();
    const timer = setInterval(() => {
      const state = status()?.pairing.state;
      if (state === "waiting" || state === "connecting") refresh();
    }, 2000);
    return () => clearInterval(timer);
  });

  function configure(channel: "desktop" | "telegram", input: HTMLInputElement) {
    const current = status();
    if (!current) return;
    const next = input.checked;
    input.checked = current.channels[channel];
    void act(() =>
      props.client.request("notifications.configure", {
        ...current.channels,
        [channel]: next,
      }),
    );
  }

  return (
    <section class="notification-settings" aria-labelledby={heading}>
      <h3 id={heading} class="lan-title">
        {text.title}
      </h3>
      <label class="lan-switch">
        <span>{text.desktop}</span>
        <input
          type="checkbox"
          role="switch"
          checked={status()?.channels.desktop ?? false}
          disabled={busy() || !status()}
          onChange={(event) => configure("desktop", event.currentTarget)}
        />
      </label>
      <label class="lan-switch">
        <span>{text.telegram}</span>
        <input
          type="checkbox"
          role="switch"
          checked={status()?.channels.telegram ?? false}
          disabled={busy() || !status()}
          onChange={(event) => configure("telegram", event.currentTarget)}
        />
      </label>

      <Show when={status()?.channels.telegram}>
        <div class="lan-state">
          <Show
            when={status()?.telegram_connected}
            fallback={
              <Show
                when={!waiting() && status()?.pairing.state !== "connecting"}
              >
                <button
                  type="button"
                  disabled={busy()}
                  onClick={() =>
                    void act(() =>
                      props.client.request(
                        "notifications.connect_telegram",
                        {},
                      ),
                    )
                  }
                >
                  {text.connect}
                </button>
              </Show>
            }
          >
            <p role="status">
              {text.connected}
              <Show when={status()?.telegram_chat_label}>
                {(label) => (
                  <>
                    {" "}
                    (<bdi>{label()}</bdi>)
                  </>
                )}
              </Show>
            </p>
            <button
              type="button"
              disabled={busy()}
              onClick={() =>
                void act(() =>
                  props.client.request("notifications.disconnect_telegram", {}),
                )
              }
            >
              {text.disconnect}
            </button>
          </Show>
          <Show when={status()?.pairing.state === "connecting"}>
            <p role="status">{text.connecting}</p>
          </Show>
          <Show when={waiting()}>
            {(pairing) => (
              <p>
                <a
                  href={pairing().link}
                  target="_blank"
                  rel="noopener noreferrer"
                >
                  {text.openTelegram}
                </a>{" "}
                {text.start}
              </p>
            )}
          </Show>
          <Show when={failing()}>
            {(failure) => <p role="status">{text.failure[failure().reason]}</p>}
          </Show>
        </div>
      </Show>
      <Show when={error()}>
        {(problem) => <ErrorMessage error={problem().cause} />}
      </Show>
    </section>
  );
}
