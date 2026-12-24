// Pieces the real source's controls share: an action's state while the core
// works on it, and its error in Russian.
import {
  For,
  Show,
  createEffect,
  createSignal,
  onCleanup,
  untrack,
  useContext,
  type Accessor,
} from "solid-js";
import type { JSX } from "@solidjs/web";
import { arrivalTicket } from "../actions/arrival";
import {
  ProjectsSourceContext,
  connectionProblem,
  type CoreActions,
} from "../data/projects-source";
import { CoreError } from "../ipc/client";
import { followInApp } from "../shell/section-list";
import { strings } from "../strings";
import { describeError, type ErrorTexts } from "./errors";
import { heldText, holdsHref } from "./holds";
import "./core.css";

export function PathSegments(props: { path: string }) {
  return (
    <For each={props.path.match(/[^/\\]*[/\\]|[^/\\]+/g)}>
      {(segment) => (
        <>
          <span>{segment}</span>
          <wbr />
        </>
      )}
    </For>
  );
}

/** The core's actions; undefined on the demo source. */
export function useCore(): CoreActions | undefined {
  return useContext(ProjectsSourceContext).core;
}

/** The connection was cut, or never came, and the cause is known. */
export function useCut(): () => boolean {
  const core = useCore();
  return () => Boolean(core && connectionProblem(core.connection()));
}

/**
 * No core answers (ADE-549): what runs and who does what is unknown. That holds
 * too while a page that was connected connects anew without a cause, as a
 * phone's page does when it comes back from the background (ADE-651). Before
 * the first snapshot nothing is shown that could be old, and nobody is away.
 */
export function useAway(): () => boolean {
  const core = useCore();
  const cut = useCut();
  return () =>
    cut() ||
    Boolean(
      core?.connection().state === "connecting" &&
      core.cachedProjects() !== null,
    );
}

export interface Action {
  running: Accessor<boolean>;
  error: Accessor<unknown>;
  /** The phase the core recorded for the running operation. */
  phase: Accessor<string | null>;
  /** Runs `work`; false when it failed, and the error stays on screen. */
  run(
    work: (track: (opId: string) => void) => Promise<unknown>,
  ): Promise<boolean>;
  clear(): void;
  /**
   * Leaves the running work to finish unseen: its end, its error and its
   * phase no longer show, so another run can start (ADE-266 review B11).
   */
  abandon(): void;
}

export function createAction(core: CoreActions | undefined): Action {
  const [opId, setOpId] = createSignal<string | null>(null);
  const [running, setRunning] = createSignal(false);
  const [error, setError] = createSignal<{ cause: unknown } | null>(null);
  // A run started before the last `abandon` no longer touches the state.
  let generation = 0;
  return {
    running,
    error: () => error()?.cause ?? null,
    phase: () => {
      const id = opId();
      return id ? (core?.phase(id) ?? null) : null;
    },
    async run(work) {
      const mine = generation;
      // A request a palette action started holds its ticket until the
      // reply, however long that takes (arrival.ts, review B37).
      const release = arrivalTicket()?.hold();
      setRunning(true);
      setError(null);
      setOpId(null);
      try {
        await work((id) => {
          if (mine === generation) setOpId(id);
        });
        return true;
      } catch (cause) {
        if (mine === generation) setError({ cause });
        return false;
      } finally {
        if (mine === generation) setRunning(false);
        release?.();
      }
    },
    clear: () => setError(null),
    abandon() {
      generation += 1;
      setRunning(false);
      setOpId(null);
    },
  };
}

/** «Снять паузу»: opens the accounts on hold. */
export function LiftHoldLink() {
  return (
    <a href={holdsHref()} onClick={(event) => followInApp(event, holdsHref())}>
      {strings.core.pickPolicy.lift}
    </a>
  );
}

const refusedByHold = (error: unknown) =>
  error instanceof CoreError &&
  heldText(error.code, error.payload.details) !== undefined;

export function ErrorMessage(props: {
  error: unknown;
  plain?: boolean;
  texts?: ErrorTexts;
  /**
   * The line in the user's words only, without the code and the core's own
   * message under it.
   */
  lineOnly?: boolean;
  /** What the refusal left as it was, on a line of its own. */
  note?: string;
  /** Where the answer to a press stands: `place` of its createAnswerView. */
  place?: AnswerView["place"];
}) {
  const described = () => describeError(props.error, props.plain, props.texts);
  return (
    <div
      class="core-error press-answer"
      role="alert"
      ref={(element) => props.place?.(element)}
    >
      <p>{described().text}</p>
      <Show when={refusedByHold(props.error)}>
        <p>
          <LiftHoldLink />
        </p>
      </Show>
      <Show when={props.note}>{(note) => <p>{note()}</p>}</Show>
      <Show when={!props.lineOnly && described().detail}>
        {(detail) => (
          <p class="core-error-detail" translate="no">
            {detail()}
          </p>
        )}
      </Show>
    </div>
  );
}

/**
 * «Создаём worktree, этап: …» while the action runs. The line ends in its own
 * ellipsis, so one in `what` is dropped.
 */
export function Progress(props: { action: Action; what: string }) {
  return (
    <Show when={props.action.running()}>
      <p class="core-progress" role="status">
        {strings.core.working(
          props.what.replace(/…$/, ""),
          props.action.phase(),
        )}
      </p>
    </Show>
  );
}

const bringIntoView = (element: HTMLElement | undefined) =>
  element?.scrollIntoView({ block: "nearest" });

const settleMs = 5_000;

/** Runs `then` at the person's next move; the returned function stops waiting for it. */
function onNextMove(then: () => void) {
  const moves = new AbortController();
  const moved = () => {
    moves.abort();
    then();
  };
  for (const move of ["pointerdown", "wheel", "touchmove", "keydown"])
    document.addEventListener(move, moved, {
      capture: true,
      passive: true,
      signal: moves.signal,
    });
  return () => moves.abort();
}

/**
 * Brings the answer into view and holds it there while the page settles: a button of the answer
 * can load after its words, and a list above it can be read again. The person's next move ends it.
 * Each frame asks anew, which moves nothing while the answer is in view. An IntersectionObserver
 * would not do: WebKit reports no change from partly visible to gone.
 */
function keepInView(element: HTMLElement) {
  let frame = 0;
  const show = () => {
    bringIntoView(element);
    frame = requestAnimationFrame(show);
  };
  show();
  const stop = () => {
    cancelAnimationFrame(frame);
    clearTimeout(timer);
    forget();
  };
  const timer = setTimeout(stop, settleMs);
  const forget = onNextMove(stop);
  return stop;
}

/**
 * The answer to a press comes into view when it is drawn: past a phone's edge it would be missed,
 * and the app would seem to hang. The focus stays where it is. An answer that nobody pressed for
 * here moves nothing, nor does one that already stood on the page. A person who has moved on
 * since the press is brought to the answer once and is not held there.
 *
 * Each run of the action counts as a press. Where controls elsewhere run it as well, the view is
 * `marked`: only `pressed` counts. A run that ends well ends its press, so that a later refusal is
 * not taken for its answer. `error` says how the run ended where the answer is drawn later than
 * that: a form holds what it shows while a finger is down.
 * The answer stands right under what was pressed. Where several controls share one, `pressed`
 * takes the name of the control, and the place that draws the answer asks `at` for it.
 */
export function createAnswerView(
  answer: () => unknown,
  running: () => boolean,
  {
    marked = false,
    error = answer,
  }: { marked?: boolean; error?: () => unknown } = {},
) {
  /** The press that has no answer yet. */
  let press: { moved: boolean } | undefined;
  let forget = () => {};
  let place: HTMLElement | undefined;
  const [control, setControl] = createSignal<string>();
  const listen = () => {
    forget();
    const made = { moved: false };
    press = made;
    forget = onNextMove(() => {
      made.moved = true;
    });
  };
  onCleanup(() => forget());
  createEffect(running, (now) => {
    if (now) {
      if (!marked) listen();
    } else if (press && !untrack(error)) {
      press = undefined;
      forget();
      setControl(undefined);
    }
  });
  createEffect(answer, (shown) => {
    if (!shown) return;
    if (!press) {
      // Nobody pressed for this one, so it is not the last control's.
      setControl(undefined);
      return;
    }
    const { moved } = press;
    press = undefined;
    forget();
    if (!place) return;
    if (!moved) return keepInView(place);
    bringIntoView(place);
  });
  return {
    /** Call it when the form is sent, or the control `name` is pressed. */
    pressed: (name?: string) => {
      listen();
      setControl(name);
    },
    /** Whether the last press was of the control `name`; without one, of an unnamed control. */
    at: (name?: string) => control() === name,
    /** The `onClick` of that box: its buttons send the form again, its links do not. */
    again: (event: MouseEvent) => {
      if (event.target instanceof Element && event.target.closest("button"))
        listen();
    },
    /** The `ref` of the box that draws the answer; its class is `press-answer`. */
    place: (element: HTMLElement) => {
      place = element;
    },
  };
}

export type AnswerView = ReturnType<typeof createAnswerView>;

/**
 * The error of an action that only presses run, as the answer to the last of them. An action that
 * also reads by itself takes createAnswerView, and says which runs were pressed for.
 */
export function ActionError(props: {
  action: Action;
  plain?: boolean;
  texts?: ErrorTexts;
  lineOnly?: boolean;
}) {
  const answer = createAnswerView(
    () => props.action.error(),
    () => props.action.running(),
  );
  return (
    <Show when={props.action.error()}>
      {(error) => (
        <ErrorMessage
          error={error()}
          plain={props.plain}
          texts={props.texts}
          lineOnly={props.lineOnly}
          place={answer.place}
        />
      )}
    </Show>
  );
}

/**
 * Below the button: why its press started nothing. It comes into view at each such press
 * (`presses` counts them), as an answer does.
 */
export function PressNote(props: {
  id?: string;
  presses: number;
  children: JSX.Element;
}) {
  let note: HTMLParagraphElement | undefined;
  createEffect(
    () => props.presses,
    () => bringIntoView(note),
  );
  return (
    <p
      id={props.id}
      ref={(element) => (note = element)}
      class="muted press-note"
      role="status"
    >
      {props.children}
    </p>
  );
}
