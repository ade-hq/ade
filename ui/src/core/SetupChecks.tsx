import { isTauri } from "@tauri-apps/api/core";
import type { JSX } from "@solidjs/web";
import { For, Show, createSignal, createUniqueId, onCleanup } from "solid-js";
import type { CoreActions } from "../data/projects-source";
import type { CoreClient } from "../ipc/client";
import { followInApp, settingsHref } from "../shell/section-list";
import { language } from "../strings";
import { clientNames } from "../terminal/agents";
import { setupCopy } from "./setup-checks-copy";
import {
  canRefreshSetup,
  setupPlatform,
  setupReads,
  type FoundProgram,
  type SetupGitResult,
  type SetupResult,
} from "./setup-checks";
import "./setup-checks.css";

const copy = () => setupCopy[language()];
type Result = SetupGitResult | "checking";
type Results = {
  git: Result;
  clients: SetupResult | "checking";
  accounts: SetupResult | "checking";
};
const checking: Results = {
  git: "checking",
  clients: "checking",
  accounts: "checking",
};

function CheckRow(props: {
  label: string;
  result: Result;
  children?: JSX.Element;
}) {
  return (
    <li class="setup-check-row">
      <div class="setup-check-line">
        <strong>{props.label}</strong>
        <span data-setup-result={props.result}>
          {copy().state[props.result]}
        </span>
      </div>
      {props.children}
    </li>
  );
}

export function SetupChecks(props: { core: CoreActions; onSkip: () => void }) {
  const titleId = createUniqueId();
  const refreshHelpId = createUniqueId();
  const desktop = isTauri();
  const client = () => props.core.terminalClient();
  const localDesktop = () =>
    desktop && client()?.welcome.principal.kind === "owner";
  const platform = () =>
    localDesktop() ? setupPlatform(navigator.userAgent) : "other";
  const [run, setRun] = createSignal<{
    client: CoreClient;
    refresh: boolean;
    results: Results;
    programs: FoundProgram[];
  }>();
  let generation = 0;
  onCleanup(() => {
    generation += 1;
  });

  function check(refresh: boolean) {
    const connected = client();
    if (!connected || (refresh ? !refreshOffered() || refreshing() : pending()))
      return;
    const mine = ++generation;
    setRun({ client: connected, refresh, results: checking, programs: [] });
    const current = () => mine === generation && client() === connected;
    const reads = setupReads(connected, platform(), desktop, refresh, current);

    function publish<K extends keyof Results>(
      key: K,
      read: Promise<Results[K]>,
    ) {
      void read.then((result) => {
        if (!current()) return;
        setRun((previous) =>
          previous
            ? { ...previous, results: { ...previous.results, [key]: result } }
            : previous,
        );
      });
    }

    publish("git", reads.git);
    publish("clients", reads.clients);
    publish("accounts", reads.accounts);
    void reads.programs.then((programs) => {
      if (current())
        setRun((previous) => (previous ? { ...previous, programs } : previous));
    });
  }

  const liveRun = () => {
    const checked = run();
    return checked?.client === client() ? checked : undefined;
  };
  const refreshOffered = () => {
    const connected = client();
    const checked = liveRun();
    return Boolean(
      checked &&
      (checked.refresh || checked.results.git !== "checking") &&
      connected &&
      canRefreshSetup(connected, desktop),
    );
  };
  const pending = () => {
    const checked = liveRun();
    return checked
      ? Object.values(checked.results).includes("checking")
      : false;
  };
  const refreshing = () => liveRun()?.refresh && pending();
  const needsWindowsHelp = (result: Result) =>
    platform() === "windows" &&
    (result === "unavailable" || (result === "unknown" && liveRun()?.refresh));
  // On Windows PATH can hold several copies of a client, so the picked one is
  // named. One that cannot start is named wherever the core reports it.
  const programs = () =>
    (liveRun()?.programs ?? []).filter(
      ({ starts }) => !starts || platform() === "windows",
    );
  const accountsHref = () => settingsHref("accounts");

  return (
    <section class="setup-checks" aria-labelledby={titleId}>
      <h3 id={titleId}>{copy().title}</h3>
      <Show when={!client()}>
        <p class="muted" role="status">
          {copy().disconnected}
        </p>
      </Show>
      <div class="setup-check-actions">
        <button
          type="button"
          disabled={!client()}
          aria-disabled={pending() ? "true" : undefined}
          onClick={() => check(false)}
        >
          {run() ? copy().recheck : copy().check}
        </button>
        <button
          type="button"
          class="quiet"
          onClick={() => {
            generation += 1;
            props.onSkip();
          }}
        >
          {copy().skip}
        </button>
      </div>
      <Show when={liveRun()?.results}>
        {(state) => (
          <ul class="setup-check-results" aria-live="polite">
            <CheckRow label={copy().git} result={state().git}>
              <Show
                when={
                  state().git === "missing" ||
                  state().git === "reportedUnavailable"
                }
              >
                <p class="muted">{copy().gitHelp[platform()]}</p>
              </Show>
              <Show
                when={state().git === "reportedUnavailable" && localDesktop()}
              >
                <Show when={!refreshOffered()}>
                  <p class="muted">{copy().restartCore}</p>
                </Show>
              </Show>
              <Show when={state().git === "unknown" && liveRun()?.refresh}>
                <p class="muted">{copy().refreshUnconfirmed}</p>
              </Show>
              <Show
                when={
                  localDesktop() &&
                  (state().git === "unavailable" ||
                    needsWindowsHelp(state().git))
                }
              >
                <p class="muted">
                  {platform() === "windows" && state().git === "unavailable"
                    ? copy().windowsHelp + " "
                    : ""}
                  {copy().gitHelp[platform()]}
                </p>
              </Show>
            </CheckRow>
            <CheckRow label={copy().clients} result={state().clients}>
              <For each={programs()}>
                {(program) => (
                  <>
                    <p class="muted">
                      {clientNames[program.client]}:{" "}
                      <code class="setup-check-path">{program.path}</code>
                    </p>
                    <Show when={!program.starts}>
                      <p class="muted">{copy().clientCannotStart}</p>
                    </Show>
                  </>
                )}
              </For>
              <Show
                when={
                  state().clients === "missing" &&
                  programs().every(({ starts }) => starts)
                }
              >
                <p class="muted">{copy().clientHelp[platform()]}</p>
              </Show>
              <Show when={needsWindowsHelp(state().clients)}>
                <p class="muted">
                  {state().clients === "unavailable"
                    ? copy().windowsHelp + " "
                    : ""}
                  {copy().clientHelp.windows}
                </p>
              </Show>
            </CheckRow>
            <CheckRow label={copy().accounts} result={state().accounts}>
              <Show when={state().accounts === "missing"}>
                <p class="muted">{copy().accountsHelp}</p>
                <a
                  href={accountsHref()}
                  onClick={(event) => followInApp(event, accountsHref())}
                >
                  {copy().accountsLink}
                </a>
              </Show>
            </CheckRow>
            <Show
              when={
                !localDesktop() &&
                Object.values(state()).includes("unavailable")
              }
            >
              <li class="setup-check-row">
                <p class="muted">{copy().desktopHelp}</p>
              </li>
            </Show>
          </ul>
        )}
      </Show>
      <Show when={refreshOffered()}>
        <p class="muted" id={refreshHelpId}>
          {copy().refreshHelp}
        </p>
        <div class="setup-check-actions">
          <button
            type="button"
            aria-disabled={refreshing() ? "true" : undefined}
            aria-describedby={refreshHelpId}
            onClick={() => check(true)}
          >
            {copy().refresh}
          </button>
        </div>
      </Show>
    </section>
  );
}
