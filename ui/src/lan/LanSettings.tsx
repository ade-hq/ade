// «Настройки» → «Доступ из браузера в домашней сети» (core-ipc.md 4.7): the
// switch, the port, the addresses to open, the one-time code and the paired
// devices. Only the owner at the machine manages it; a paired browser reads
// where that happens.
import {
  For,
  Show,
  createSignal,
  createUniqueId,
  onSettled,
  type Accessor,
} from "solid-js";
import { ErrorMessage, createAnswerView, useCore } from "../core/parts";
import type { CoreClient } from "../ipc/client";
import type { Lan_Device, Lan_status_result } from "../ipc/wire.generated";
import { strings } from "../strings";
import { pollRead } from "../usage/refresh";
import { settingText } from "../core/settings-registry";
import { RemotePairing } from "./RemotePairing";
import "./lan.css";

const text = strings.lan;
/** The settings screen asks the core again this often while it is open. */
const POLL_MS = 2_000;
const MIN_PORT = 1024;
const MAX_PORT = 65_535;

export function LanSettings() {
  const core = useCore();
  if (!core) return null;
  return (
    <Show when={core.terminalClient()}>
      {(client) => (
        <Show
          when={client().welcome.principal.kind === "owner"}
          fallback={
            <section
              class="lan"
              aria-label={settingText("lan_enabled", "label")}
            >
              <p class="lan-title">{settingText("lan_enabled", "label")}</p>
              <p class="muted">{text.elsewhere}</p>
            </section>
          }
        >
          <OwnerLan client={client} />
        </Show>
      )}
    </Show>
  );
}

/** "482913" as «482 913», easier to read aloud and to type. */
function grouped(code: string): string {
  return `${code.slice(0, 3)} ${code.slice(3)}`;
}

function OwnerLan(props: { client: Accessor<CoreClient> }) {
  const [status, setStatus] = createSignal<Lan_status_result | null>(null);
  const [devices, setDevices] = createSignal<readonly Lan_Device[]>([]);
  const [error, setError] = createSignal<{ cause: unknown } | null>(null);
  const [pollError, setPollError] = createSignal<{ cause: unknown } | null>(
    null,
  );
  const [busy, setBusy] = createSignal(false);
  const answer = createAnswerView(error, busy);
  const [draft, setDraft] = createSignal<string | null>(null);
  const [confirmation, setConfirmation] = createSignal<number>();
  const titleId = createUniqueId();
  const switchId = createUniqueId();
  const portId = createUniqueId();
  const portHintId = createUniqueId();

  async function refresh(background = false, signal?: AbortSignal) {
    try {
      const client = props.client();
      const [status, devices] = await Promise.allSettled([
        client.request("lan.status", {}, undefined, {
          background,
          read: true,
          signal,
        }),
        client.request("device.list", {}, undefined, {
          background,
          read: true,
          signal,
        }),
      ]);
      if (signal?.aborted) return;
      if (status.status === "rejected") throw status.reason;
      if (devices.status === "rejected") throw devices.reason;
      setStatus(status.value);
      setDevices(devices.value.devices);
      setPollError(null);
    } catch (cause) {
      if (!signal?.aborted) setPollError({ cause });
    }
  }

  onSettled(() =>
    pollRead(POLL_MS, (signal, first) => refresh(!first, signal), true),
  );

  async function act(
    control: string,
    work: (client: CoreClient) => Promise<unknown>,
  ) {
    answer.pressed(control);
    setBusy(true);
    setError(null);
    try {
      await work(props.client());
      await refresh();
    } catch (cause) {
      setError({ cause });
    } finally {
      setBusy(false);
    }
  }

  const port = () => status()?.port ?? null;
  const draftPort = () => {
    const value = draft();
    if (value === null || !/^\d{4,5}$/.test(value.trim())) return null;
    const number = Number(value);
    return number >= MIN_PORT && number <= MAX_PORT && number !== port()
      ? number
      : null;
  };
  async function configure(control: string, enabled: boolean, value: number) {
    await act(control, (client) =>
      client.request("lan.configure", { enabled, port: value }),
    );
    if (status()?.port === value && Number(draft()?.trim()) === value)
      setDraft(null);
  }

  const refusal = (control: string) => (
    <Show when={answer.at(control) && error()}>
      {(failed) => <ErrorMessage error={failed().cause} place={answer.place} />}
    </Show>
  );

  return (
    <section class="lan" aria-labelledby={titleId}>
      <label class="lan-switch" for={switchId}>
        <span id={titleId} class="lan-title">
          {settingText("lan_enabled", "label")}
        </span>
        <input
          id={switchId}
          type="checkbox"
          role="switch"
          checked={status()?.enabled ?? false}
          disabled={busy() || confirmation() !== undefined || status() === null}
          onChange={(event) => {
            const current = status();
            if (!current) return;
            const enabled = event.currentTarget.checked;
            event.currentTarget.checked = current.enabled;
            if (enabled) setConfirmation(current.port);
            else void configure("switch", false, current.port);
          }}
        />
      </label>
      {refusal("switch")}
      <p class="muted">{settingText("lan_enabled", "description")}</p>
      <p class="lan-warning">{text.plainHttp}</p>

      <div class="lan-port core-form">
        <label for={portId}>{settingText("lan_port", "label")}</label>
        <div class="lan-port-row">
          <input
            id={portId}
            type="text"
            inputmode="numeric"
            autocomplete="off"
            maxlength={5}
            aria-describedby={portHintId}
            value={draft() ?? String(port() ?? "")}
            onInput={(event) => setDraft(event.currentTarget.value)}
          />
          <button
            type="button"
            disabled={
              busy() || confirmation() !== undefined || draftPort() === null
            }
            onClick={() => {
              const value = draftPort();
              const current = status();
              if (value === null || !current) return;
              if (current.enabled) setConfirmation(value);
              else void configure("port", false, value);
            }}
          >
            {text.savePort}
          </button>
        </div>
        <p id={portHintId} class="muted">
          {settingText("lan_port", "description")}
        </p>
      </div>

      <Show when={confirmation()}>
        {(pending) => (
          <div
            class="core-confirm"
            role="group"
            aria-label={text.confirmChange}
          >
            <p>{text.confirmEffect(pending())}</p>
            <button
              type="button"
              class="primary"
              onClick={() => {
                const port = pending();
                setConfirmation(undefined);
                void configure("port", true, port);
              }}
            >
              {text.confirmChange}
            </button>
            <button
              type="button"
              class="quiet"
              onClick={() => setConfirmation(undefined)}
            >
              {strings.shell.settings.cancel}
            </button>
          </div>
        )}
      </Show>

      {refusal("port")}
      <Show when={status()}>
        {(current) => (
          <div class="lan-state" role="status" data-lan={current().state}>
            <Show when={current().state === "off"}>
              <p>{text.off}</p>
            </Show>
            <Show when={current().state === "listening"}>
              <p>{text.open}</p>
              <ul class="lan-urls">
                <For each={current().urls}>
                  {(url) => (
                    <li class="lan-url" translate="no">
                      {url}
                    </li>
                  )}
                </For>
              </ul>
            </Show>
            <Show when={current().failure}>
              {(failure) => (
                <>
                  <p class="lan-failure">
                    {text.failure(failure(), current().port)}
                  </p>
                  <p class="muted">{text.retry}</p>
                </>
              )}
            </Show>
          </div>
        )}
      </Show>

      <Show when={status()?.state === "listening"}>
        <div class="lan-code">
          <Show when={status()?.pairing}>
            {(pairing) => (
              <div class="lan-code-shown">
                <p class="lan-code-label">{text.codeLabel}</p>
                <p class="lan-code-value" translate="no" data-lan-code>
                  {grouped(pairing().code)}
                </p>
                <p class="muted">
                  {text.codeHint(
                    text.clock(pairing().expires_at),
                    pairing().attempts_left,
                  )}
                </p>
              </div>
            )}
          </Show>
          <button
            type="button"
            class="primary"
            disabled={busy()}
            onClick={() =>
              void act("code", (client) =>
                client.request("lan.pairing_code", {}),
              )
            }
          >
            {status()?.pairing ? text.newCode : text.showCode}
          </button>
        </div>
      </Show>

      {refusal("code")}
      <Show when={!error() && pollError()}>
        {(failed) => <ErrorMessage error={failed().cause} />}
      </Show>

      <RemotePairing client={props.client} />

      <div class="lan-devices">
        <p class="lan-title">{text.devices}</p>
        <Show
          when={devices().length > 0}
          fallback={<p class="muted">{text.noDevices}</p>}
        >
          <ul>
            <For each={devices()}>
              {(device) => (
                <li class="lan-device" data-device={device.id}>
                  <div class="lan-device-text">
                    <span class="lan-device-name">{device.name}</span>
                    <span class="muted">
                      {strings.remote.access[device.access]}
                      {" · "}
                      {device.connected
                        ? text.online
                        : device.last_seen_at
                          ? text.lastSeen(text.when(device.last_seen_at))
                          : text.neverSeen}
                      {" · "}
                      {text.pairedAt(text.when(device.paired_at))}
                    </span>
                  </div>
                  <button
                    type="button"
                    aria-label={text.revokeLabel(device.name)}
                    disabled={busy()}
                    onClick={() =>
                      void act(device.id, (client) =>
                        client.request("device.revoke", {
                          device_id: device.id,
                        }),
                      )
                    }
                  >
                    {text.revoke}
                  </button>
                  {refusal(device.id)}
                </li>
              )}
            </For>
          </ul>
        </Show>
      </div>
    </section>
  );
}
