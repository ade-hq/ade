// Pieces the real source's controls share: an action's state while the core
// works on it, and its error in Russian.
import { For, Show, createEffect, useContext } from "solid-js";
import type { JSX } from "@solidjs/web";
import {
  ProjectsSourceContext,
  connectionProblem,
  type CoreActions,
} from "../data/projects-source";
import { CoreError } from "../ipc/client";
import { followInApp } from "../shell/section-list";
import { strings } from "../strings";
import type { Action } from "./action";
import { describeError, type ErrorTexts } from "./errors";
import { heldText, holdsHref } from "./holds";
import "./core.css";

export { createAction, type Action } from "./action";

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
 * phone's page does when it comes back from the background (ADE-651), once the
 * values read last no longer stand (ADE-658, `terminalClient`). Before the
 * first snapshot nothing is shown that could be old, and nobody is away.
 */
export function useAway(): () => boolean {
  const core = useCore();
  const cut = useCut();
  return () =>
    cut() ||
    Boolean(
      core?.connection().state === "connecting" &&
      core.cachedProjects() !== null &&
      !core.terminalClient(),
    );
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
}) {
  const described = () => describeError(props.error, props.plain, props.texts);
  return (
    <div class="core-error" role="alert">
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

/**
 * Below the button: why its press started nothing. It comes into view at each such press
 * (`presses` counts them), or the app would seem to hang.
 */
export function PressNote(props: {
  id?: string;
  presses: number;
  children: JSX.Element;
}) {
  let note: HTMLParagraphElement | undefined;
  createEffect(
    () => props.presses,
    () => note?.scrollIntoView({ block: "nearest" }),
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
