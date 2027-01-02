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
import { pollRead } from "../usage/refresh";
import { demoMeetings, hasDemoMeetings } from "./demo";
import { meetingError } from "./errors";
import { MeetingImport } from "./MeetingImport";
import { applyTranscriptEdit, MeetingTranscript } from "./MeetingTranscript";
import "./meetings.css";

const text = strings.meetings;
type Catalogue = Result<"meeting.list">;
type Transcript = Result<"meeting.get">;
type Target = Args<"meeting.delete">["target"];

function current(meeting: Meeting) {
  return meeting.status === "importing" || meeting.status === "processing";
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
  let demoTranscript = demo?.transcript;
  const [catalogue, setCatalogue] = createSignal<Catalogue | null>(
    demo?.catalogue ?? null,
  );
  const [selected, setSelected] = createSignal<string | null>(
    demo?.catalogue.meetings[0]?.id ?? null,
  );
  const [transcript, setTranscript] = createSignal<Transcript | null>(
    demoTranscript ?? null,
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

  async function loadTranscript(
    id: string,
    offset = 0,
    background = false,
    signal?: AbortSignal,
  ) {
    const client = props.client;
    if (!client) return;
    const revision = ++transcriptRevision;
    try {
      const data = await client.request(
        "meeting.get",
        { ...scope, meeting_id: id, offset },
        undefined,
        { background, read: true, signal },
      );
      if (signal?.aborted || revision !== transcriptRevision) return;
      setTranscript((previous) => ({
        ...data,
        segments:
          offset && previous?.meeting.id === id
            ? [...previous.segments, ...data.segments]
            : data.segments,
      }));
    } catch (cause) {
      if (!signal?.aborted && revision === transcriptRevision)
        setFailure(cause);
    }
  }

  function select(id: string | null, background = false, signal?: AbortSignal) {
    setConfirm(undefined);
    ++transcriptRevision;
    setSelected(id);
    setTranscript(null);
    if (demo) {
      if (demoTranscript?.meeting.id === id) setTranscript(demoTranscript);
    } else if (id) return loadTranscript(id, 0, background, signal);
  }

  async function refresh(background = false, signal?: AbortSignal) {
    const client = props.client;
    if (!client) return;
    const revision = ++listRevision;
    const before = selectedMeeting();
    try {
      const data = await client.request("meeting.list", scope, undefined, {
        background,
        read: true,
        signal,
      });
      if (signal?.aborted || revision !== listRevision) return;
      setFailure(undefined);
      setCatalogue(data);
      const item = data.meetings.find((meeting) => meeting.id === selected());
      if (!item) {
        const first = data.meetings[0];
        if (first) await select(first.id, background, signal);
        else {
          setSelected(null);
          setTranscript(null);
        }
      } else if (
        !before ||
        before.status !== item.status ||
        before.transcript_present !== item.transcript_present
      ) {
        await loadTranscript(item.id, 0, background, signal);
      }
    } catch (cause) {
      if (!signal?.aborted && revision === listRevision) setFailure(cause);
    }
  }

  createEffect(
    () => [props.open, props.client] as const,
    ([open, client]) => {
      if (!open || !client) return;
      return pollRead(
        2000,
        (signal, first) => {
          if (first || (catalogue()?.importing && !busy()))
            return refresh(!first, signal);
        },
        true,
      );
    },
  );

  async function edit(id: string, change: Args<"meeting.edit">["change"]) {
    const client = props.client;
    if (client) {
      await client.request("meeting.edit", {
        ...scope,
        meeting_id: id,
        change,
      });
    } else if (demoTranscript?.meeting.id === id) {
      demoTranscript = applyTranscriptEdit(demoTranscript, change);
    }
    if (selected() === id) {
      ++transcriptRevision;
      setTranscript((page) =>
        page?.meeting.id === id ? applyTranscriptEdit(page, change) : page,
      );
    }
  }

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
                              <MeetingTranscript
                                page={page()}
                                onEdit={(change) => edit(item().id, change)}
                                onMore={(offset) =>
                                  void loadTranscript(item().id, offset)
                                }
                              />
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
