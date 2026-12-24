// Project «Настройки», «Терминалы» (core-ipc 24.1, ADE-193): how many lines of
// history the core keeps for each terminal of the project. The core holds the
// bound; the field holds it too, and the hint says that a new value applies to
// terminals opened after the change. Only the local owner changes it: a paired
// phone has no `settings.*` in its grants, so it reads the value without the
// field (core-ipc 24.1, ADE-193 fix round 3).
import { Show, createSignal, createUniqueId } from "solid-js";
import { ErrorMessage, createAnswerView } from "../core/parts";
import { settingText } from "../core/settings-registry";
import type { CoreActions, Project } from "../data/projects-source";
import { useNotice } from "../shell/notice";
import { strings } from "../strings";

const text = strings.overview.settings;

/** The history of a project that never changed it (core-ipc 24.1). */
const DEFAULT_HISTORY = 1_000;

/** The most lines a project can keep per terminal (core-ipc 24.1). */
const MAX_HISTORY = 10_000;

export function TerminalHistorySettings(props: {
  project: Project;
  core: CoreActions;
  lines: number;
}) {
  const notice = useNotice();
  const titleId = createUniqueId();
  const fieldId = createUniqueId();
  const hintId = createUniqueId();
  const [busy, setBusy] = createSignal(false);
  const [error, setError] = createSignal<{ cause: unknown } | null>(null);
  const answer = createAnswerView(error, busy);
  // The guard of the setting is `owner_only` (core-ipc 24.1): a connection
  // that is not the local owner's would only see its save refused.
  const owner = () =>
    props.core.terminalClient()?.welcome.principal.kind === "owner";

  const save = async (lines: number) => {
    setBusy(true);
    setError(null);
    try {
      await props.core.setTerminalHistory(props.project.id, lines);
      notice.say(text.historySaved);
    } catch (cause) {
      setError({ cause });
    } finally {
      setBusy(false);
    }
  };

  return (
    <section
      class="settings-section terminal-history"
      aria-labelledby={titleId}
      aria-busy={busy() ? "true" : undefined}
    >
      <h4 id={titleId}>{text.terminals}</h4>
      <div class="settings-group">
        <Show
          when={owner()}
          fallback={
            <div class="settings-row">
              <span class="settings-row-text">
                <span id={fieldId}>
                  {settingText("terminal_history_lines", "label")}
                </span>
                <span id={hintId} class="muted">
                  {text.historyHint(DEFAULT_HISTORY, MAX_HISTORY)}
                </span>
                <span class="muted">{text.historyOwnerOnly}</span>
              </span>
              <output
                class="settings-history-value"
                aria-labelledby={fieldId}
                aria-describedby={hintId}
              >
                {text.historyLines(props.lines)}
              </output>
            </div>
          }
        >
          <form
            class="settings-row settings-field"
            onSubmit={(event) => {
              event.preventDefault();
              const field = event.currentTarget.elements.namedItem("history");
              if (!(field instanceof HTMLInputElement)) return;
              const lines = field.valueAsNumber;
              // The browser has checked the bound; this keeps a stray value
              // from reaching the core.
              if (Number.isInteger(lines) && lines >= 0 && lines <= MAX_HISTORY)
                void save(lines);
            }}
          >
            <span class="settings-row-text">
              <label for={fieldId}>
                {settingText("terminal_history_lines", "label")}
              </label>
              <span id={hintId} class="muted">
                {text.historyHint(DEFAULT_HISTORY, MAX_HISTORY)}
              </span>
            </span>
            <span class="settings-field-control">
              <input
                id={fieldId}
                name="history"
                type="number"
                inputmode="numeric"
                min={0}
                max={MAX_HISTORY}
                step={1}
                required
                autocomplete="off"
                aria-describedby={hintId}
                value={props.lines}
              />
              <button type="submit" class="ov-button" disabled={busy()}>
                {text.historySave}
              </button>
            </span>
          </form>
        </Show>
      </div>
      <Show when={error()}>
        {(failure) => (
          <ErrorMessage error={failure().cause} place={answer.place} />
        )}
      </Show>
    </section>
  );
}
