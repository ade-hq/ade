// A role's control fields where the role shows (control.md 4.1 and section
// 10): its set, who started it and an active keep in the header and the
// roster; a launch that is `unverified` with «Открыть вкладку»; and the
// owner's change of the set from the role's menu (`role.set_control`).
import { For, Show, createSignal, createUniqueId, onSettled } from "solid-js";
import type {
  Common_ControlLaunch,
  Common_ControlRole,
  Common_ControlSet,
} from "../ipc/wire.generated";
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

export function useRoleSets(projectId: () => string) {
  const actions = useControlActions();
  return () => {
    const mode = actions()?.agentMode(projectId());
    if (mode === "single") return ["agent"] as const;
    if (mode === "team") return sets.filter((set) => set !== "agent");
    return sets;
  };
}

export function RoleSetOptions(props: {
  roleId: string;
  title: string;
  current: Common_ControlSet;
  choices: readonly Common_ControlSet[];
  onClose: () => void;
}) {
  const actions = useControlActions();
  const notice = useNotice();
  const group = createUniqueId();
  const [choice, setChoice] = createSignal<Common_ControlSet>(props.current);
  const [busy, setBusy] = createSignal(false);
  const [error, setError] = createSignal<{ cause: unknown } | null>(null);
  let form: HTMLFormElement | undefined;
  onSettled(() =>
    (
      form?.querySelector<HTMLElement>("input:checked") ??
      form?.querySelector<HTMLElement>("input")
    )?.focus(),
  );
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
      await control.setRoleControl({ role_id: props.roleId, set: choice() });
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
      class="role-set-form"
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
      <fieldset class="role-set-options" disabled={busy()}>
        <legend class="visually-hidden">{text.changeSet}</legend>
        <For each={props.choices}>
          {(set) => (
            <label>
              <input
                type="radio"
                name={group}
                value={set}
                checked={choice() === set}
                onChange={() => setChoice(set)}
              />
              <span>
                {strings.control.sets[set]}
                <small>{strings.control.setHints[set]}</small>
              </span>
            </label>
          )}
        </For>
      </fieldset>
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
