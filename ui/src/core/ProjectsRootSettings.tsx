import {
  Show,
  createMemo,
  createSignal,
  createUniqueId,
  useContext,
} from "solid-js";
import { canPickFolder, pickFolder } from "../accounts/folderPicker";
import {
  ProjectsSourceContext,
  type CoreActions,
} from "../data/projects-source";
import { strings } from "../strings";
import { settingText } from "./settings-registry";
import { RepositoryDiscovery } from "./FirstRun";
import {
  ActionError,
  PathSegments,
  Progress,
  createAction,
  useCore,
} from "./parts";

const text = strings.core.projectsRoot;

function RootEditor(props: { core: CoreActions; root: string }) {
  const source = useContext(ProjectsSourceContext);
  const projects = createMemo(() => source.listProjects());
  const action = createAction(props.core);
  const [draft, setDraft] = createSignal<string | null>(null);
  const [saved, setSaved] = createSignal(false);
  const [picking, setPicking] = createSignal(false);
  const [pickFailed, setPickFailed] = createSignal(false);
  const pathId = createUniqueId();
  let edit = 0;

  async function chooseFolder() {
    const started = edit;
    setPicking(true);
    try {
      const path = await pickFolder(strings.desktopPickers.projectsFolder);
      if (started === edit && draft() !== null) {
        setPickFailed(false);
        {
          action.clear();
          setDraft(path === null ? "" : draft());
        }
      }
    } catch {
      if (started === edit && draft() !== null) setPickFailed(false);
    } finally {
      setPicking(false);
    }
  }

  async function save(event: SubmitEvent) {
    event.preventDefault();
    const path = draft();
    if (!path || action.running()) return;
    if (await action.run(() => props.core.setProjectsRoot(path))) {
      setDraft(null);
      setSaved(true);
    }
  }

  return (
    <>
      <Show
        when={draft() !== null}
        fallback={
          <div class="core-form-actions">
            <button
              type="button"
              disabled={!props.core.terminalClient()}
              onClick={() => {
                edit += 1;
                setPickFailed(false);
                setSaved(false);
                setDraft(props.root);
              }}
            >
              {text.change}
            </button>
          </div>
        }
      >
        <form class="core-form" onSubmit={(event) => void save(event)}>
          <label for={pathId}>{text.path}</label>
          <div class="core-path-picker">
            <input
              id={pathId}
              name="projects-root"
              type="text"
              required
              autocomplete="off"
              spellcheck={false}
              translate="no"
              value={draft() ?? ""}
              disabled={action.running()}
              onInput={(event) => {
                action.clear();
                setPickFailed(false);
                setDraft(event.currentTarget.value);
              }}
            />
            <Show when={canPickFolder()}>
              <button
                type="button"
                disabled={picking() || action.running()}
                onClick={chooseFolder}
              >
                {strings.desktopPickers.chooseFolder}
              </button>
            </Show>
          </div>
          <Show when={pickFailed()}>
            <p class="press-answer" role="alert">
              {strings.ownerPages.pickFailed}
            </p>
          </Show>
          <Progress action={action} what={text.saving} />
          <div class="core-form-actions">
            <button
              class="primary"
              type="submit"
              disabled={
                picking() || action.running() || !props.core.terminalClient()
              }
            >
              {text.save}
            </button>
            <button
              class="quiet"
              type="button"
              disabled={action.running()}
              onClick={() => {
                action.clear();
                setDraft(null);
              }}
            >
              {text.cancel}
            </button>
          </div>
          <ActionError action={action} plain />
        </form>
      </Show>
      <Show when={saved()}>
        <p role="status" class="muted">
          {text.saved}
        </p>
      </Show>
      <h4>{text.found}</h4>
      <Show when={props.root} keyed>
        {(root) => (
          <RepositoryDiscovery
            core={props.core}
            root={root}
            projects={projects()}
          />
        )}
      </Show>
    </>
  );
}

export function ProjectsRootSettings() {
  const core = useCore();
  const heading = createUniqueId();
  if (!core) return null;
  return (
    <Show when={core.projectsRoot()}>
      {(root) => (
        <section class="projects-root-settings" aria-labelledby={heading}>
          <h3 id={heading}>{settingText("projects_root", "label")}</h3>
          <p class="muted">{settingText("projects_root", "description")}</p>
          <p class="path" translate="no" data-projects-root="">
            <PathSegments path={root()} />
          </p>
          <Show
            when={core.terminalClient()?.welcome.principal.kind === "owner"}
          >
            <RootEditor core={core} root={root()} />
          </Show>
        </section>
      )}
    </Show>
  );
}
