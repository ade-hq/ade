import { isTauri } from "@tauri-apps/api/core";
import {
  Show,
  createEffect,
  createSignal,
  createUniqueId,
  flush,
  onCleanup,
} from "solid-js";
import {
  serializeStoreDiagnostics,
  storeFacts,
  type DegradedStoreStartup,
  type StoreStartup,
} from "./store-diagnostics";
import { storeDiagnosticsText as text } from "./store-diagnostics-strings";
import "./store-diagnostics.css";

function supportsDownload() {
  // The desktop shell has no native download handler. WebView2 has its own
  // download UI. WebKitGTK and WKWebView need a host-provided destination.
  return (
    (!isTauri() || /^win/i.test(navigator.platform)) &&
    "download" in document.createElement("a")
  );
}

export function StoreDiagnostics(props: {
  status: StoreStartup;
  retry: () => void;
}) {
  const titleId = "store-startup-title";
  const exportTitleId = createUniqueId();
  const [preview, setPreview] = createSignal<{
    status: DegradedStoreStartup;
    json: string;
  }>();
  const [copyState, setCopyState] = createSignal<
    "pending" | "copied" | "manual"
  >();
  const status = () => props.status;
  const heading = () => {
    const value = status();
    return value.core === "starting"
      ? text().starting[value.store]
      : text().degraded[value.store];
  };
  const degraded = () => {
    const value = status();
    return value.core === "degraded" ? value : null;
  };
  const canDownload = supportsDownload();
  let dialog: HTMLDialogElement | undefined;
  let exportButton: HTMLButtonElement | undefined;
  let field: HTMLTextAreaElement | undefined;

  function openExport() {
    const value = degraded();
    if (!value || !dialog?.isConnected || dialog.open) return;
    setCopyState(undefined);
    setPreview({ status: value, json: serializeStoreDiagnostics(value) });
    flush();
    dialog.showModal();
  }

  function closeExport() {
    setPreview(undefined);
    setCopyState(undefined);
    if (dialog?.open) dialog.close();
    if (exportButton?.isConnected) exportButton.focus({ preventScroll: true });
  }

  createEffect(degraded, (value) => {
    const shown = preview();
    if (shown && shown.status !== value) closeExport();
  });
  onCleanup(() => dialog?.close());

  function selectJson() {
    const input = field;
    if (!input?.isConnected) return false;
    input.focus({ preventScroll: true });
    input.setSelectionRange(0, input.value.length);
    return true;
  }

  async function copyDiagnostics(button: HTMLButtonElement) {
    const shown = preview();
    if (!shown || copyState() === "pending") return;
    const current = () =>
      dialog?.open &&
      button.isConnected &&
      preview() === shown &&
      degraded() === shown.status;
    if (!current()) return;

    setCopyState("pending");
    try {
      const clipboard = navigator.clipboard;
      if (clipboard?.writeText) {
        await clipboard.writeText(shown.json);
        if (current()) setCopyState("copied");
        return;
      }
      // LAN HTTP can lack the Clipboard API. Preserve the tap for legacy copy.
      if (selectJson() && document.execCommand("copy")) {
        if (current()) {
          setCopyState("copied");
          button.focus({ preventScroll: true });
        }
        return;
      }
    } catch {
      // On refusal, keep the selected text available for manual copy.
    }
    if (!current()) return;
    selectJson();
    setCopyState("manual");
  }

  return (
    <section
      class="store-startup"
      data-store-state={status().store}
      aria-labelledby={titleId}
    >
      <div class="store-startup-card">
        <div role={degraded() ? "alert" : "status"}>
          <h1 id={titleId} tabindex="-1">
            {heading()}
          </h1>
          <Show when={degraded()} fallback={<p>{text().startingHint}</p>}>
            {(value) => <p>{text().recovery[value().store]}</p>}
          </Show>
        </div>
        <Show when={degraded()}>
          {(value) => (
            <>
              <Show when={storeFacts(value())}>
                {(facts) => (
                  <>
                    <p>{text().backup[facts().backup]}</p>
                    <Show when={facts().schemaVersion !== null}>
                      <dl class="store-startup-facts">
                        <dt>{text().schemaVersion}</dt>
                        <dd>{facts().schemaVersion}</dd>
                      </dl>
                    </Show>
                  </>
                )}
              </Show>
              <div class="store-startup-actions">
                <button type="button" onClick={props.retry}>
                  {text().reconnect}
                </button>
                <button
                  type="button"
                  ref={(element) => (exportButton = element)}
                  onClick={openExport}
                >
                  {text().export}
                </button>
              </div>
              <dialog
                ref={(element) => (dialog = element)}
                class="core-dialog store-export-dialog"
                aria-labelledby={exportTitleId}
                onCancel={(event) => {
                  event.preventDefault();
                  closeExport();
                }}
                onClose={(event) => {
                  // The native close event may arrive after a new preview opens.
                  if (!event.currentTarget.open && preview()) closeExport();
                }}
              >
                <h2 id={exportTitleId}>{text().exportTitle}</h2>
                <Show when={preview()}>
                  {(shown) => (
                    <>
                      <Show when={!canDownload}>
                        <p>{text().manualSave}</p>
                      </Show>
                      <div>
                        <textarea
                          ref={(element) => (field = element)}
                          aria-label={text().exportTitle}
                          readonly
                          value={shown().json}
                          rows={8}
                          spellcheck={false}
                          translate="no"
                        />
                        <p class="store-copy-status" role="status">
                          {copyState() === "copied"
                            ? text().copied
                            : copyState() === "manual"
                              ? text().manualCopy
                              : ""}
                        </p>
                      </div>
                      <div class="store-startup-actions">
                        <button
                          type="button"
                          aria-disabled={
                            copyState() === "pending" ? "true" : undefined
                          }
                          onClick={(event) =>
                            void copyDiagnostics(event.currentTarget)
                          }
                        >
                          {text().copy}
                        </button>
                        <Show when={canDownload}>
                          <a
                            class="store-export-download"
                            download="ade-database-diagnostics.json"
                            href={`data:application/json;charset=utf-8,${encodeURIComponent(shown().json)}`}
                          >
                            {text().download}
                          </a>
                        </Show>
                        <button type="button" autofocus onClick={closeExport}>
                          {canDownload ? text().cancel : text().close}
                        </button>
                      </div>
                    </>
                  )}
                </Show>
              </dialog>
            </>
          )}
        </Show>
      </div>
    </section>
  );
}
