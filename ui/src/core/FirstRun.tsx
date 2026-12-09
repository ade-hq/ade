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
import type { CoreActions, Project, Repository } from "../data/projects-source";
import { strings } from "../strings";
import { ErrorMessage, Progress, createAction, useCore } from "./parts";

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
          {props.repository.path}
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
  onDone: () => void;
}) {
  const found = createMemo(() => props.core.listRepositories());
  const left = createMemo(() =>
    found().filter((repository) => !registered(props.projects, repository)),
  );
  createEffect(
    () => found().length > 0 && left().length === 0,
    (done) => {
      if (done) props.onDone();
    },
  );
  return (
    <Show
      when={found().length > 0}
      fallback={<p class="muted">{text.none(props.root)}</p>}
    >
      <ul class="candidates">
        <For each={left()}>
          {(repository) => (
            <Candidate core={props.core} repository={repository} />
          )}
        </For>
      </ul>
    </Show>
  );
}

function CoreFirstRun(props: {
  core: CoreActions;
  projects: readonly Project[];
}) {
  // Decided once, on the list the window opened with; read in a memo, since
  // the list may still be loading when the rail is drawn.
  const startedEmpty = createMemo<boolean | undefined>((decided) =>
    decided === undefined ? props.projects.length === 0 : decided,
  );
  const [hidden, setHidden] = createSignal(false);
  const titleId = createUniqueId();
  return (
    <Show when={startedEmpty() && !hidden()}>
      <Show when={props.core.projectsRoot()}>
        {(root) => (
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
            <p class="muted">{text.text(root())}</p>
            <Errored
              fallback={(error) => (
                <>
                  <p class="muted">{text.readFailed}</p>
                  <ErrorMessage error={error()} />
                </>
              )}
            >
              <Loading
                fallback={
                  <p class="muted" role="status">
                    {text.loading}
                  </p>
                }
              >
                <Candidates
                  core={props.core}
                  root={root()}
                  projects={props.projects}
                  onDone={() => setHidden(true)}
                />
              </Loading>
            </Errored>
          </section>
        )}
      </Show>
    </Show>
  );
}

/** The hint on the real source; nothing on the demo. */
export function FirstRun(props: { projects: readonly Project[] }) {
  const core = useCore();
  return core ? <CoreFirstRun core={core} projects={props.projects} /> : null;
}
