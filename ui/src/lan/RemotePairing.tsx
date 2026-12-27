// «Настройки» → «Доступ с телефона через интернет» (core-ipc.md 4.8): the QR
// code of the pairing link, the link itself to send to the phone, and the
// typed code. The core starts its relay connection only on the first offer,
// so the panel shows the state and asks for nothing until the owner does.
// A paired phone appears in the device list of the LAN block, which lists
// both kinds.
import { Show, createSignal, createUniqueId, onSettled } from "solid-js";
import type { Accessor } from "solid-js";
import { ErrorMessage, createAnswerView } from "../core/parts";
import type { CoreClient } from "../ipc/client";
import type { Remote_status_result } from "../ipc/wire.generated";
import { strings } from "../strings";
import { pollRead } from "../usage/refresh";
import { settingText } from "../core/settings-registry";
import "./remote-pairing.css";

const text = strings.remote;
/** The settings screen asks the core again this often while it is open. */
const POLL_MS = 2_000;
/** QR readers need four light modules around the code (ISO/IEC 18004). */
const QUIET = 4;

/** One path of the dark modules, a run of them per rectangle. */
function qrPath(rows: readonly string[]): string {
  let path = "";
  rows.forEach((row, y) => {
    let x = 0;
    while (x < row.length) {
      if (row[x] !== "1") {
        x += 1;
        continue;
      }
      let end = x;
      while (end < row.length && row[end] === "1") end += 1;
      path += `M${x + QUIET} ${y + QUIET}h${end - x}v1h${x - end}z`;
      x = end;
    }
  });
  return path;
}

/** "482913" as «482 913», easier to read aloud and to type. */
function grouped(code: string): string {
  return `${code.slice(0, 3)} ${code.slice(3)}`;
}

export function RemotePairing(props: { client: Accessor<CoreClient> }) {
  const [status, setStatus] = createSignal<Remote_status_result | null>(null);
  const [error, setError] = createSignal<{ cause: unknown } | null>(null);
  const [pollError, setPollError] = createSignal<{ cause: unknown } | null>(
    null,
  );
  const [busy, setBusy] = createSignal(false);
  const answer = createAnswerView(error, busy);
  const [copied, setCopied] = createSignal(false);
  const titleId = createUniqueId();
  const linkId = createUniqueId();
  let linkInput: HTMLInputElement | undefined;

  async function refresh(background = false, signal?: AbortSignal) {
    try {
      const status = await props
        .client()
        .request("remote.status", {}, undefined, {
          background,
          read: true,
          signal,
        });
      if (signal?.aborted) return;
      setStatus(status);
      setPollError(null);
    } catch (cause) {
      if (!signal?.aborted) setPollError({ cause });
    }
  }

  onSettled(() =>
    pollRead(POLL_MS, (signal, first) => refresh(!first, signal), true),
  );

  async function offer() {
    setBusy(true);
    setError(null);
    setCopied(false);
    try {
      await props.client().request("remote.pairing_offer", {});
      await refresh();
    } catch (cause) {
      setError({ cause });
    } finally {
      setBusy(false);
    }
  }

  async function copy(link: string) {
    try {
      await navigator.clipboard.writeText(link);
      setCopied(true);
    } catch {
      // Without clipboard access the selected text is ready for Ctrl+C.
      linkInput?.focus();
      linkInput?.select();
    }
  }

  const relay = () => status()?.relay_url.replace(/^https?:\/\//, "") ?? "";

  return (
    <section class="remote" aria-labelledby={titleId} data-remote>
      <p id={titleId} class="lan-title">
        {settingText("phone_access", "label")}
      </p>
      <p class="muted">{settingText("phone_access", "description")}</p>

      <Show when={status()}>
        {(current) => (
          <div class="remote-state" role="status" data-remote={current().state}>
            <p>{text.state(current().state, relay())}</p>
            <Show when={current().failure}>
              {(failure) => (
                <p class="lan-failure">{text.failure(failure())}</p>
              )}
            </Show>
          </div>
        )}
      </Show>

      <Show when={status()?.pairing}>
        {(pairing) => (
          <div class="remote-offer">
            <svg
              class="remote-qr"
              viewBox={`0 0 ${pairing().qr.length + QUIET * 2} ${
                pairing().qr.length + QUIET * 2
              }`}
              role="img"
              aria-label={text.qrLabel}
              shape-rendering="crispEdges"
              data-remote-qr
            >
              <rect class="remote-qr-field" width="100%" height="100%" />
              <path class="remote-qr-modules" d={qrPath(pairing().qr)} />
            </svg>
            <div class="remote-offer-text">
              <p>{text.scan(text.clock(pairing().expires_at))}</p>
              <div class="core-form remote-link">
                <label for={linkId}>{text.link}</label>
                <div class="remote-link-row">
                  <input
                    id={linkId}
                    ref={(element) => (linkInput = element)}
                    type="text"
                    readonly
                    translate="no"
                    value={pairing().link}
                    onFocus={(event) => event.currentTarget.select()}
                  />
                  <button
                    type="button"
                    onClick={() => void copy(pairing().link)}
                  >
                    {copied() ? text.copied : text.copy}
                  </button>
                </div>
                <p class="muted">{text.linkHint}</p>
              </div>
              <div class="lan-code-shown">
                <p class="lan-code-label">{text.codeLabel}</p>
                <Show
                  when={pairing().code}
                  fallback={<p class="muted">{text.codeSpent}</p>}
                >
                  {(code) => (
                    <>
                      <p class="lan-code-value" translate="no" data-remote-code>
                        {grouped(code())}
                      </p>
                      <p class="muted">
                        {text.codeHint(
                          text.clock(
                            pairing().code_expires_at ?? pairing().expires_at,
                          ),
                          pairing().attempts_left,
                        )}
                      </p>
                    </>
                  )}
                </Show>
              </div>
            </div>
          </div>
        )}
      </Show>

      <div>
        <button
          type="button"
          class="primary"
          disabled={busy() || status() === null}
          onClick={() => void offer()}
          data-remote-offer
        >
          {status()?.pairing ? text.newQr : text.showQr}
        </button>
      </div>

      <Show when={error()}>
        {(failed) => (
          <ErrorMessage error={failed().cause} place={answer.place} />
        )}
      </Show>
      <Show when={!error() && pollError()}>
        {(failed) => <ErrorMessage error={failed().cause} />}
      </Show>
    </section>
  );
}
