// What a browser without a device token sees on the core's LAN listener
// (core-ipc.md 4.7): enter the one-time code from the desktop window and a
// name for this device; the token it gets opens the projects.
import { Show, createSignal, createUniqueId } from "solid-js";
import { guessDeviceName, pair, saveDeviceToken } from "../data/lan";
import { CoreError } from "../ipc/client";
import { strings } from "../strings";
import "../core/core.css";
import "../shell/shell.css";
import "./lan.css";

const text = strings.lan.pairing;

function problem(error: unknown): string {
  if (error instanceof CoreError && error.code === "pairing_code_invalid") {
    const details: Record<string, unknown> = error.payload.details;
    if (details.reason === "expired") return text.expired;
    if (details.reason === "wrong")
      return text.wrong(
        typeof details.attempts_left === "number" ? details.attempts_left : 0,
      );
    return text.none;
  }
  return text.unreachable;
}

export function PairingPage(props: { revoked: boolean }) {
  document.documentElement.lang = strings.locale.split("-")[0] ?? "ru";
  document.title = strings.documentTitle(text.title);
  const [code, setCode] = createSignal("");
  const [name, setName] = createSignal(
    guessDeviceName(navigator.userAgent, text.names),
  );
  const [busy, setBusy] = createSignal(false);
  const [failure, setFailure] = createSignal<string | null>(null);
  const titleId = createUniqueId();
  const codeId = createUniqueId();
  const nameId = createUniqueId();
  const digits = () => code().replace(/\D/g, "");
  const ready = () =>
    digits().length === 6 && name().trim().length > 0 && !busy();

  async function submit(event: SubmitEvent) {
    event.preventDefault();
    if (!ready()) return;
    setBusy(true);
    setFailure(null);
    try {
      saveDeviceToken(await pair(digits(), name().trim().slice(0, 64)));
      location.replace(new URL("/", location.href));
    } catch (error) {
      setFailure(problem(error));
      setBusy(false);
    }
  }

  return (
    <main class="pairing" aria-labelledby={titleId}>
      <div class="pairing-card">
        <p class="pairing-brand" translate="no">
          {strings.appName}
        </p>
        <h1 id={titleId}>{text.title}</h1>
        <p>{text.lead}</p>
        <Show when={props.revoked}>
          <p class="pairing-revoked" role="alert" data-lan="revoked">
            {text.revoked}
          </p>
        </Show>
        <p class="muted">{text.steps}</p>
        <form class="pairing-form core-form" onSubmit={submit}>
          <label for={codeId}>{text.code}</label>
          <input
            id={codeId}
            class="pairing-code"
            inputmode="numeric"
            autocomplete="one-time-code"
            maxlength={7}
            value={code()}
            onInput={(event) => setCode(event.currentTarget.value)}
          />
          <label for={nameId}>{text.name}</label>
          <input
            id={nameId}
            maxlength={64}
            autocomplete="off"
            value={name()}
            onInput={(event) => setName(event.currentTarget.value)}
          />
          <Show when={failure()}>
            {(message) => (
              <p class="pairing-failure" role="alert">
                {message()}
              </p>
            )}
          </Show>
          <div class="core-form-actions">
            <button type="submit" class="primary" disabled={!ready()}>
              {busy() ? text.submitting : text.submit}
            </button>
          </div>
        </form>
        <p class="muted pairing-note">{text.plainHttp}</p>
      </div>
    </main>
  );
}

/**
 * A page the LAN listener served whose token the core could not be asked
 * about: the computer may be asleep or the listener off. Nothing else shows
 * until a reload reaches the core.
 */
export function LanUnreachable() {
  document.documentElement.lang = strings.locale.split("-")[0] ?? "ru";
  document.title = strings.documentTitle(text.title);
  const titleId = createUniqueId();
  return (
    <main class="pairing" aria-labelledby={titleId}>
      <div class="pairing-card">
        <p class="pairing-brand" translate="no">
          {strings.appName}
        </p>
        <h1 id={titleId}>{text.title}</h1>
        <p class="pairing-failure" role="alert" data-lan="unreachable">
          {text.unreachable}
        </p>
        <div class="core-form-actions">
          <button
            type="button"
            class="primary"
            onClick={() => location.reload()}
          >
            {text.tryAgain}
          </button>
        </div>
      </div>
    </main>
  );
}
