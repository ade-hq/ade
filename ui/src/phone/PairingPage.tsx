import { Show, createSignal, createUniqueId } from "solid-js";
import { strings } from "../strings";
import { Scanner } from "./scanner";
import "../core/core.css";
import "../shell/shell.css";
import "../lan/lan.css";
import "./phone.css";

export type PhonePhase =
  "prompt" | "connecting" | "offline" | "mismatch" | "insecure";

export function PhonePairingPage(props: {
  phase: PhonePhase;
  error: string | null;
  knownCore: boolean;
  link(value: string): void;
  pairCode(value: string): void;
  retry(): void;
}) {
  const text = () => strings.phonePairing;
  const [link, setLink] = createSignal("");
  const [code, setCode] = createSignal("");
  const [scanning, setScanning] = createSignal(false);
  const [cameraFailed, setCameraFailed] = createSignal(false);
  const titleId = createUniqueId();
  const linkId = createUniqueId();
  const codeId = createUniqueId();

  function useLink(value: string) {
    setLink("");
    setScanning(false);
    props.link(value);
  }

  return (
    <main class="pairing phone-pairing" aria-labelledby={titleId}>
      <div class="pairing-card">
        <p class="pairing-brand" translate="no">
          {strings.appName}
        </p>
        <h1 id={titleId}>{text().title}</h1>
        <Show when={props.phase === "prompt"}>
          <p>{text().lead}</p>
          <div class="core-form-actions">
            <button
              type="button"
              class="primary"
              onClick={() => {
                setCameraFailed(false);
                setScanning(!scanning());
              }}
            >
              {scanning() ? text().cancelScan : text().scan}
            </button>
          </div>
          <Show when={scanning()}>
            <Scanner
              label={text().camera}
              found={useLink}
              failed={() => {
                setScanning(false);
                setCameraFailed(true);
              }}
            />
          </Show>
          <Show when={cameraFailed()}>
            <p class="pairing-failure" role="alert">
              {text().cameraFailed}
            </p>
          </Show>
          <form
            class="pairing-form core-form"
            onSubmit={(event) => {
              event.preventDefault();
              if (link().trim()) useLink(link().trim());
            }}
          >
            <label for={linkId}>{text().link}</label>
            <input
              id={linkId}
              type="url"
              spellcheck={false}
              autocapitalize="none"
              autocomplete="off"
              value={link()}
              onInput={(event) => setLink(event.currentTarget.value)}
            />
            <div class="core-form-actions">
              <button type="submit" disabled={!link().trim()}>
                {text().openLink}
              </button>
            </div>
          </form>
          <Show when={props.knownCore}>
            <form
              class="pairing-form core-form"
              onSubmit={(event) => {
                event.preventDefault();
                if (code().length === 6) {
                  props.pairCode(code());
                  setCode("");
                }
              }}
            >
              <label for={codeId}>{strings.lan.pairing.code}</label>
              <input
                id={codeId}
                class="pairing-code"
                inputmode="numeric"
                autocomplete="one-time-code"
                maxlength={7}
                value={code()}
                onInput={(event) =>
                  setCode(
                    event.currentTarget.value.replace(/\D/g, "").slice(0, 6),
                  )
                }
              />
              <div class="core-form-actions">
                <button type="submit" disabled={code().length !== 6}>
                  {strings.lan.pairing.submit}
                </button>
              </div>
            </form>
          </Show>
        </Show>
        <Show when={props.error}>
          {(issue) => (
            <p class="pairing-failure" role="alert">
              {issue()}
            </p>
          )}
        </Show>
        <Show when={props.phase === "connecting"}>
          <p role="status">{text().connecting}</p>
        </Show>
        <Show when={props.phase === "offline" || props.phase === "mismatch"}>
          <div class="core-form-actions">
            <button type="button" class="primary" onClick={props.retry}>
              {strings.lan.pairing.tryAgain}
            </button>
          </div>
        </Show>
      </div>
    </main>
  );
}
