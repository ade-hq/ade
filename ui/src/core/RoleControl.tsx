// A role's control fields where the role shows (control.md 4.1 and section
// 10): its set, who started it and an active keep in the header and the
// roster; a launch that is `unverified` with «Открыть вкладку»; and the
// owner's change of the set from the role's menu (`role.set_control`).
import { Show, createSignal, createUniqueId, onSettled } from "solid-js";
import type {
  Common_ControlLaunch,
  Common_ControlRole,
  Common_ControlSet,
} from "../ipc/wire.generated";
import { Dropdown } from "../shell/Dropdown";
import { useNotice } from "../shell/notice";
import { strings } from "../strings";
import { useControlActions } from "./ApprovalRows";
import { ErrorMessage } from "./parts";
import "./control.css";

const text = strings.control.role;

/** The role's control fields, where the core offers role control. */
export function useRoleControl(
  roleId: () => string | undefined,
): () => Common_ControlRole | undefined {
  const actions = useControlActions();
  return () => {
    const id = roleId();
    return id ? actions()?.role(id) : undefined;
  };
}

/** control.md 6.4: the launch of this generation that nothing confirmed. */
export function unverifiedLaunch(
  control: Common_ControlRole | undefined,
  generation: number,
): Common_ControlLaunch | null {
  const launch = control?.launch;
  return launch?.state === "unverified" && launch.generation === generation
    ? launch
    : null;
}

/** «Лид · Запустили вы · Не убирать» for a header or a roster row. */
export function RoleControlLine(props: {
  control: Common_ControlRole;
  id?: string;
}) {
  const actions = useControlActions();
  const contextUsage = () => {
    const percent = props.control.compaction?.context_used_percent;
    return percent === undefined ? undefined : text.contextUsed(percent);
  };
  const started = () => {
    const by = props.control.started_by;
    if (by.kind === "owner") return text.startedBy.owner;
    if (by.kind === "cli") return text.startedBy.cli;
    const title = actions()?.roleTitle(by.role_id);
    return title ? text.startedBy.role(title) : text.startedBy.removed;
  };
  return (
    <span id={props.id} class="role-control" data-set={props.control.set}>
      <span
        class="role-set"
        title={strings.control.setHints[props.control.set]}
      >
        <span class="visually-hidden">{text.set}: </span>
        {strings.control.sets[props.control.set]}
      </span>
      <span>{started()}</span>
      <Show when={props.control.keep}>
        {(keep) => <span>{text.keep(keep().until)}</span>}
      </Show>
      <Show when={contextUsage()}>{(label) => <span>{label()}</span>}</Show>
    </span>
  );
}

/** «Запуск не подтверждён»: why, and the way to the tab's screen. */
export function LaunchNotice(props: {
  launch: Common_ControlLaunch;
  title: string;
  onOpen?: () => void;
}) {
  return (
    <div class="role-launch" role="status" data-launch="unverified">
      <p class="role-launch-title">{text.unverified}</p>
      <p>{text.unverifiedText[props.launch.reason ?? "no_report"]}</p>
      <Show when={props.onOpen}>
        {(open) => (
          <div class="role-launch-actions">
            <button
              type="button"
              aria-label={text.openTabLabel(props.title)}
              onClick={() => open()()}
            >
              {text.openTab}
            </button>
          </div>
        )}
      </Show>
    </div>
  );
}

const sets: readonly Common_ControlSet[] = [
  "pm",
  "lead",
  "duty",
  "worker",
  "reviewer",
  "agent",
];

/**
 * «Изменить набор» from the role's menu: the sets the project's mode allows
 * (control.md 6.2: `agent` only in a single project, the others only in a
 * team), × and Esc to leave.
 */
export function RoleSetForm(props: {
  roleId: string;
  projectId: string;
  title: string;
  current: Common_ControlRole;
  onClose: () => void;
}) {
  const actions = useControlActions();
  const notice = useNotice();
  const fieldId = createUniqueId();
  const [choice, setChoice] = createSignal(props.current.set);
  const [reread, setReread] = createSignal(
    props.current.idle_compaction ?? false,
  );
  const [restart, setRestart] = createSignal(props.current.restart_path ?? "");
  const [corrections, setCorrections] = createSignal(
    props.current.corrections_path ?? "",
  );
  const [busy, setBusy] = createSignal(false);
  const [error, setError] = createSignal<{ cause: unknown } | null>(null);
  let form: HTMLFormElement | undefined;
  onSettled(() => form?.querySelector<HTMLElement>(`#${fieldId}`)?.focus());
  const allowed = () => {
    const mode = actions()?.agentMode(props.projectId);
    return sets.filter((set) =>
      mode === "single"
        ? set === "agent"
        : mode === "team"
          ? set !== "agent"
          : true,
    );
  };
  const eligible = () =>
    (choice() !== "worker" && choice() !== "reviewer") ||
    actions()?.standingRole(props.roleId);
  const save = async () => {
    const control = actions();
    if (!control) return;
    const setChanged = choice() !== props.current.set;
    const rereadChanged =
      eligible() && reread() !== !!props.current.idle_compaction;
    const restartChanged =
      eligible() &&
      reread() &&
      restart() !== (props.current.restart_path ?? "");
    const correctionsChanged =
      eligible() &&
      reread() &&
      corrections() !== (props.current.corrections_path ?? "");
    if (
      !setChanged &&
      !rereadChanged &&
      !restartChanged &&
      !correctionsChanged
    ) {
      props.onClose();
      return;
    }
    setBusy(true);
    setError(null);
    try {
      await control.setRoleControl({
        role_id: props.roleId,
        ...(setChanged && { set: choice() }),
        ...(rereadChanged && { idle_compaction: reread() }),
        ...(restartChanged && { restart_path: restart() }),
        ...(correctionsChanged && { corrections_path: corrections() }),
      });
      notice.say(
        setChanged
          ? text.setChanged(props.title, strings.control.sets[choice()])
          : text.rereadSaved,
      );
      props.onClose();
    } catch (cause) {
      setError({ cause });
    } finally {
      setBusy(false);
    }
  };
  return (
    <form
      class="core-form role-set-form"
      aria-label={text.changeSet}
      ref={(element) => (form = element)}
      onKeyDown={(event) => {
        if (event.key !== "Escape" || event.defaultPrevented) return;
        event.preventDefault();
        props.onClose();
      }}
      onSubmit={(event) => {
        event.preventDefault();
        void save();
      }}
    >
      <div class="role-set-head">
        <h5>{text.changeSet}</h5>
        <button
          type="button"
          class="icon-button quiet"
          aria-label={text.close}
          onClick={() => props.onClose()}
        >
          <span aria-hidden="true">×</span>
        </button>
      </div>
      <div class="single-agent-field">
        <label for={fieldId}>{text.setLabel}</label>
        <Dropdown
          id={fieldId}
          label={text.setLabel}
          value={choice()}
          options={allowed().map((set) => ({
            value: set,
            label: strings.control.sets[set],
            hint: strings.control.setHints[set],
          }))}
          onChange={setChoice}
        />
      </div>
      <Show when={actions()?.localRoleSettings()}>
        <label class="role-reread-toggle">
          <input
            type="checkbox"
            checked={!!eligible() && reread()}
            disabled={!eligible() || busy()}
            onChange={(event) => setReread(event.currentTarget.checked)}
          />
          <span>{text.rereadAfterCompaction}</span>
        </label>
        <Show when={eligible() && reread()}>
          <label class="single-agent-field">
            <span>{text.restartPath}</span>
            <input
              type="text"
              value={restart()}
              required
              onInput={(event) => setRestart(event.currentTarget.value)}
            />
          </label>
          <label class="single-agent-field">
            <span>{text.correctionsPath}</span>
            <input
              type="text"
              value={corrections()}
              required
              onInput={(event) => setCorrections(event.currentTarget.value)}
            />
          </label>
          <p class="role-reread-hint">{text.rereadHint}</p>
        </Show>
      </Show>
      <div class="approval-actions">
        <button type="submit" class="primary" disabled={busy()}>
          {text.save}
        </button>
        <button type="button" class="quiet" onClick={() => props.onClose()}>
          {text.cancel}
        </button>
      </div>
      <Show when={error()}>
        {(failure) => <ErrorMessage error={failure().cause} />}
      </Show>
    </form>
  );
}
