// The core's connection, in the header: shown only while the real source is
// not live, with the error and a way to try again at once, and while live
// when the core is from another build than the window (ADE-10r).
import { isTauri } from "@tauri-apps/api/core";
import { Match, Show, Switch } from "solid-js";
import {
  connectionProblem,
  takesOver,
  type BuildCheck,
  type CoreActions,
} from "../data/projects-source";
import { startReason, type StartCause } from "../data/start-reason";
import { strings } from "../strings";
import { clientNames } from "../terminal/agents";
import { ErrorMessage, useCore } from "./parts";

const text = strings.core;

/** What happened and what to do about it, for where the page is shown. */
function reasonWords(cause: StartCause): readonly string[] {
  if (isTauri()) return text.noCore.desktop[cause];
  const words: Partial<Record<StartCause, readonly string[]>> =
    text.noCore.browser;
  return words[cause] ?? text.noCore.browser.unknown;
}

export function CoreStatus() {
  const core = useCore();
  const restartWords = (actions: CoreActions) => {
    const status = actions.shutdownReady();
    if (!status) return text.build.restarting;
    const client = Object.entries(clientNames).find(
      ([id]) => id === status.held_client,
    )?.[1];
    return client
      ? text.build.waitingForSignIn(client)
      : text.build.waitingForExit;
  };
  return (
    <Show when={core}>
      {(actions) => (
        <Switch>
          <Match when={actions().restart().step === "restarting"}>
            <p class="core-status" role="status" data-core="restarting">
              {restartWords(actions())}
            </p>
          </Match>
          <Match
            when={(() => {
              const restart = actions().restart();
              return restart.step === "failed" ? restart : null;
            })()}
          >
            {(failed) => (
              <div class="core-status" data-core="restart-failed">
                <p>{text.build.failed}</p>
                <ErrorMessage error={failed().error} />
                <Show when={actions().startupStore()?.core !== "degraded"}>
                  <button
                    type="button"
                    onClick={() => actions().dismissRestart()}
                  >
                    {text.build.reconnect}
                  </button>
                </Show>
              </div>
            )}
          </Match>
          <Match when={takesOver(actions().connection())}>
            {(takeOver) => (
              <div class="core-status" data-core="elsewhere">
                <p role="status">{text.elsewhere.line}</p>
                <button type="button" onClick={() => takeOver()()}>
                  {text.elsewhere.take}
                </button>
              </div>
            )}
          </Match>
          <Match
            when={
              // A core that answers has its own screen while it starts.
              !actions().startupStore() &&
              connectionProblem(actions().connection())
            }
          >
            {(problem) => (
              <NoCore
                error={problem().error}
                retryInMs={problem().retryInMs}
                retry={() => actions().retry()}
              />
            )}
          </Match>
          <Match when={actions().waitingForPreviousCore()}>
            <div
              class="core-status"
              role="status"
              data-core="waiting-for-previous"
            >
              <p>{text.waitingForPreviousCore[0]}</p>
              <p>{text.waitingForPreviousCore[1]}</p>
            </div>
          </Match>
          <Match
            when={
              actions().connection().state === "connecting" &&
              !actions().startupStore()
            }
          >
            <p class="core-status" role="status" data-core="connecting">
              {text.connecting}
            </p>
          </Match>
          <Match when={actions().buildCheck()}>
            {(check) => <BuildNotice core={actions()} check={check()} />}
          </Match>
        </Switch>
      )}
    </Show>
  );
}

/**
 * Why there is no core. It stays as it is while the next try runs (ADE-507):
 * only the quiet line beside the button changes, and it announces nothing.
 */
function NoCore(props: {
  error: unknown;
  /** Null while a try runs. */
  retryInMs: number | null;
  retry: () => void;
}) {
  const reason = () => startReason(props.error);
  const words = () => reasonWords(reason().cause);
  return (
    <div
      class="core-status"
      data-core="failed"
      data-cause={reason().cause}
      data-trying={props.retryInMs === null ? "" : undefined}
    >
      <div class="core-problem" role="alert">
        <p class="core-problem-what">{words()[0]}</p>
        <p>{words()[1]}</p>
      </div>
      <p class="core-error-detail core-problem-detail" translate="no">
        {reason().detail}
      </p>
      <button type="button" onClick={() => props.retry()}>
        {text.retry}
      </button>
      <p class="core-problem-try">
        {props.retryInMs === null
          ? text.trying
          : text.nextTry(Math.round(props.retryInMs / 1000))}
      </p>
    </div>
  );
}

/** The window and the running core come from different builds. */
function BuildNotice(props: { core: CoreActions; check: BuildCheck }) {
  return (
    <div class="core-status" data-core="other-build" role="status">
      <p>{text.build.other}</p>
      <p class="core-build-ids" translate="no">
        {text.build.builds(props.check.own, props.check.core)}
      </p>
      <Switch>
        <Match when={props.check.remedy === "development"}>
          <p>{text.build.development}</p>
        </Match>
        <Match when={props.check.remedy === "reopen"}>
          <p>{text.build.reopen}</p>
        </Match>
        <Match
          when={(() => {
            const restart = props.core.restart();
            return restart.step === "confirm" ? restart : null;
          })()}
        >
          {(confirm) => (
            <div class="core-build-confirm" role="alert">
              <p>{text.build.confirm(confirm().running)}</p>
              <button
                type="button"
                onClick={() => void props.core.confirmRestart()}
              >
                {text.build.confirmRestart}
              </button>
              <button type="button" onClick={() => props.core.cancelRestart()}>
                {text.build.cancel}
              </button>
            </div>
          )}
        </Match>
        <Match when={props.core.restart().step === "counting"}>
          <p>{text.build.counting}</p>
        </Match>
        <Match when={true}>
          <button
            type="button"
            onClick={() => void props.core.requestRestart()}
          >
            {text.build.restart}
          </button>
        </Match>
      </Switch>
    </div>
  );
}

type Tone = "ok" | "warn" | "danger" | "muted";

/**
 * The state of the core in the sections footer, in place of the demo's
 * «Система: в норме»: the connection first, then the core's own state.
 */
export function CoreSystemState(props: { core: CoreActions }) {
  const shown = (): { text: string; tone: Tone } => {
    const startup = props.core.startupStore();
    if (startup)
      return {
        text: text.system[startup.core],
        tone: startup.core === "degraded" ? "warn" : "muted",
      };
    const connection = props.core.connection();
    if (takesOver(connection))
      return { text: text.system.elsewhere, tone: "muted" };
    if (connectionProblem(connection))
      return { text: text.system.failed, tone: "danger" };
    if (connection.state === "connecting")
      return { text: text.system.connecting, tone: "muted" };
    const state = props.core.coreState() ?? "starting";
    const tone: Tone =
      state === "ready" ? "ok" : state === "degraded" ? "warn" : "muted";
    return { text: text.system[state], tone };
  };
  return (
    <p class="system-state" data-tone={shown().tone} role="status">
      <span class="state-dot" aria-hidden="true" />
      {shown().text}
    </p>
  );
}
