// «Строгость задачи»: the step that counts for a task and where it comes
// from, and the picker of its own step (docs/contracts/strictness.md 4). A
// choice is previewed with the checks of the branch and set by «Применить».
import { Show, createEffect, createSignal } from "solid-js";
import { ErrorMessage, createAnswerView, useAway } from "../core/parts";
import { Dropdown } from "../shell/Dropdown";
import { useNotice } from "../shell/notice";
import { strings } from "../strings";
import type { TeamSession } from "./session";
import { TaskPart } from "./TaskParts";
import {
  choiceLabel,
  choiceLine,
  choiceOf,
  choiceOptions,
  destinationLine,
  losesData,
  sourceLine,
  stepLabel,
  type PickerChoice,
  type TaskStrictness,
} from "./task-strictness";
import type { Task } from "./team-source";

const text = strings.team.task.strictness;

export function TaskStrictnessPart(props: {
  phone: boolean;
  session: TeamSession;
  task: Task;
  held: TaskStrictness;
  /** The page may change the task. */
  active: boolean;
}) {
  const notice = useNotice();
  const away = useAway();
  const [picked, setPicked] = createSignal<PickerChoice>();
  // The choice the core took; the task is read again a moment later.
  const [applied, setApplied] = createSignal<PickerChoice>();
  const [busy, setBusy] = createSignal(false);
  const [error, setError] = createSignal<{ cause: unknown } | null>(null);
  const answer = createAnswerView(error, busy);
  const counts = () => props.held.counts;
  const stored = (): PickerChoice => {
    const held = counts();
    return held?.source === "task" && held.step !== "own"
      ? held.step
      : "inherit";
  };
  // What was applied here stands until the core's word catches up with it.
  // Any stored step that comes after is the newer word, also another one set
  // on the phone meanwhile, so what was applied here goes. A choice picked
  // since and not applied is the person's and stays.
  createEffect(stored, (now, before) => {
    if (before === undefined || now === before || applied() === undefined)
      return;
    if (picked() === applied()) setPicked(undefined);
    setApplied(undefined);
  });
  const picker = () =>
    props.active && props.session.setTaskStrictness
      ? props.held.picker
      : undefined;
  const shown = () => picked() ?? stored();
  const pending = () =>
    picked() !== undefined && picked() !== stored() && picked() !== applied();
  const now = () => {
    const held = counts();
    return held
      ? `${stepLabel(held.step)} · ${sourceLine(held.source)}`
      : text.none;
  };
  const apply = async () => {
    const choice = picked();
    const offered = picker();
    if (choice === undefined || !offered || !pending()) return;
    const named = choiceOf(offered, choice);
    answer.pressed("apply");
    setBusy(true);
    setError(null);
    try {
      await props.session.setTaskStrictness?.(
        props.task.id,
        choice === "inherit" ? null : choice,
      );
      if (named) notice.say(text.said(props.task.id, choiceLabel(named)));
      setApplied(choice);
    } catch (cause) {
      setError({ cause });
    } finally {
      setBusy(false);
    }
  };
  return (
    <TaskPart
      phone={props.phone}
      class="task-strictness"
      title={text.title}
      summary={now()}
      open={false}
    >
      <p class="task-strictness-now">{now()}</p>
      <Show
        when={
          !pending() &&
          destinationLine(
            props.held.picker?.destination,
            props.held.destinationChecks,
          )
        }
      >
        {(line) => <p class="task-strictness-destination">{line()}</p>}
      </Show>
      <Show when={picker()}>
        {(offered) => (
          <>
            <Dropdown<PickerChoice>
              class="task-strictness-steps"
              label={text.title}
              value={shown()}
              options={choiceOptions(offered(), strings.core.oneMaker.refused)}
              disabled={away()}
              busy={busy()}
              onChange={(choice) => {
                setError(null);
                setApplied(undefined);
                setPicked(choice);
              }}
            />
            <Show when={pending() && choiceOf(offered(), shown())}>
              {(choice) => (
                <div class="task-strictness-preview">
                  <Show when={losesData(choice())}>
                    <p class="task-strictness-loose">
                      {strings.overview.strictness.loose}
                    </p>
                  </Show>
                  <p>{choiceLine(choice())}</p>
                  <Show
                    when={destinationLine(
                      offered().destination,
                      choice().destination_checks,
                    )}
                  >
                    {(line) => (
                      <p class="task-strictness-destination">{line()}</p>
                    )}
                  </Show>
                  <div class="task-strictness-actions">
                    <button
                      type="button"
                      class="quiet"
                      disabled={busy()}
                      onClick={() => {
                        setError(null);
                        setPicked(undefined);
                      }}
                    >
                      {text.cancel}
                    </button>
                    <button
                      type="button"
                      class="primary"
                      disabled={busy() || away()}
                      onClick={() => void apply()}
                    >
                      {text.apply}
                    </button>
                  </div>
                </div>
              )}
            </Show>
          </>
        )}
      </Show>
      <Show when={answer.at("apply") && error()}>
        {(failure) => (
          <ErrorMessage error={failure().cause} place={answer.place} />
        )}
      </Show>
    </TaskPart>
  );
}
