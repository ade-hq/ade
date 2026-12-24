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
  Common_RolePermission,
  Common_SandboxMode,
  Common_Terminal,
  Session_SandboxAvailability,
} from "../ipc/wire.generated";
import type { PlanAtLimit } from "../accounts/AccountPlanStatus";
import { focusQuietly } from "../actions/arrival";
import { ClientMark } from "../clients/ClientMark";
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
import { clientPromptsLine, type ClientPrompts } from "./client-prompts";
import { sandboxReason } from "./errors";
import {
  fullAccessLines,
  openCodeNote,
  permissionName,
  takesPermission,
} from "./role-permission";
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
        busy={props.busy}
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
  /** The note on what OpenCode leaves out, where it is not about the language alone. */
  openCodeNote?: string;
  change: (value: RoleLanguage) => void;
}) {
  const words = strings.answerLanguage;
  const id = createUniqueId();
  const taken = () => takesLanguage(props.client);
  const note = () =>
    taken()
      ? props.note
      : props.value
        ? (props.openCodeNote ?? words.openCode)
        : undefined;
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
        busy={props.busy}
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

/**
 * What the client field of a project with a plan means for the agent at a limit (ADE-620): of the
 * client that a person chose, or of the plan, on which the field stands without one.
 */
export function clientAtLimit(
  plan: PlanAtLimit | undefined,
  chosen: Common_AccountClient | undefined,
  onPlan: boolean,
): string | undefined {
  const words = strings.terminal.single;
  if (chosen) {
    const name = strings.accounts.clients[chosen];
    return plan === "waits" ? words.clientWaits(name) : words.clientStays(name);
  }
  return onPlan && plan === "changes_client" ? words.clientFromPlan : undefined;
}

export function ClientStays(props: { id: string; line: string | undefined }) {
  return (
    <Show when={props.line}>
      {(line) => (
        <span id={props.id} class="worktree-sandbox-hint client-stays">
          {line()}
        </span>
      )}
    </Show>
  );
}

/**
 * The client of an agent in a project with a plan: the one its person chose, or the plan's again.
 * It is saved at once and restarts nothing.
 */
export function RoleClientField(props: {
  /** The one the person chose; without it the plan chooses. */
  chosen: Common_AccountClient | undefined;
  /** The client the agent runs on, which can be chosen again. */
  present: Common_AccountClient;
  planAtLimit: PlanAtLimit | undefined;
  busy?: boolean;
  change: (chosen: boolean) => void;
}) {
  const words = strings.terminal.single;
  const id = createUniqueId();
  const own = () => props.chosen ?? props.present;
  const line = () => clientAtLimit(props.planAtLimit, props.chosen, true);
  return (
    <div class="single-agent-field role-client-field">
      <label for={id}>{words.client}</label>
      <Dropdown
        id={id}
        label={words.client}
        anchored
        value={props.chosen ? "own" : "plan"}
        busy={props.busy}
        describedBy={line() ? `${id}-stays` : undefined}
        options={[
          { value: "plan", label: words.clientByPlan },
          {
            value: "own",
            label: strings.accounts.clients[own()],
            icon: () => <ClientMark client={own()} />,
          },
        ]}
        onChange={(value) => props.change(value === "own")}
      />
      <ClientStays id={`${id}-stays`} line={line()} />
    </div>
  );
}

/** Work without questions: by full access, or by the client's own settings. */
const accessWarnings = (
  client: Common_AccountClient,
  value: Common_RolePermission,
  folderTrustOff: boolean,
  clientPrompts: ClientPrompts | undefined,
) => {
  if (value === "full")
    return takesPermission(client)
      ? fullAccessLines(client, folderTrustOff)
      : [];
  return clientPrompts === "does_not_ask"
    ? [strings.rolePermission.clientDoesNotAsk]
    : [];
};

/**
 * What work without questions reaches. A form with several fields in a row draws
 * it under the row, as wide as the row, and gives the fields its id.
 */
export function PermissionWarning(props: {
  id: string;
  client: Common_AccountClient;
  value: Common_RolePermission;
  folderTrustOff: boolean;
  clientPrompts?: ClientPrompts;
}) {
  const lines = () =>
    accessWarnings(
      props.client,
      props.value,
      props.folderTrustOff,
      props.clientPrompts,
    );
  return (
    <Show when={lines().length}>
      <div id={props.id} class="role-permission-warning">
        <For each={lines()}>{(line) => <span>{line}</span>}</For>
      </div>
    </Show>
  );
}

/**
 * Whether the client asks before it acts. Under full access the field says what
 * that reaches, and under «Как у клиента» what the client's own settings make of
 * it, unless the client asks (ADE-550). For OpenCode it opens as the language
 * does: a saved full access stays in view, and only «Как у клиента» can be chosen.
 */
export function PermissionField(props: {
  client: Common_AccountClient;
  value: Common_RolePermission;
  busy?: boolean;
  /** Open the list at the field, as the other fields of a role's panel do. */
  anchored?: boolean;
  /** What the saved value does on this role, where the caller knows it. */
  note?: string;
  folderTrustOff: boolean;
  /** The core's answer about this start; nothing until it is in. */
  clientPrompts?: ClientPrompts;
  /** The form draws the warning itself, with this id. */
  warningId?: string;
  change: (value: Common_RolePermission) => void;
}) {
  const words = strings.rolePermission;
  const id = createUniqueId();
  const warningId = () => props.warningId ?? `${id}-warning`;
  const warned = () =>
    accessWarnings(
      props.client,
      props.value,
      props.folderTrustOff,
      props.clientPrompts,
    ).length > 0;
  /** What the client makes of it, where that is no warning. */
  const clientLine = () =>
    props.value === "default" && !warned()
      ? clientPromptsLine(props.clientPrompts)
      : undefined;
  const hints = () => [
    ...new Set(
      [
        takesPermission(props.client) ? undefined : words.unavailable,
        props.note,
        clientLine(),
      ].filter((line) => line !== undefined),
    ),
  ];
  return (
    <div
      class="single-agent-field role-permission-field"
      data-unavailable={takesPermission(props.client) ? undefined : ""}
    >
      <label for={id}>{words.label}</label>
      <Dropdown
        id={id}
        label={words.label}
        anchored={props.anchored}
        value={props.value}
        busy={props.busy}
        describedBy={
          [
            ...(warned() ? [warningId()] : []),
            ...hints().map((_, index) => `${id}-${String(index)}`),
          ].join(" ") || undefined
        }
        options={(["default", "full"] as const).map((value) => ({
          value,
          label: permissionName(value),
          disabled: value === "full" && !takesPermission(props.client),
        }))}
        onChange={props.change}
      />
      <Show when={!props.warningId}>
        <PermissionWarning
          id={warningId()}
          client={props.client}
          value={props.value}
          folderTrustOff={props.folderTrustOff}
          clientPrompts={props.clientPrompts}
        />
      </Show>
      <For each={hints()}>
        {(line, index) => (
          <span id={`${id}-${String(index())}`} class="worktree-sandbox-hint">
            {line}
          </span>
        )}
      </For>
    </div>
  );
}

/** Both values of a role's profile, in the forms that start or replace an agent. */
export function RoleProfileFields(props: {
  client: Common_AccountClient;
  language: RoleLanguage;
  permission: Common_RolePermission;
  busy?: boolean;
  anchored?: boolean;
  folderTrustOff: boolean;
  clientPrompts?: ClientPrompts;
  /** The form draws the warning of work without questions itself, with this id. */
  warningId?: string;
  changeLanguage: (value: RoleLanguage) => void;
  changePermission: (value: Common_RolePermission) => void;
}) {
  const full = () => props.permission === "full";
  return (
    <>
      <AnswerLanguageField
        client={props.client}
        value={props.language}
        busy={props.busy}
        anchored={props.anchored}
        // One note for both values stands under the permission.
        openCodeNote={full() ? "" : undefined}
        change={props.changeLanguage}
      />
      <PermissionField
        client={props.client}
        value={props.permission}
        busy={props.busy}
        anchored={props.anchored}
        note={
          full() && !takesPermission(props.client)
            ? openCodeNote(props)
            : undefined
        }
        folderTrustOff={props.folderTrustOff}
        clientPrompts={props.clientPrompts}
        warningId={props.warningId}
        change={props.changePermission}
      />
    </>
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

/**
 * control.md 6.4: the launch of this generation that nothing confirmed. An agent
 * at its limit has started, whatever its client reported: Codex reports only a
 * finished turn, and its first one may end at the limit. The state stays
 * `at_limit` after the reset, until the agent goes on.
 */
export function unverifiedLaunch(
  control: Common_ControlRole | undefined,
  terminal: Pick<Common_Terminal, "generation" | "agent">,
): Common_ControlLaunch | null {
  const launch = control?.launch;
  return launch?.state === "unverified" &&
    launch.generation === terminal.generation &&
    terminal.agent?.state !== "at_limit"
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
