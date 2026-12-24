import { invoke } from "@tauri-apps/api/core";
import { For, Show, createSignal, createUniqueId, onSettled } from "solid-js";
import { createAnswerView } from "../core/parts";
import { newOpId, type CoreClient } from "../ipc/client";
import type { Args, Result } from "../ipc/wire";
import type { Meetings_meeting as Meeting } from "../ipc/wire.generated";
import { language, strings } from "../strings";
import { meetingError } from "./errors";

const text = strings.meetings;
type Track = Args<"meeting.import">["tracks"][number];

function localMinute() {
  const date = new Date();
  return new Date(date.valueOf() - date.getTimezoneOffset() * 60_000)
    .toISOString()
    .slice(0, 16);
}

export function MeetingImport(props: {
  client?: CoreClient;
  projectId: string;
  catalogue: Result<"meeting.list">;
  previous?: Meeting;
  onClose(): void;
  onCreated(id: string): void;
  onOpened(): void;
}) {
  const previous = props.previous;
  const [initialDate, initialTime = ""] = (
    previous?.date ?? localMinute()
  ).split("T");
  const [title, setTitle] = createSignal(previous?.title ?? "");
  const [date, setDate] = createSignal(initialDate ?? "");
  const [time, setTime] = createSignal(initialTime);
  const [tracks, setTracks] = createSignal<Track[]>([]);
  const [participant, setParticipant] = createSignal(
    previous?.source === "participant_tracks",
  );
  const [consent, setConsent] = createSignal(false);
  const [keepAudio, setKeepAudio] = createSignal(previous?.keep_audio ?? false);
  const [busy, setBusy] = createSignal(false);
  const [choosing, setChoosing] = createSignal(false);
  const [error, setError] = createSignal<unknown>();
  const answer = createAnswerView(error, () => busy() || choosing());
  const id = createUniqueId();
  const meetingId = newOpId();
  let dialog: HTMLDialogElement | undefined;

  onSettled(() => {
    dialog?.showModal();
    props.onOpened();
  });

  const eligible = () => {
    const selection = tracks();
    if (
      !props.client ||
      busy() ||
      choosing() ||
      props.catalogue.importing ||
      !consent() ||
      !title().trim() ||
      !date() ||
      !time()
    )
      return false;
    if (!participant()) return selection.length === 1;
    const members = selection.map((track) => track.member_id);
    return (
      members.length > 0 &&
      members.every(Boolean) &&
      new Set(members).size === members.length
    );
  };

  async function choose() {
    answer.pressed("files");
    setChoosing(true);
    setError(undefined);
    try {
      const chosen: unknown = await invoke("plugin:dialog|open", {
        options: {
          directory: false,
          multiple: participant(),
          title: text.choose,
          filters: [{ name: "WAV", extensions: ["wav"] }],
        },
      });
      const paths =
        typeof chosen === "string"
          ? [chosen]
          : Array.isArray(chosen)
            ? chosen
            : [];
      if (!paths.length) return;
      if (paths.length > 8) {
        setError("track_count");
        return;
      }
      const added = paths.flatMap((path) =>
        typeof path === "string" ? [{ path, member_id: null }] : [],
      );
      if (added.length) setTracks(added);
    } catch (cause) {
      setError(cause);
    } finally {
      setChoosing(false);
    }
  }

  async function submit(event: SubmitEvent) {
    event.preventDefault();
    const client = props.client;
    if (!client || !eligible()) return;
    answer.pressed();
    setBusy(true);
    setError(undefined);
    try {
      const { meeting } = await client.request("meeting.import", {
        project_id: props.projectId,
        meeting_id: meetingId,
        title: title().trim(),
        date: `${date()}T${time()}`,
        consent: consent(),
        keep_audio: keepAudio(),
        tracks: tracks(),
      });
      props.onCreated(meeting.id);
    } catch (cause) {
      setError(cause);
    } finally {
      setBusy(false);
    }
  }

  const refusal = (control?: string) => (
    <Show when={answer.at(control) && error()}>
      {(cause) => (
        <p class="press-answer" role="alert" ref={answer.place}>
          {meetingError(cause())}
        </p>
      )}
    </Show>
  );

  return (
    <dialog
      class="meeting-import"
      ref={(element) => (dialog = element)}
      aria-labelledby={id}
      onCancel={(event) => {
        event.preventDefault();
        if (!busy() && !choosing()) props.onClose();
      }}
    >
      <form onSubmit={(event) => void submit(event)}>
        <h3 id={id}>{text.import}</h3>
        <Show when={previous}>
          <p class="muted">{text.retryFiles}</p>
        </Show>
        <div class="meeting-import-fields">
          <label>
            {text.name}
            <input
              required
              maxlength={120}
              value={title()}
              onInput={(event) => setTitle(event.currentTarget.value)}
            />
          </label>
          <label>
            {text.time}
            <input
              required
              type="time"
              value={time()}
              onInput={(event) => setTime(event.currentTarget.value)}
            />
          </label>
          <label>
            {text.date}
            <input
              required
              type="date"
              value={date()}
              onInput={(event) => setDate(event.currentTarget.value)}
            />
          </label>
        </div>
        <label>
          {text.source}
          <select
            value={participant() ? "tracks" : "mixed"}
            onChange={(event) => {
              setParticipant(event.currentTarget.value === "tracks");
              setTracks([]);
            }}
          >
            <option value="mixed">{text.mixed}</option>
            <option value="tracks" disabled={!props.catalogue.roster.length}>
              {text.participants}
            </option>
          </select>
        </label>
        <p class="muted">{participant() ? text.tracksHelp : text.mixedHelp}</p>
        <button
          type="button"
          class="ov-button quiet"
          disabled={!props.client || busy() || choosing()}
          onClick={() => void choose()}
        >
          {text.choose}
        </button>
        {refusal("files")}
        <Show when={!props.client}>
          <p class="muted">{text.desktopImport}</p>
        </Show>
        <Show when={tracks().length}>
          <ul class="meeting-selected-tracks">
            <For each={tracks()} keyed={(track) => track.path}>
              {(track) => (
                <li>
                  <span>{track().path.split(/[\\/]/).pop()}</span>
                  <Show when={participant()}>
                    <label>
                      {text.member}
                      <select
                        required
                        value={track().member_id ?? ""}
                        onChange={(event) => {
                          const memberId = event.currentTarget.value || null;
                          setTracks((previous) =>
                            previous.map((item) =>
                              item.path === track().path
                                ? { ...item, member_id: memberId }
                                : item,
                            ),
                          );
                        }}
                      >
                        <option value="">{text.selectMember}</option>
                        <For
                          each={props.catalogue.roster}
                          keyed={(speaker) => speaker.member_id}
                        >
                          {(speaker) => (
                            <option value={speaker().member_id}>
                              {speaker().name}
                            </option>
                          )}
                        </For>
                      </select>
                    </label>
                  </Show>
                </li>
              )}
            </For>
          </ul>
        </Show>
        <p class="muted">{text.wav}</p>
        <Show when={props.catalogue.download_bytes}>
          {(bytes) => (
            <p class="muted">
              {text.download(
                new Intl.NumberFormat(language(), {
                  maximumFractionDigits: 1,
                }).format(bytes() / 1024 / 1024),
              )}
            </p>
          )}
        </Show>
        <label class="meeting-checkbox">
          <input
            required
            type="checkbox"
            checked={consent()}
            onChange={(event) => setConsent(event.currentTarget.checked)}
          />
          {text.consent}
        </label>
        <label class="meeting-checkbox">
          <input
            type="checkbox"
            checked={keepAudio()}
            onChange={(event) => setKeepAudio(event.currentTarget.checked)}
          />
          {text.keepAudio}
        </label>
        <p class="muted">{text.privacy}</p>
        <Show when={props.catalogue.importing}>
          <p role="status">{text.refusal.busy}</p>
        </Show>
        <footer>
          <button
            type="button"
            class="ov-button quiet"
            disabled={busy() || choosing()}
            onClick={props.onClose}
          >
            {text.cancel}
          </button>
          <button
            type="submit"
            class="ov-button primary"
            disabled={!eligible()}
          >
            {text.start}
          </button>
        </footer>
        {refusal()}
      </form>
    </dialog>
  );
}
