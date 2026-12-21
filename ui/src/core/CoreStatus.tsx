// The core's connection, in the header: shown only while the real source is
// not live, with the error and a way to try again at once, and while live
// when the core is from another build than the window (ADE-10r).
import { Match, Show, Switch } from "solid-js";
import type { BuildCheck, CoreActions } from "../data/projects-source";
import { strings } from "../strings";
import { ErrorMessage, useCore } from "./parts";

const text = strings.core;

export function CoreStatus() {
  const core = useCore();
  return (
    <Show when={core}>
      {(actions) => (
        <Switch>
          <Match when={actions().restart().step === "restarting"}>
            <p class="core-status" role="status" data-core="restarting">
              {text.build.restarting}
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
          <Match
            when={(() => {
              const connection = actions().connection();
              return connection.state === "failed" ? connection : null;
            })()}
          >
            {(failed) => (
              <div class="core-status" data-core="failed">
                <p>{text.failed(Math.round(failed().retryInMs / 1000))}</p>
                <ErrorMessage error={failed().error} />
                <button type="button" onClick={() => actions().retry()}>
                  {text.retry}
                </button>
              </div>
            )}
          </Match>
          <Match when={actions().buildCheck()}>
            {(check) => <BuildNotice core={actions()} check={check()} />}
          </Match>
        </Switch>
      )}
    </Show>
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
    if (connection.state === "connecting")
      return { text: text.system.connecting, tone: "muted" };
    if (connection.state === "failed")
      return { text: text.system.failed, tone: "danger" };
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
