import {
  For,
  Show,
  createEffect,
  createSignal,
  createUniqueId,
} from "solid-js";
import type { CoreClient } from "../ipc/client";
import type { Args, Result } from "../ipc/wire";
import type { Meetings_meeting as Meeting } from "../ipc/wire.generated";
import { ChevronDown } from "../shell/icons";
import { MoreMenu } from "../shell/MoreMenu";
import { strings } from "../strings";
import { demoMeetings, hasDemoMeetings } from "./demo";
import { meetingError } from "./errors";
import { MeetingImport } from "./MeetingImport";
import "./meetings.css";

const text = strings.meetings;
type Catalogue = Result<"meeting.list">;
type Transcript = Result<"meeting.get">;
type Target = Args<"meeting.delete">["target"];

function current(meeting: Meeting) {
  return meeting.status === "importing" || meeting.status === "processing";
}

function stamp(ms: number) {
  const seconds = Math.floor(ms / 1000);
  const parts = [
    Math.floor(seconds / 3600),
    Math.floor((seconds % 3600) / 60),
    seconds % 60,
  ];
  return parts
    .slice(parts[0] ? 0 : 1)
    .map((value) => String(value).padStart(2, "0"))
    .join(":");
}

export function MeetingsPanel(props: {
  client?: CoreClient;
  projectId: string;
  open: boolean;
}) {
  const demo =
    !props.client && hasDemoMeetings(props.projectId)
      ? demoMeetings()
      : undefined;
  const [catalogue, setCatalogue] = createSignal<Catalogue | null>(
    demo?.catalogue ?? null,
  );
  const [selected, setSelected] = createSignal<string | null>(
    demo?.catalogue.meetings[0]?.id ?? null,
  );
  const [transcript, setTranscript] = createSignal<Transcript | null>(
    demo?.transcript ?? null,
  );
  const [failure, setFailure] = createSignal<unknown>();
  const [importForm, setImportForm] = createSignal<{ previous?: Meeting }>();
  const [busy, setBusy] = createSignal(false);
  const [confirm, setConfirm] = createSignal<Target>();
  let deleteToggle: HTMLButtonElement | undefined;
  const titleId = createUniqueId();
  const scope = { project_id: props.projectId };
  const selectedMeeting = () =>
    catalogue()?.meetings.find((item) => item.id === selected());
  let listRevision = 0;
  let transcriptRevision = 0;

  async function loadTranscript(id: string, offset = 0) {
    const client = props.client;
    if (!client) return;
    const revision = ++transcriptRevision;
    try {
      const data = await client.request("meeting.get", {
        ...scope,
        meeting_id: id,
        offset,
      });
      if (revision !== transcriptRevision) return;
      setTranscript((previous) => ({
        ...data,
        segments:
          offset && previous?.meeting.id === id
            ? [...previous.segments, ...data.segments]
            : data.segments,
      }));
    } catch (cause) {
      if (revision === transcriptRevision) setFailure(cause);
    }
  }

  function select(id: string | null) {
    setConfirm(undefined);
    setSelected(id);
    setTranscript(null);
    if (demo) {
      if (demo.transcript.meeting.id === id) setTranscript(demo.transcript);
    } else if (id) void loadTranscript(id);
  }

  async function refresh() {
    const client = props.client;
    if (!client) return;
    const revision = ++listRevision;
    const before = selectedMeeting();
    try {
      const data = await client.request("meeting.list", scope);
      if (revision !== listRevision) return;
      setFailure(undefined);
      setCatalogue(data);
      const item = data.meetings.find((meeting) => meeting.id === selected());
      if (!item) {
        const first = data.meetings[0];
        if (first) select(first.id);
        else {
          setSelected(null);
          setTranscript(null);
        }
      } else if (
        !before ||
        before.status !== item.status ||
        before.transcript_present !== item.transcript_present
      ) {
        void loadTranscript(item.id);
      }
    } catch (cause) {
      if (revision === listRevision) setFailure(cause);
    }
  }

  createEffect(
    () => props.open,
    (open) => {
      if (!open || !props.client) return;
      void refresh();
      const timer = setInterval(() => {
        if (catalogue()?.importing && !busy()) void refresh();
      }, 2000);
      return () => clearInterval(timer);
    },
  );

  async function manage(target: Target | "cancel") {
    const id = selected();
    const client = props.client;
    if (!id || busy()) return;
    if (!client) {
      const data = catalogue();
      if (!data || target === "cancel") return;
      const meetings =
        target === "meeting"
          ? data.meetings.filter((item) => item.id !== id)
          : data.meetings.map((item) => {
              if (item.id !== id) return item;
              return target === "audio"
                ? { ...item, audio_present: false, keep_audio: false }
                : { ...item, transcript_present: false, segment_count: 0 };
            });
      setCatalogue({ ...data, meetings });
      setConfirm(undefined);
      if (target === "meeting") select(meetings[0]?.id ?? null);
      return;
    }
    setBusy(true);
    setFailure(undefined);
    try {
      const args = { ...scope, meeting_id: id };
      if (target === "cancel") await client.request("meeting.cancel", args);
      else await client.request("meeting.delete", { ...args, target });
      setConfirm(undefined);
      await refresh();
    } catch (cause) {
      setFailure(cause);
    } finally {
      setBusy(false);
    }
  }

  function ImportButton() {
    return (
      <button
        type="button"
        class="ov-button primary"
        disabled={!catalogue()?.supported}
        onClick={() => setImportForm({})}
      >
        {text.import}
      </button>
    );
  }

  return (
    <section class="meetings" aria-labelledby={titleId}>
      <header class="meetings-header">
        <div>
          <h3 id={titleId}>{text.title}</h3>
          <Show when={demo}>
            <p class="muted">{text.demo}</p>
          </Show>
        </div>
        <Show when={(catalogue()?.meetings.length ?? 0) > 0}>
          <ImportButton />
        </Show>
      </header>

      <Show when={failure()}>
        {(cause) => (
          <div class="core-error" role="alert">
            <p>{meetingError(cause())}</p>
            <button type="button" class="quiet" onClick={() => void refresh()}>
              {text.retry}
            </button>
          </div>
        )}
      </Show>
      <Show
        when={catalogue()}
        fallback={
          <Show when={!failure()}>
            <p role="status">{text.loading}</p>
          </Show>
        }
      >
        {(data) => (
          <>
            <Show when={!data().supported}>
              <p class="muted">{text.refusal.unsupported}</p>
            </Show>
            <Show
              when={data().meetings.length > 0}
              fallback={
                <div class="meetings-empty">
                  <p>{text.empty}</p>
                  <p class="muted">{text.emptyHint}</p>
                  <ImportButton />
                </div>
              }
            >
              <div class="meetings-body">
                <ul class="meetings-list" aria-label={text.recordings}>
                  <For each={data().meetings} keyed={(item) => item.id}>
                    {(item) => (
                      <li>
                        <button
                          type="button"
                          aria-pressed={
                            selected() === item().id ? "true" : "false"
                          }
                          onClick={() => select(item().id)}
                        >
                          <strong>{item().title}</strong>
                          <span class="muted">
                            <time datetime={item().date}>
                              {text.at(item().date)}
                            </time>
                            <span
                              class="meetings-status"
                              data-status={item().status}
                            >
                              {text.status[item().status]}
                            </span>
                          </span>
                        </button>
                      </li>
                    )}
                  </For>
                </ul>

                <Show when={selectedMeeting()}>
                  {(item) => (
                    <article class="meeting-record">
                      <header>
                        <h4>{item().title}</h4>
                        <p class="meeting-meta muted">
                          <time datetime={item().date}>
                            {text.at(item().date)}
                          </time>
                          <span>
                            {item().source === "mixed"
                              ? text.mixed
                              : text.tracks(item().track_count)}
                          </span>
                        </p>
                      </header>

                      <Show when={current(item())}>
                        <p role="status">{text.status[item().status]}</p>
                        <Show when={props.client}>
                          <button
                            type="button"
                            class="ov-button quiet"
                            disabled={busy()}
                            onClick={() => void manage("cancel")}
                          >
                            {text.cancelJob}
                          </button>
                        </Show>
                      </Show>

                      <Show when={item().status === "failed"}>
                        <p class="meeting-failure" role="status">
                          {text.failure[item().failure ?? "engine"]}
                        </p>
                      </Show>

                      <Show when={!current(item())}>
                        <div class="meeting-actions">
                          <Show
                            when={
                              item().status === "ready" && !item().audio_present
                            }
                          >
                            <p class="muted">{text.noAudio}</p>
                          </Show>
                          <Show
                            when={confirm()}
                            fallback={
                              <div class="meeting-action-row">
                                <Show when={item().status === "failed"}>
                                  <button
                                    type="button"
                                    class="ov-button primary"
                                    disabled={busy() || !data().supported}
                                    onClick={() =>
                                      setImportForm({ previous: item() })
                                    }
                                  >
                                    {text.retry}
                                  </button>
                                </Show>
                                <MoreMenu
                                  class="meeting-delete-menu"
                                  label={text.deleteMenu}
                                  toggle={
                                    <>
                                      {text.deleteMenu}
                                      <ChevronDown />
                                    </>
                                  }
                                  toggleRef={(button) =>
                                    (deleteToggle = button)
                                  }
                                >
                                  <Show when={item().audio_present}>
                                    <button
                                      type="button"
                                      disabled={busy()}
                                      onClick={() => setConfirm("audio")}
                                    >
                                      {text.deleteItem.audio}
                                    </button>
                                  </Show>
                                  <Show when={item().transcript_present}>
                                    <button
                                      type="button"
                                      disabled={busy()}
                                      onClick={() => setConfirm("transcript")}
                                    >
                                      {text.deleteItem.transcript}
                                    </button>
                                  </Show>
                                  <button
                                    type="button"
                                    disabled={busy()}
                                    onClick={() => setConfirm("meeting")}
                                  >
                                    {text.deleteItem.meeting}
                                  </button>
                                </MoreMenu>
                              </div>
                            }
                          >
                            {(target) => (
                              <div
                                class="core-confirm"
                                role="group"
                                aria-label={text.remove[target()]}
                              >
                                <p
                                  tabindex="-1"
                                  ref={(prompt) =>
                                    queueMicrotask(() => prompt.focus())
                                  }
                                >
                                  {text.confirmRemove[target()]}
                                </p>
                                <button
                                  type="button"
                                  class="meeting-delete"
                                  disabled={busy()}
                                  onClick={() => void manage(target())}
                                >
                                  {text.remove[target()]}
                                </button>
                                <button
                                  type="button"
                                  class="quiet"
                                  disabled={busy()}
                                  onClick={() => {
                                    setConfirm(undefined);
                                    queueMicrotask(() => deleteToggle?.focus());
                                  }}
                                >
                                  {text.cancel}
                                </button>
                              </div>
                            )}
                          </Show>
                        </div>
                      </Show>

                      <Show when={item().status === "ready"}>
                        <h5>{text.transcript}</h5>
                        <Show
                          when={item().transcript_present}
                          fallback={
                            <p class="muted">{text.deletedTranscript}</p>
                          }
                        >
                          <Show
                            when={transcript()}
                            fallback={<p class="muted">{text.loading}</p>}
                          >
                            {(page) => (
                              <Show
                                when={page().segments.length}
                                fallback={<p class="muted">{text.noSpeech}</p>}
                              >
                                <ol class="meeting-segments">
                                  <For each={page().segments}>
                                    {(segment) => (
                                      <li>
                                        <span class="meeting-time muted">
                                          {stamp(segment.start_ms)}–
                                          {stamp(segment.end_ms)}
                                        </span>
                                        <div>
                                          <strong>
                                            {segment.speaker?.name ??
                                              text.mixedSpeaker}
                                          </strong>
                                          <p>{segment.text}</p>
                                        </div>
                                      </li>
                                    )}
                                  </For>
                                </ol>
                                <Show when={page().next_offset}>
                                  {(offset) => (
                                    <button
                                      type="button"
                                      class="ov-button quiet"
                                      onClick={() =>
                                        void loadTranscript(item().id, offset())
                                      }
                                    >
                                      {text.more}
                                    </button>
                                  )}
                                </Show>
                              </Show>
                            )}
                          </Show>
                        </Show>
                      </Show>
                    </article>
                  )}
                </Show>
              </div>
            </Show>
            <Show when={importForm()}>
              {(form) => (
                <MeetingImport
                  client={props.client}
                  projectId={props.projectId}
                  catalogue={data()}
                  previous={form().previous}
                  onClose={() => setImportForm(undefined)}
                  onCreated={(id) => {
                    setImportForm(undefined);
                    select(id);
                    void refresh();
                  }}
                  onOpened={() => void refresh()}
                />
              )}
            </Show>
          </>
        )}
      </Show>
    </section>
  );
}
