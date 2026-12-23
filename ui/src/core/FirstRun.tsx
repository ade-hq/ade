// The first-run hint: when the window opens on an empty registry, the Git
// repositories directly under the projects folder, each with «Добавить».
// It stays for the session until the owner hides it or nothing is left.
import {
  Errored,
  For,
  Loading,
  Show,
  createEffect,
  createMemo,
  createSignal,
  createUniqueId,
} from "solid-js";
import type { JSX } from "@solidjs/web";
import { isTauri } from "@tauri-apps/api/core";
import type { CoreActions, Project, Repository } from "../data/projects-source";
import { followInApp, settingsHref } from "../shell/section-list";
import { strings } from "../strings";
import {
  ErrorMessage,
  PathSegments,
  Progress,
  createAction,
  useCore,
} from "./parts";
import { SetupChecks } from "./SetupChecks";

const text = strings.core.firstRun;

function registered(projects: readonly Project[], repository: Repository) {
  return projects.some(
    (project) =>
      project.path === repository.path ||
      project.canonical_path === repository.path,
  );
}

function Candidate(props: { core: CoreActions; repository: Repository }) {
  const action = createAction(props.core);
  return (
    <li class="candidate" data-repository={props.repository.name}>
      <span class="candidate-text">
        <span class="candidate-name" translate="no">
          {props.repository.name}
        </span>
        <span class="path" translate="no">
          <PathSegments path={props.repository.path} />
        </span>
      </span>
      <button
        type="button"
        aria-label={text.addLabel(props.repository.name)}
        disabled={action.running()}
        onClick={() =>
          void action.run((track) =>
            props.core.registerProject(props.repository.path, track),
          )
        }
      >
        {text.add}
      </button>
      <Progress action={action} what={text.adding} />
      <Show when={action.error()}>
        {(error) => <ErrorMessage error={error()} />}
      </Show>
    </li>
  );
}

function Candidates(props: {
  core: CoreActions;
  root: string;
  projects: readonly Project[];
  /** Every repository found is in the list now: the hint has done its job. */
  onDone?: () => void;
  introduction?: JSX.Element;
  children?: JSX.Element;
}) {
  const found = createMemo(() => props.core.listRepositories());
  const left = createMemo(() =>
    found().filter((repository) => !registered(props.projects, repository)),
  );
  createEffect(
    () => found().length > 0 && left().length === 0,
    (done) => {
      if (done) props.onDone?.();
    },
  );
  return (
    <>
      <Show when={left().length > 0}>{props.introduction}</Show>
      {props.children}
      <Show
        when={left().length > 0}
        fallback={
          <p class="muted">
            {found().length > 0
              ? text.allAdded
              : props.core.creation()
                ? text.noneWizard(props.root)
                : text.none(props.root)}
          </p>
        }
      >
        <ul class="candidates">
          <For each={left()}>
            {(repository) => (
              <Candidate core={props.core} repository={repository} />
            )}
          </For>
        </ul>
      </Show>
    </>
  );
}

export function RepositoryDiscovery(props: {
  core: CoreActions;
  root: string;
  projects: readonly Project[];
  onDone?: () => void;
  offerSettings?: boolean;
  introduction?: JSX.Element;
  children?: JSX.Element;
}) {
  return (
    <Errored
      fallback={() => (
        <div class="core-error repository-scan-error">
          <p role="alert">{text.readFailed(props.root)}</p>
          <Show when={props.offerSettings}>
            <button
              type="button"
              onClick={(event) => followInApp(event, settingsHref("folder"))}
            >
              {text.openSettings}
            </button>
          </Show>
        </div>
      )}
    >
      <Loading
        fallback={
          <p class="muted" role="status">
            {text.loading}
          </p>
        }
      >
        <Candidates {...props} />
      </Loading>
    </Errored>
  );
}

const rootHintKey = "ade.ui.projects-root-hint.v1";
const setupSkipKey = "ade.ui.setup-checks-skipped.v1";
let rootHintShown = false;
let setupSkipped = false;

function skippedSetup() {
  try {
    return setupSkipped || sessionStorage.getItem(setupSkipKey) === "true";
  } catch {
    return setupSkipped;
  }
}

function skipSetup() {
  setupSkipped = true;
  try {
    sessionStorage.setItem(setupSkipKey, "true");
  } catch {
    // Keep the choice in this window when storage is unavailable.
  }
}

function showRootHint(): boolean {
  if (rootHintShown) return false;
  rootHintShown = true;
  try {
    if (localStorage.getItem(rootHintKey)) return false;
    localStorage.setItem(rootHintKey, "true");
  } catch {
    // Keep the one-time hint for this window when storage is unavailable.
  }
  return true;
}

function CoreFirstRun(props: {
  core: CoreActions;
  projects: readonly Project[];
  unread: boolean;
}) {
  // Decided once, on the list the window opened with; read in a memo, since
  // the list may still be loading when the rail is drawn.
  const startedEmpty = createMemo<boolean | undefined>((decided) =>
    decided === undefined ? props.projects.length === 0 : decided,
  );
  const [hidden, setHidden] = createSignal(false);
  const [skipped, setSkipped] = createSignal(skippedSetup());
  const titleId = createUniqueId();
  const desktop = isTauri();
  return (
    <>
      <Show when={!props.unread && startedEmpty() && !skipped()}>
        <SetupChecks
          core={props.core}
          onSkip={() => {
            document.getElementById("projects-heading")?.focus();
            skipSetup();
            setSkipped(true);
          }}
        />
      </Show>
      <Show
        when={
          !props.unread &&
          startedEmpty() &&
          !hidden() &&
          desktop &&
          props.core.projectsRoot()
        }
      >
        {(root) => {
          const explainRoot = showRootHint();
          return (
            <section class="first-run" aria-labelledby={titleId}>
              <div class="first-run-heading">
                <h3 id={titleId}>{text.title}</h3>
                <Show when={props.projects.length > 0}>
                  <button
                    type="button"
                    class="quiet"
                    onClick={() => setHidden(true)}
                  >
                    {text.hide}
                  </button>
                </Show>
              </div>
              <RepositoryDiscovery
                core={props.core}
                root={root()}
                projects={props.projects}
                onDone={() => setHidden(true)}
                offerSettings
                introduction={<p class="muted">{text.text(root())}</p>}
              >
                <Show when={explainRoot}>
                  <p class="muted" data-projects-root-hint="">
                    {text.settings}
                  </p>
                </Show>
              </RepositoryDiscovery>
            </section>
          );
        }}
      </Show>
    </>
  );
}

/** The hint on the real source; nothing on the demo. */
export function FirstRun(props: {
  projects: readonly Project[];
  /** No list was read and there is no connection to read one. */
  unread: boolean;
}) {
  const core = useCore();
  return core ? (
    <CoreFirstRun core={core} projects={props.projects} unread={props.unread} />
  ) : null;
}
