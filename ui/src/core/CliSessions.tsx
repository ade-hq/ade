// Settings, «Доступ из командной строки» (control.md 3.4 and section 10): the
// sessions the owner approved for `ade` outside role tabs, with their project,
// set and end, and «Завершить». Where the core offers no role control, the
// section says why in one sentence (3.3) and lists nothing.
import {
  For,
  Match,
  Show,
  Switch,
  createMemo,
  createSignal,
  onSettled,
  useContext,
} from "solid-js";
import {
  ProjectsSourceContext,
  type ControlActions,
  type Project,
} from "../data/projects-source";
import { en } from "../i18n/en";
import type { Common_ControlSession } from "../ipc/wire.generated";
import { useNotice } from "../shell/notice";
import { strings } from "../strings";
import { settingText } from "./settings-registry";
import { useControl, useControlActions } from "./ApprovalRows";
import { ErrorMessage, createAnswerView } from "./parts";
import "./control.css";

const text = strings.control.sessions;

/** The projects the source knows, for the names sessions and approvals give. */
export function createProjectNames(): (id: string) => string | undefined {
  const source = useContext(ProjectsSourceContext);
  const [projects, setProjects] = createSignal<readonly Project[]>([]);
  onSettled(() => {
    let current = true;
    source.listProjects().then(
      (list) => {
        if (current) setProjects(list);
      },
      () => undefined,
    );
    return () => {
      current = false;
    };
  });
  return (id) => projects().find((project) => project.id === id)?.name;
}

function SessionItem(props: {
  session: Common_ControlSession;
  actions: ControlActions;
  project: string;
  onEnded: () => void;
}) {
  const notice = useNotice();
  const [busy, setBusy] = createSignal(false);
  const [error, setError] = createSignal<{ cause: unknown } | null>(null);
  const answer = createAnswerView(error, busy);
  const end = async () => {
    setBusy(true);
    setError(null);
    try {
      await props.actions.endSession(props.session.name);
      notice.say(text.ended(props.session.name));
      props.onEnded();
    } catch (cause) {
      setError({ cause });
    } finally {
      setBusy(false);
    }
  };
  return (
    <li class="control-item" data-session={props.session.name}>
      <span class="control-item-text">
        <span class="control-item-name" translate="no">
          {props.session.name}
        </span>
        <span class="muted">
          {props.project}
          {" · "}
          {en.control.sets[props.session.set]}
          {" · "}
          {text.ends(props.session.expires_at)}
        </span>
      </span>
      <button
        type="button"
        disabled={busy()}
        aria-label={text.endLabel(props.session.name)}
        onClick={() => void end()}
      >
        {text.end}
      </button>
      <Show when={error()}>
        {(failure) => (
          <ErrorMessage error={failure().cause} place={answer.place} />
        )}
      </Show>
    </li>
  );
}

export function CliSessions() {
  const control = useControl();
  const actions = useControlActions();
  /** control.md 3.3: why the core offers no role control. */
  const cause = (): keyof typeof text.unavailable | null => {
    const state = control();
    return state && !state.offered ? (state.cause ?? "unknown") : null;
  };
  const projectName = createProjectNames();
  let heading: HTMLHeadingElement | undefined;
  const sessions = createMemo(() =>
    [...(actions()?.sessions() ?? [])].sort((a, b) =>
      a.name.localeCompare(b.name),
    ),
  );
  // After «Завершить» the row goes; focus moves to the next row or the title.
  let list: HTMLUListElement | undefined;
  const focusFrom = (index: number) =>
    onSettled(() => {
      const buttons = list?.isConnected
        ? list.querySelectorAll<HTMLButtonElement>("button")
        : undefined;
      const next = buttons?.[Math.min(index, buttons.length - 1)];
      if (next) next.focus();
      else heading?.focus();
    });
  return (
    <>
      <h3 ref={(element) => (heading = element)} tabindex="-1">
        {settingText("cli_sessions", "label")}
      </h3>
      <Switch
        fallback={
          <p class="settings-needs-core muted">
            {strings.shell.settings.needsCore}
          </p>
        }
      >
        <Match when={actions()}>
          {(offered) => (
            <div class="settings-group control-sessions">
              <p class="muted control-unavailable">
                {settingText("cli_sessions", "description")}
              </p>
              <Show
                when={sessions().length > 0}
                fallback={
                  <p class="ov-empty">
                    <span class="ov-empty-title">{text.empty}</span>
                    <span class="muted">{text.emptyText}</span>
                  </p>
                }
              >
                <ul
                  class="control-list"
                  aria-label={text.title}
                  ref={(element) => (list = element)}
                >
                  <For each={sessions()} keyed={(item) => item.name}>
                    {(session, index) => (
                      <SessionItem
                        session={session()}
                        actions={offered()}
                        project={
                          projectName(session().project_id) ??
                          strings.control.waiting.noProject
                        }
                        onEnded={() => focusFrom(index())}
                      />
                    )}
                  </For>
                </ul>
              </Show>
            </div>
          )}
        </Match>
        <Match when={cause()}>
          {(said) => (
            <p class="control-unavailable" data-control-cause={said()}>
              {text.unavailable[said()]}
            </p>
          )}
        </Match>
      </Switch>
    </>
  );
}
