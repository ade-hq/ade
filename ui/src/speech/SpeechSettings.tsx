import { createSignal, createUniqueId, For, onSettled, Show } from "solid-js";
import type { CoreClient } from "../ipc/client";
import type { Speech_state } from "../ipc/wire.generated";
import { pollRead } from "../usage/refresh";
import { strings } from "../strings";
import { downloadSize, Listen } from "./Listen";

const text = strings.speech;

type Voice = Speech_state["rows"][number];
type Operation = "speech.download" | "speech.cancel_download" | "speech.delete";

function downloading(row: Voice) {
  return (
    row.status === "downloading" ||
    row.status === "verifying" ||
    row.status === "installing"
  );
}

function description(row: Voice) {
  switch (row.status) {
    case "unavailable":
      return text.unavailable;
    case "missing":
      return text.missing;
    case "downloading":
      return text.downloading;
    case "verifying":
      return text.verifying;
    case "installing":
      return text.installing;
    case "cancelling":
      return text.cancelling;
    case "installed":
      return text.installed;
    case "cancelled":
      return text.cancelled;
    case "failed":
      return text.failed;
  }
}

export function SpeechSettings(props: { client: CoreClient }) {
  const [state, setState] = createSignal<Speech_state>();
  const [accepted, setAccepted] = createSignal<string>();
  const [working, setWorking] = createSignal(false);
  const [failure, setFailure] = createSignal(false);
  const [deleting, setDeleting] = createSignal<Voice>();
  const deleteTitle = createUniqueId();
  const deleteQuestion = createUniqueId();
  let dialog: HTMLDialogElement | undefined;
  let cancel: HTMLButtonElement | undefined;
  let action = 0;
  onSettled(() =>
    pollRead(
      750,
      async (signal, first) => {
        if (working()) return;
        const before = action;
        try {
          const next = await props.client.request(
            "speech.state",
            {},
            undefined,
            { background: !first, signal },
          );
          if (before === action && !signal.aborted) setState(next);
        } catch {
          if (first && !signal.aborted && before === action) setFailure(true);
        }
      },
      true,
    ),
  );

  async function change(op: Operation, row: Voice) {
    if (working()) return;
    action++;
    setWorking(true);
    setFailure(false);
    try {
      const next =
        op === "speech.download"
          ? await props.client.request(op, {
              voice: row.voice,
              licence_revision: row.licence_revision,
            })
          : await props.client.request(op, { voice: row.voice });
      setState(next);
    } catch {
      setFailure(true);
    } finally {
      setWorking(false);
    }
  }
  const terms = () =>
    state()?.rows.find(
      (row) =>
        row.status === "missing" ||
        row.status === "failed" ||
        row.status === "cancelled",
    );
  const sharedVoice = () => {
    const rows = state()?.rows;
    const russian = rows?.find((row) => row.language === "ru");
    const english = rows?.find((row) => row.language === "en");
    return russian?.voice === english?.voice ? russian : undefined;
  };
  function askDelete(voice: Voice) {
    setDeleting(voice);
    dialog?.showModal();
    cancel?.focus({ preventScroll: true });
  }

  return (
    <>
      <h3>{text.title}</h3>
      <Show when={terms()}>
        {(row) => (
          <label class="speech-terms">
            <input
              type="checkbox"
              checked={accepted() === row().licence_revision}
              onChange={(event) =>
                setAccepted(
                  event.currentTarget.checked
                    ? row().licence_revision
                    : undefined,
                )
              }
            />
            <span>
              {text.acceptLicence}{" "}
              <a
                class="speech-licence"
                href={row().licence_url}
                target="_blank"
                rel="noopener noreferrer"
              >
                {row().licence}
              </a>
            </span>
          </label>
        )}
      </Show>
      <Show when={failure()}>
        <p role="status">{text.settingsFailed}</p>
      </Show>
      <Show
        when={state()}
        fallback={
          <Show when={!failure()}>
            <p class="muted">{text.loading}</p>
          </Show>
        }
      >
        {(current) => (
          <div class="settings-group">
            <Show when={sharedVoice()?.download_bytes}>
              {(bytes) => (
                <p class="muted speech-shared-size">
                  {text.sharedSize(downloadSize(bytes()))}
                </p>
              )}
            </Show>
            <For each={["ru", "en"] as const}>
              {(language) => {
                const row = () =>
                  current().rows.find((voice) => voice.language === language);
                return (
                  <Show when={row()}>
                    {(voice) => (
                      <div class="settings-row">
                        <div class="settings-row-text">
                          <strong>
                            {language === "ru" ? text.russian : text.english}
                          </strong>
                          <span>{text.model}</span>
                          <span class="muted">
                            {!sharedVoice() && voice().download_bytes
                              ? `${downloadSize(voice().download_bytes)} · `
                              : ""}
                            {description(voice())}
                          </span>
                          <Show
                            when={
                              downloading(voice()) && voice().download_bytes > 0
                            }
                          >
                            <progress
                              aria-label={text.voiceDownload}
                              max={voice().download_bytes}
                              value={voice().downloaded_bytes}
                            />
                          </Show>
                        </div>
                        <div class="speech-controls">
                          <Listen
                            playback={{
                              client: props.client,
                              identity: `preview:${language}`,
                              args: {
                                preview: { voice: voice().voice, language },
                              },
                            }}
                          />
                          <Show when={downloading(voice())}>
                            <button
                              class="button"
                              disabled={working()}
                              onClick={() =>
                                void change("speech.cancel_download", voice())
                              }
                            >
                              {text.cancelDownload}
                            </button>
                          </Show>
                          <Show when={voice().status === "installed"}>
                            <button
                              class="button"
                              disabled={working()}
                              onClick={() => askDelete(voice())}
                            >
                              {text.deleteVoice}
                            </button>
                          </Show>
                          <Show when={terms()}>
                            <button
                              class="button"
                              disabled={
                                working() ||
                                accepted() !== voice().licence_revision
                              }
                              onClick={() =>
                                void change("speech.download", voice())
                              }
                            >
                              {text.download}
                            </button>
                          </Show>
                        </div>
                      </div>
                    )}
                  </Show>
                );
              }}
            </For>
          </div>
        )}
      </Show>
      <dialog
        ref={(element) => (dialog = element)}
        class="core-dialog"
        aria-labelledby={deleteTitle}
        aria-describedby={deleteQuestion}
        onClose={() => setDeleting(undefined)}
      >
        <h2 id={deleteTitle}>{text.deleteVoice}</h2>
        <p id={deleteQuestion}>
          {deleting()?.voice === sharedVoice()?.voice
            ? text.deleteSharedQuestion
            : text.deleteQuestion}
        </p>
        <div class="core-form-actions">
          <button
            ref={(element) => (cancel = element)}
            type="button"
            class="quiet"
            onClick={() => dialog?.close()}
          >
            {strings.terminal.role.cancel}
          </button>
          <button
            type="button"
            class="danger"
            disabled={working()}
            onClick={() => {
              const target = deleting();
              if (!target) return;
              dialog?.close();
              void change("speech.delete", target);
            }}
          >
            {text.deleteVoice}
          </button>
        </div>
      </dialog>
    </>
  );
}
