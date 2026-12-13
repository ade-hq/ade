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
  current: Common_ControlSet;
  onClose: () => void;
}) {
  const actions = useControlActions();
  const notice = useNotice();
  const fieldId = createUniqueId();
  const [choice, setChoice] = createSignal<Common_ControlSet>(props.current);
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
  const save = async () => {
    const control = actions();
    if (!control) return;
    if (choice() === props.current) {
      props.onClose();
      return;
    }
    setBusy(true);
    setError(null);
    try {
      await control.setRoleSet(props.roleId, choice());
      notice.say(text.setChanged(props.title, strings.control.sets[choice()]));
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
