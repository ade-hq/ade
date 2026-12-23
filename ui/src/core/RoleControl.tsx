// A role's control fields where the role shows (control.md 4.1 and section
// 10): its set, who started it and an active keep in the header and the
// roster; a launch that is `unverified` with «Открыть вкладку»; and the
// owner's change of the set from the role's menu (`role.set_control`).
import { For, Show, createSignal, createUniqueId, onSettled } from "solid-js";
import type {
  Common_AccountClient,
  Common_AdapterAgentMode,
  Common_ControlLaunch,
  Common_ControlRole,
  Common_ControlSet,
  Common_SandboxMode,
  Session_SandboxAvailability,
} from "../ipc/wire.generated";
import { focusQuietly } from "../actions/arrival";
import type { ControlActions } from "../data/projects-source";
import { Dropdown } from "../shell/Dropdown";
import { useNotice } from "../shell/notice";
import { strings } from "../strings";
import { useControlActions } from "./ApprovalRows";
import {
  languageName,
  takesLanguage,
  type RoleLanguage,
} from "./answer-language";
import { sandboxReason } from "./errors";
import { ErrorMessage } from "./parts";
import "./control.css";

const text = strings.control.role;

/**
 * Whether the agent starts in its worktree's sandbox. Where the sandbox is
 * unavailable the field looks muted and gives the reason under it, but it
 * still opens: a role that has it on must be able to choose «Выключено».
 */
export function WorktreeSandboxField(props: {
  value: Common_SandboxMode;
  capability?: Session_SandboxAvailability["worktree"];
  busy?: boolean;
  linked?: boolean;
  fixedCheckout?: boolean;
  /** Open the list at the field, as the other fields of a role's panel do. */
  anchored?: boolean;
  change: (value: Common_SandboxMode) => void;
}) {
  const words = strings.worktreeSandbox;
  const id = createUniqueId();
  const available = () => props.capability?.available === true;
  const hint = () =>
    !available()
      ? (sandboxReason(props.capability?.reason) ?? words.unavailable)
      : props.value === "worktree" && props.linked === false
        ? props.fixedCheckout
          ? words.sessionCheckout
          : words.linked
        : undefined;
  return (
    <div
      class="single-agent-field worktree-sandbox-field"
      data-unavailable={available() ? undefined : ""}
    >
      <label for={id}>{words.label}</label>
      <Dropdown
        id={id}
        label={words.label}
        anchored={props.anchored}
        value={props.value}
        disabled={props.busy}
        describedBy={hint() ? `${id}-hint` : undefined}
        options={[
          { value: "off", label: words.off },
          {
            value: "worktree",
            label: words.worktree,
            disabled: !available(),
          },
        ]}
        onChange={props.change}
      />
      <Show when={hint()}>
        <span id={`${id}-hint`} class="worktree-sandbox-hint">
          {hint()}
        </span>
      </Show>
    </div>
  );
}

/**
 * The language the role answers in. For OpenCode the field still opens on the
 * saved value, and only «Как у клиента» can be chosen: it clears the value.
 */
export function AnswerLanguageField(props: {
  client: Common_AccountClient;
  value: RoleLanguage;
  busy?: boolean;
  /** Open the list at the field, as the other fields of a role's panel do. */
  anchored?: boolean;
  /** What the saved value does on this role, where the caller knows it. */
  note?: string;
  change: (value: RoleLanguage) => void;
}) {
  const words = strings.answerLanguage;
  const id = createUniqueId();
  const taken = () => takesLanguage(props.client);
  const note = () =>
    taken() ? props.note : props.value ? words.openCode : undefined;
  const describedBy = () =>
    [taken() ? undefined : `${id}-why`, note() ? `${id}-note` : undefined]
      .filter(Boolean)
      .join(" ") || undefined;
  return (
    <div
      class="single-agent-field answer-language-field"
      data-unavailable={taken() ? undefined : ""}
    >
      <label for={id}>{words.label}</label>
      <Dropdown
        id={id}
        label={words.label}
        anchored={props.anchored}
        value={props.value ?? "client"}
        disabled={props.busy}
        describedBy={describedBy()}
        options={[
          { value: "client", label: languageName(null) },
          ...(["ru", "en"] as const).map((value) => ({
            value,
            label: languageName(value),
            disabled: !taken(),
          })),
        ]}
        onChange={(value) => props.change(value === "client" ? null : value)}
      />
      <Show when={!taken()}>
        <span id={`${id}-why`} class="worktree-sandbox-hint">
          {words.unavailable}
        </span>
      </Show>
      <Show when={note()}>
        <span id={`${id}-note`} class="worktree-sandbox-hint">
          {note()}
        </span>
      </Show>
    </div>
  );
}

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

/** The sets a role of a project in `mode` may take. */
export function roleSetsOf(
  mode: Common_AdapterAgentMode | undefined,
): readonly Common_ControlSet[] {
  if (mode === "single") return ["agent"];
  if (mode === "team") return sets.filter((set) => set !== "agent");
  return sets;
}

export function useRoleSets(projectId: () => string) {
  const actions = useControlActions();
  return () => roleSetsOf(actions()?.agentMode(projectId()));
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
  // From the palette's other tab, without a scroll (arrival.ts).
  onSettled(() =>
    focusQuietly(
      form?.querySelector<HTMLElement>("input:checked") ??
        form?.querySelector<HTMLElement>("input"),
    ),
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

/** The role in `set` may have its compaction settings changed here. */
export function compactionEditable(
  control: ControlActions | undefined,
  roleId: string,
  set: Common_ControlSet | undefined,
): boolean {
  return (
    !!control?.localRoleSettings() &&
    set !== undefined &&
    ((set !== "worker" && set !== "reviewer") || control.standingRole(roleId))
  );
}

export function useRoleCompaction(
  roleId: () => string,
  set: () => Common_ControlSet | undefined,
) {
  const actions = useControlActions();
  return () => compactionEditable(actions() ?? undefined, roleId(), set());
}

export function RoleCompactionForm(props: {
  roleId: string;
  current: Common_ControlRole;
  onClose: () => void;
}) {
  const actions = useControlActions();
  const notice = useNotice();
  const eligible = useRoleCompaction(
    () => props.roleId,
    () => props.current.set,
  );
  const [reread, setReread] = createSignal(
    props.current.idle_compaction ?? false,
  );
  const [restart, setRestart] = createSignal(props.current.restart_path ?? "");
  const [corrections, setCorrections] = createSignal(
    props.current.corrections_path ?? "",
  );
  const [busy, setBusy] = createSignal(false);
  const [error, setError] = createSignal<{ cause: unknown } | null>(null);
  let checkbox: HTMLInputElement | undefined;
  onSettled(() => focusQuietly(checkbox));

  const save = async () => {
    const control = actions();
    if (!control || !eligible() || busy()) return;
    const rereadChanged = reread() !== !!props.current.idle_compaction;
    const restartChanged =
      reread() && restart() !== (props.current.restart_path ?? "");
    const correctionsChanged =
      reread() && corrections() !== (props.current.corrections_path ?? "");
    if (!rereadChanged && !restartChanged && !correctionsChanged) {
      props.onClose();
      return;
    }
    setBusy(true);
    setError(null);
    try {
      await control.setRoleControl({
        role_id: props.roleId,
        ...(rereadChanged && { idle_compaction: reread() }),
        ...(restartChanged && { restart_path: restart() }),
        ...(correctionsChanged && { corrections_path: corrections() }),
      });
      notice.say(text.rereadSaved);
      props.onClose();
    } catch (cause) {
      setError({ cause });
    } finally {
      setBusy(false);
    }
  };

  return (
    <form
      class="core-form"
      aria-label={text.compactionSettings}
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
        <h5>{text.compactionSettings}</h5>
        <button
          type="button"
          class="icon-button quiet"
          aria-label={text.close}
          onClick={() => props.onClose()}
        >
          <span aria-hidden="true">×</span>
        </button>
      </div>
      <label class="role-reread-toggle">
        <input
          ref={(element) => (checkbox = element)}
          type="checkbox"
          checked={reread()}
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
            disabled={busy()}
            onInput={(event) => setRestart(event.currentTarget.value)}
          />
        </label>
        <label class="single-agent-field">
          <span>{text.correctionsPath}</span>
          <input
            type="text"
            value={corrections()}
            required
            disabled={busy()}
            onInput={(event) => setCorrections(event.currentTarget.value)}
          />
        </label>
        <p class="role-reread-hint">{text.rereadHint}</p>
      </Show>
      <div class="approval-actions">
        <button type="submit" class="primary" disabled={busy() || !eligible()}>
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
