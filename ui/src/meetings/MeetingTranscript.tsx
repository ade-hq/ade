import { For, Show, createSignal, createUniqueId, onSettled } from "solid-js";
import { createAnswerView } from "../core/parts";
import type { Args, Result } from "../ipc/wire";
import { MoreMenu } from "../shell/MoreMenu";
import { strings } from "../strings";
import { meetingError } from "./errors";

const text = strings.meetings;
type Transcript = Result<"meeting.get">;
type Change = Args<"meeting.edit">["change"];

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

export function applyTranscriptEdit(
  transcript: Transcript,
  change: Change,
): Transcript {
  return {
    ...transcript,
    segments: transcript.segments.map((segment, index) => {
      if (change.kind === "speaker" && segment.track === change.track) {
        return { ...segment, speaker_name: change.name };
      }
      if (change.kind === "segment" && index === change.index) {
        return {
          ...segment,
          edited_text: change.text === segment.text ? undefined : change.text,
        };
      }
      return segment;
    }),
  };
}

export function MeetingTranscript(props: {
  page: Transcript;
  onEdit: (change: Change) => Promise<void>;
  onMore: (offset: number) => void;
}) {
  const [original, setOriginal] = createSignal(false);
  const [change, setChange] = createSignal<Change>();
  let editToggle: HTMLButtonElement | undefined;

  function closeEditor() {
    setChange(undefined);
    editToggle?.focus();
  }

  return (
    <Show
      when={props.page.segments.length}
      fallback={<p class="muted">{text.noSpeech}</p>}
    >
      <label class="meeting-checkbox meeting-original">
        <input
          type="checkbox"
          checked={original()}
          onChange={(event) => setOriginal(event.currentTarget.checked)}
        />
        {text.showOriginal}
      </label>
      <ol class="meeting-segments">
        <For each={props.page.segments} keyed={false}>
          {(segment, index) => {
            let toggle: HTMLButtonElement | undefined;
            const speaker = () =>
              segment().speaker_name ??
              segment().speaker?.name ??
              text.mixedSpeaker;
            return (
              <li>
                <span class="meeting-time muted">
                  {stamp(segment().start_ms)}–{stamp(segment().end_ms)}
                </span>
                <div class="meeting-segment-content">
                  <div class="meeting-segment-header">
                    <strong>{speaker()}</strong>
                    <MoreMenu
                      label={text.segmentActions(stamp(segment().start_ms))}
                      toggleRef={(button) => (toggle = button)}
                    >
                      <button
                        type="button"
                        onClick={() => {
                          editToggle = toggle;
                          setChange({
                            kind: "speaker",
                            track: segment().track,
                            name: speaker(),
                          });
                        }}
                      >
                        {text.renameSpeaker}
                      </button>
                      <button
                        type="button"
                        onClick={() => {
                          editToggle = toggle;
                          setChange({
                            kind: "segment",
                            index,
                            text: segment().edited_text ?? segment().text,
                          });
                        }}
                      >
                        {text.editSegment}
                      </button>
                    </MoreMenu>
                  </div>
                  <p>
                    {original()
                      ? segment().text
                      : (segment().edited_text ?? segment().text)}
                  </p>
                </div>
              </li>
            );
          }}
        </For>
      </ol>
      <Show when={props.page.next_offset}>
        {(offset) => (
          <button
            type="button"
            class="ov-button quiet"
            onClick={() => props.onMore(offset())}
          >
            {text.more}
          </button>
        )}
      </Show>
      <Show when={change()}>
        {(edit) => (
          <TranscriptEditor
            change={edit()}
            onClose={closeEditor}
            onSave={async (updated) => {
              await props.onEdit(updated);
              if (updated.kind === "segment") setOriginal(false);
            }}
          />
        )}
      </Show>
    </Show>
  );
}

function TranscriptEditor(props: {
  change: Change;
  onSave: (change: Change) => Promise<void>;
  onClose: () => void;
}) {
  const renamed = props.change.kind === "speaker";
  const [draft, setDraft] = createSignal(
    props.change.kind === "speaker" ? props.change.name : props.change.text,
  );
  const [saving, setSaving] = createSignal(false);
  const [failure, setFailure] = createSignal<unknown>();
  const answer = createAnswerView(failure, saving);
  const id = createUniqueId();
  let dialog: HTMLDialogElement | undefined;
  onSettled(() => dialog?.showModal());

  const limit = renamed ? 160 : 500;
  const valid = () => {
    const length = [...draft().trim()].length;
    return length > 0 && length <= limit;
  };
  function close() {
    dialog?.close();
    props.onClose();
  }

  async function submit(event: SubmitEvent) {
    event.preventDefault();
    if (saving() || !valid()) return;
    const update = props.change;
    const value = draft().trim();
    setSaving(true);
    setFailure(undefined);
    try {
      await props.onSave(
        update.kind === "speaker"
          ? { ...update, name: value }
          : { ...update, text: value },
      );
      close();
    } catch (cause) {
      setFailure(cause);
    } finally {
      setSaving(false);
    }
  }

  return (
    <dialog
      class="meeting-import meeting-editor"
      aria-labelledby={id}
      ref={(element) => (dialog = element)}
      onCancel={(event) => {
        event.preventDefault();
        if (!saving()) close();
      }}
    >
      <form onSubmit={(event) => void submit(event)}>
        <h3 id={id}>{renamed ? text.renameSpeaker : text.editSegment}</h3>
        <label>
          {renamed ? text.speakerName : text.segmentText}
          <Show
            when={renamed}
            fallback={
              <textarea
                rows={4}
                autofocus
                value={draft()}
                disabled={saving()}
                onInput={(event) => setDraft(event.currentTarget.value)}
              />
            }
          >
            <input
              type="text"
              autofocus
              value={draft()}
              disabled={saving()}
              onInput={(event) => setDraft(event.currentTarget.value)}
            />
          </Show>
        </label>
        <Show when={renamed}>
          <p class="muted">{text.renameHint}</p>
        </Show>
        <Show when={draft().trim() && !valid()}>
          <p role="status">
            {renamed ? text.refusal.speaker_name : text.refusal.segment_text}
          </p>
        </Show>
        <Show when={failure()}>
          {(cause) => (
            <p class="press-answer" role="alert" ref={answer.place}>
              {meetingError(cause())}
            </p>
          )}
        </Show>
        <footer>
          <button
            type="button"
            class="ov-button quiet"
            disabled={saving()}
            onClick={close}
          >
            {text.cancel}
          </button>
          <button
            type="submit"
            class="ov-button primary"
            disabled={saving() || !valid()}
          >
            {text.saveEdit}
          </button>
        </footer>
      </form>
    </dialog>
  );
}
