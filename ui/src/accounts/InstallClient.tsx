// Installing a client the core did not find (accounts.md 2.7, S10-l): the offer
// with what will happen, the vendor's output while it runs, and the found
// client afterwards. The core runs the vendor's own installer; this file only
// says what that is, asks, and shows. No sign-in is part of it.
import { For, Show, createEffect, createSignal } from "solid-js";
import type { JSX } from "@solidjs/web";
import { ErrorMessage, createAction, createAnswerView } from "../core/parts";
import type { AccountActions, CoreActions } from "../data/projects-source";
import type {
  Common_AccountClient,
  Common_AccountClientInfo,
  Common_AccountInstall,
  Common_AccountInstallPlan,
} from "../ipc/wire.generated";
import { strings } from "../strings";
import { accountErrorText } from "./errors";

const text = strings.accounts.installClient;

function working(install: Common_AccountInstall | undefined): boolean {
  return (
    install?.state === "downloading" ||
    install?.state === "running" ||
    install?.state === "detecting"
  );
}

/** The core's own words for a failure, in the interface's language. */
function detailText(detail: string | null): string | null {
  if (!detail) return null;
  if (/^HTTP \d{3}$/.test(detail)) return detail;
  return text.details[detail] ?? null;
}

function failureText(install: Common_AccountInstall): string {
  const detail = detailText(install.failure_detail);
  switch (install.failure) {
    case "download_failed":
      return text.failed.download_failed(detail);
    case "spawn_failed":
      return text.failed.spawn_failed(detail);
    case "exit_nonzero":
      return text.failed.exit_nonzero(install.exit_code);
    case "timed_out":
      return text.failed.timed_out;
    default:
      return text.failed.not_found_after(
        strings.accounts.clients[install.client],
      );
  }
}

function Output(props: { install: Common_AccountInstall }) {
  let box: HTMLPreElement | undefined;
  // The newest lines stay in view while the installer runs.
  createEffect(
    () => props.install.output,
    () => {
      if (box) box.scrollTop = box.scrollHeight;
    },
  );
  return (
    <>
      <pre
        ref={(element) => (box = element)}
        class="accounts-install-output"
        tabindex="0"
        aria-label={text.output}
        translate="no"
      >
        {props.install.output || text.noOutput}
      </pre>
      <Show when={props.install.output_truncated}>
        <p class="muted">{text.outputCut}</p>
      </Show>
    </>
  );
}

function Offer(props: {
  plan: Common_AccountInstallPlan;
  name: string;
  running: boolean;
  error: unknown;
  onConfirm: () => void;
  onCancel: () => void;
}) {
  const answer = createAnswerView(
    () => props.error,
    () => props.running,
  );
  return (
    <div
      class="accounts-note accounts-install-offer"
      role="group"
      aria-label={text.offerTitle(props.name)}
    >
      <p>{text.fetch(props.plan.source_host)}</p>
      <p>
        <span class="muted">{text.command}: </span>
        <code translate="no">{props.plan.command}</code>
      </p>
      <Show when={props.plan.other_hosts.length > 0}>
        <p>{text.otherHosts(props.plan.other_hosts.join(", "))}</p>
      </Show>
      <p>{text.files}:</p>
      <ul class="accounts-install-files">
        <For each={props.plan.files}>
          {(file) => <li translate="no">{file}</li>}
        </For>
      </ul>
      <p>
        {props.plan.profile_edit === "shell_profile" &&
        props.plan.profile_files.length > 0
          ? text.profileFiles(props.plan.profile_files.join(", "))
          : text.profile[props.plan.profile_edit]}
      </p>
      <For each={props.plan.notes}>{(note) => <p>{text.notes[note]}</p>}</For>
      <p>{text.noSignIn}</p>
      <div class="accounts-install-actions">
        <button
          type="button"
          disabled={props.running}
          onClick={props.onConfirm}
        >
          {text.confirm}
        </button>
        <button
          type="button"
          class="quiet"
          disabled={props.running}
          onClick={props.onCancel}
        >
          {text.cancel}
        </button>
      </div>
      <Show when={props.error}>
        <ErrorMessage
          error={props.error}
          texts={(code, details) => accountErrorText(code, details, props.name)}
          place={answer.place}
        />
      </Show>
    </div>
  );
}

/**
 * One client's install: `button` goes in the client's head, `panel` under it.
 * The offer shows for a client that is not installed and has a plan; the
 * progress, the failure and the done line follow the core's latest install.
 */
export function createInstallClient(props: {
  core: CoreActions;
  actions: AccountActions;
  client: Common_AccountClient;
  name: string;
  info: Common_AccountClientInfo | null;
  /** The install finished well: look for the client again. */
  onChanged: () => void;
}) {
  const action = createAction(props.core);
  const [offering, setOffering] = createSignal(false);
  const [closed, setClosed] = createSignal<string | null>(null);
  const install = () => props.actions.installs().get(props.client);
  const plan = () => props.info?.install;
  const installed = () => props.info?.installed === true;

  // What the core remembers of an install this view did not see start, and again whenever the
  // cached installs were dropped (a new core instance, a journal that did not reach back).
  createEffect(
    () => props.actions.installsEpoch(),
    () => {
      void props.actions.readInstall(props.client).catch(() => undefined);
    },
  );
  createEffect(
    () => install()?.state,
    (state) => {
      if (state === "succeeded") props.onChanged();
    },
  );

  async function start() {
    const done = await action.run(async (track) => {
      await props.actions.install(props.client, track);
    });
    if (done) setOffering(false);
  }

  /** The record this view shows under the head, if any. */
  const shown = () => {
    const current = install();
    if (!current || closed() === current.install_id) return undefined;
    // A failure the owner has since cured by hand is not news.
    if (current.state === "failed" && installed()) return undefined;
    return current;
  };

  const button = (): JSX.Element => (
    <Show when={!installed() && plan() && !working(install()) && !offering()}>
      <button
        type="button"
        class="quiet"
        onClick={() => {
          action.clear();
          setOffering(true);
        }}
      >
        {text.button}
      </button>
    </Show>
  );

  const panel = (): JSX.Element => (
    <>
      <Show when={offering() ? plan() : undefined}>
        {(offer) => (
          <Offer
            plan={offer()}
            name={props.name}
            running={action.running()}
            error={action.error()}
            onConfirm={() => void start()}
            onCancel={() => setOffering(false)}
          />
        )}
      </Show>
      <Show when={!offering() ? shown() : undefined}>
        {(current) => (
          <div
            class="accounts-install-progress"
            role="group"
            aria-label={text.steps(props.name)}
          >
            <Show
              when={current().state === "succeeded"}
              fallback={
                <Show
                  when={current().state === "failed"}
                  fallback={
                    <p class="core-progress" role="status">
                      {(() => {
                        const state = current().state;
                        return state === "detecting"
                          ? text.state.detecting(props.name)
                          : text.state[state];
                      })()}
                    </p>
                  }
                >
                  <p class="accounts-warning" role="alert">
                    {failureText(current())}
                  </p>
                </Show>
              }
            >
              <p role="status">
                {text.done(current().program ?? "", current().version)}
              </p>
              <p class="muted">{text.doneNote(props.name)}</p>
            </Show>
            <Show when={current().state !== "succeeded"}>
              <Output install={current()} />
            </Show>
            <Show when={current().state === "succeeded" && current().output}>
              <details>
                <summary>{text.output}</summary>
                <Output install={current()} />
              </details>
            </Show>
            <Show when={!working(current())}>
              <div class="accounts-install-actions">
                <button
                  type="button"
                  class="quiet"
                  onClick={() => setClosed(current().install_id)}
                >
                  {text.close}
                </button>
              </div>
            </Show>
          </div>
        )}
      </Show>
    </>
  );

  return { button, panel };
}
