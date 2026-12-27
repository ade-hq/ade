import { Show, createSignal, createUniqueId, onSettled } from "solid-js";
import { SettingsSwitch } from "../components/SettingsSwitch";
import type { CoreClient } from "../ipc/client";
import type { Result } from "../ipc/wire";
import { strings } from "../strings";
import { pollRead } from "../usage/refresh";
import { settingText } from "./settings-registry";
import { ErrorMessage, createAnswerView, useCore } from "./parts";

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
  const answer = createAnswerView(error, busy, { marked: true });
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
    return pollRead(2000, (signal) => {
      if (!busy()) {
        return props.client
          .request("notifications.status", {}, undefined, {
            background: true,
            signal,
          })
          .then(
            (next) => {
              if (!signal.aborted && !busy()) setStatus(next);
            },
            () => undefined,
          );
      }
    });
  });

  function configure(channel: "desktop" | "telegram", enabled: boolean) {
    const current = status();
    if (!current) return;
    answer.pressed(channel);
    void act(() =>
      props.client.request("notifications.configure", {
        ...current.channels,
        [channel]: enabled,
      }),
    );
  }

  const refusal = (control?: string) => (
    <Show when={answer.at(control) && error()}>
      {(problem) => (
        <ErrorMessage error={problem().cause} place={answer.place} />
      )}
    </Show>
  );

  return (
    <section class="notification-settings" aria-labelledby={heading}>
      <h3 id={heading} class="lan-title">
        {text.title}
      </h3>
      <SettingsSwitch
        label={settingText("desktop_notifications", "label")}
        hint={settingText("desktop_notifications", "description")}
        checked={status()?.channels.desktop ?? false}
        disabled={busy() || !status()}
        onChange={(enabled) => configure("desktop", enabled)}
      />
      {refusal("desktop")}
      <SettingsSwitch
        label={settingText("telegram_notifications", "label")}
        hint={settingText("telegram_notifications", "description")}
        checked={status()?.channels.telegram ?? false}
        disabled={busy() || !status()}
        onChange={(enabled) => configure("telegram", enabled)}
      />
      {refusal("telegram")}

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
                  onClick={() => {
                    answer.pressed();
                    void act(() =>
                      props.client.request(
                        "notifications.connect_telegram",
                        {},
                      ),
                    );
                  }}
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
              onClick={() => {
                answer.pressed();
                void act(() =>
                  props.client.request("notifications.disconnect_telegram", {}),
                );
              }}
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
      {refusal()}
    </section>
  );
}
