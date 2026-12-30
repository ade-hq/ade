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
  Common_RoleRecovery,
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
import { en } from "../i18n/en";
import { useControlActions } from "./ApprovalRows";
import {
  answerLanguages,
  languageName,
  type RoleLanguage,
} from "./answer-language";
import { clientPromptsLine, type ClientPrompts } from "./client-prompts";
import { sandboxReason } from "./errors";
import { clientAtLimit } from "./launch-account";
import { fullAccessLines, permissionName } from "./role-permission";
import { ErrorMessage, createAnswerView, useCore } from "./parts";
import {
  MemoryAdvanced,
  MemoryDiscovery,
  memoryAvailable,
} from "./MemoryDiscovery";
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
  saving?: boolean;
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
        saving={props.saving}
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

/** The language the role answers in. */
export function AnswerLanguageField(props: {
  value: RoleLanguage;
  busy?: boolean;
  saving?: boolean;
  /** Open the list at the field, as the other fields of a role's panel do. */
  anchored?: boolean;
  /** What the saved value does on this role, where the caller knows it. */
  note?: string;
  change: (value: RoleLanguage) => void;
}) {
  const words = strings.answerLanguage;
  const id = createUniqueId();
  const hint = () => props.note;
  return (
    <div class="single-agent-field answer-language-field">
      <label for={id}>{words.label}</label>
      <Dropdown
        id={id}
        label={words.label}
        anchored={props.anchored}
        value={props.value ?? "client"}
        busy={props.busy}
        saving={props.saving}
        describedBy={hint() ? `${id}-note` : undefined}
        options={[
          { value: "client", label: languageName(null) },
          ...answerLanguages.map((value) => ({
            value,
            label: languageName(value),
          })),
        ]}
        onChange={(value) => props.change(value === "client" ? null : value)}
      />
      <Show when={hint()}>
        {(line) => (
          <span id={`${id}-note`} class="worktree-sandbox-hint">
            {line()}
          </span>
        )}
      </Show>
    </div>
  );
}

/** What `clientAtLimit` says, under the client's field. */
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
  saving?: boolean;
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
        saving={props.saving}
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
  if (value === "full") return fullAccessLines(client, folderTrustOff);
  return clientPrompts === "does_not_ask"
    ? [
        strings.rolePermission.clientDoesNotAsk(
          strings.accounts.clients[client],
        ),
      ]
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
 * it, unless the client asks (ADE-550).
 */
export function PermissionField(props: {
  client: Common_AccountClient;
  value: Common_RolePermission;
  busy?: boolean;
  saving?: boolean;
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
      ? clientPromptsLine(props.clientPrompts, props.client)
      : undefined;
  const hints = () => [
    ...new Set([props.note, clientLine()].filter((line) => line !== undefined)),
  ];
  return (
    <div class="single-agent-field role-permission-field">
      <label for={id}>{words.label}</label>
      <Dropdown
        id={id}
        label={words.label}
        anchored={props.anchored}
        value={props.value}
        busy={props.busy}
        saving={props.saving}
        describedBy={
          [
            ...(warned() ? [warningId()] : []),
            ...hints().map((_, index) => `${id}-${String(index)}`),
          ].join(" ") || undefined
        }
        options={(["default", "full"] as const).map((value) => ({
          value,
          label: permissionName(value),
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
  showLanguage?: boolean;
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
  return (
    <>
      <Show when={props.showLanguage ?? true}>
        <AnswerLanguageField
          value={props.language}
          busy={props.busy}
          anchored={props.anchored}
          change={props.changeLanguage}
        />
      </Show>
      <PermissionField
        client={props.client}
        value={props.permission}
        busy={props.busy}
        anchored={props.anchored}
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

/** Where the recovery of this role stands (recovery.md). */
export function useRoleRecovery(
  roleId: () => string | undefined,
): () => Common_RoleRecovery | undefined {
  const actions = useControlActions();
  return () => {
    const id = roleId();
    return id ? actions()?.recovery(id) : undefined;
  };
}

/**
 * control.md 6.4: a launch that should have reported but has no confirmation yet.
 * An agent at its limit has started. Its state stays `at_limit` after the reset
 * until it goes on.
 */
export function unverifiedLaunch(
  control: Common_ControlRole | undefined,
  terminal: Pick<Common_Terminal, "generation" | "agent">,
): Common_ControlLaunch | null {
  const launch = control?.launch;
  return launch?.state === "unverified" &&
    launch.reason !== "no_source" &&
    launch.generation === terminal.generation &&
    terminal.agent?.state !== "at_limit"
    ? launch
    : null;
}

/** «Лид · Запустили вы · Не убирать» for a header or a roster row. */
export function RoleControlLine(props: {
  control: Common_ControlRole;
  id?: string;
  /** The place says who started it, as under its starter in the tree. */
  noStarter?: boolean;
  /** The name beside it: rights that only repeat it are left out. */
  name?: string;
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
  // A role can carry its set's name in either language.
  const named = () => {
    const name = props.name?.replace(/\s+\d+$/, "").toLowerCase();
    return [strings, en].some(
      ({ control }) => control.sets[props.control.set].toLowerCase() === name,
    );
  };
  return (
    <span id={props.id} class="role-control" data-set={props.control.set}>
      <Show when={!named()}>
        <span
          class="role-set"
          title={strings.control.setHints[props.control.set]}
        >
          <span class="visually-hidden">{text.set}: </span>
          {en.control.sets[props.control.set]}
        </span>
      </Show>
      <Show when={!props.noStarter}>
        <span>{started()}</span>
      </Show>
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
  program?: string;
  title: string;
  onOpen?: () => void;
}) {
  return (
    <div class="role-launch" role="status" data-launch="unverified">
      <p class="role-launch-title">{text.unverified}</p>
      <p>
        {text.unverifiedText[props.launch.reason ?? "no_report"](props.program)}
      </p>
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
  const answer = createAnswerView(error, busy);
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
      notice.say(text.setChanged(props.title, en.control.sets[choice()]));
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
                {en.control.sets[set]}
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
        {(failure) => (
          <ErrorMessage error={failure().cause} place={answer.place} />
        )}
      </Show>
    </form>
  );
}

/** Claude Code can reread files for an eligible role after a summary. */
export function compactionEditable(
  control: ControlActions | undefined,
  roleId: string,
  set: Common_ControlSet | undefined,
  client: Common_AccountClient | undefined,
): boolean {
  return (
    client === "claude_code" &&
    !!control?.localRoleSettings() &&
    set !== undefined &&
    ((set !== "worker" && set !== "reviewer") || control.standingRole(roleId))
  );
}

export function useRoleCompaction(
  roleId: () => string,
  set: () => Common_ControlSet | undefined,
  client: () => Common_AccountClient,
) {
  const actions = useControlActions();
  return () =>
    compactionEditable(actions() ?? undefined, roleId(), set(), client());
}

export function RoleCompactionForm(props: {
  projectId: string;
  roleId: string;
  client: Common_AccountClient;
  current: Common_ControlRole;
  onClose: () => void;
}) {
  const actions = useControlActions();
  const notice = useNotice();
  const core = useCore();
  const discovery = () => memoryAvailable(core);
  const eligible = useRoleCompaction(
    () => props.roleId,
    () => props.current.set,
    () => props.client,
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
  const answer = createAnswerView(error, busy);
  const hintId = createUniqueId();
  const restartHint = hintId + "-restart";
  const correctionsHint = hintId + "-corrections";
  const [missingFiles, setMissingFiles] = createSignal(false);
  let advanced: HTMLDetailsElement | undefined;
  let restartInput: HTMLInputElement | undefined;
  let correctionsInput: HTMLInputElement | undefined;
  let checkbox: HTMLInputElement | undefined;
  onSettled(() => {
    focusQuietly(checkbox);
  });

  const save = async () => {
    const control = actions();
    if (!control || !eligible() || busy()) return;
    if (
      discovery() &&
      reread() &&
      (!restart().trim() || !corrections().trim())
    ) {
      setError(null);
      setMissingFiles(true);
      if (advanced) advanced.open = true;
      const missing = !restart().trim() ? restartInput : correctionsInput;
      missing?.focus();
      return;
    }
    setMissingFiles(false);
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
      <p class="role-reread-hint">{strings.control.projectCompaction.intro}</p>
      <p class="role-reread-hint">
        {strings.control.projectCompaction.optionalRole}
      </p>
      <Show when={core && discovery() && eligible()}>
        <MemoryDiscovery
          core={core!}
          scope={{ project_id: props.projectId, role_id: props.roleId }}
          disabled={
            busy() ||
            reread() !== !!props.current.idle_compaction ||
            restart() !== (props.current.restart_path ?? "") ||
            corrections() !== (props.current.corrections_path ?? "")
          }
          onSaved={props.onClose}
        />
      </Show>
      <label class="role-reread-toggle">
        <input
          ref={(element) => (checkbox = element)}
          type="checkbox"
          checked={reread()}
          disabled={!eligible() || busy()}
          onChange={(event) => {
            const enabled = event.currentTarget.checked;
            setReread(enabled);
            setMissingFiles(false);
            if (enabled && advanced) advanced.open = true;
          }}
        />
        <span>{text.rereadAfterCompaction}</span>
      </label>
      <MemoryAdvanced
        discover={discovery()}
        detailsRef={(element) => (advanced = element)}
      >
        <Show when={eligible() && reread()}>
          <Show
            when={
              missingFiles() && (!restart().trim() || !corrections().trim())
            }
          >
            <p class="core-error press-answer" role="alert" id={hintId}>
              {text.bothMemoryFiles}
            </p>
          </Show>
          <div class="single-agent-field">
            <label for={restartHint + "-input"}>{text.restartPath}</label>
            <input
              type="text"
              id={restartHint + "-input"}
              ref={(element) => (restartInput = element)}
              aria-describedby={
                missingFiles() && !restart().trim()
                  ? hintId + " " + restartHint
                  : restartHint
              }
              value={restart()}
              required={!discovery()}
              disabled={busy()}
              onInput={(event) => setRestart(event.currentTarget.value)}
            />
            <span class="muted" id={restartHint}>
              {text.restartPathHelp}
            </span>
          </div>
          <div class="single-agent-field">
            <label for={correctionsHint + "-input"}>
              {text.correctionsPath}
            </label>
            <input
              type="text"
              id={correctionsHint + "-input"}
              ref={(element) => (correctionsInput = element)}
              aria-describedby={
                missingFiles() && !corrections().trim()
                  ? hintId + " " + correctionsHint
                  : correctionsHint
              }
              value={corrections()}
              required={!discovery()}
              disabled={busy()}
              onInput={(event) => setCorrections(event.currentTarget.value)}
            />
            <span class="muted" id={correctionsHint}>
              {text.correctionsPathHelp}
            </span>
          </div>
          <p class="role-reread-hint">{text.rereadHint}</p>
        </Show>
      </MemoryAdvanced>
      <div class="approval-actions">
        <button type="submit" class="primary" disabled={busy() || !eligible()}>
          {text.save}
        </button>
        <button type="button" class="quiet" onClick={() => props.onClose()}>
          {text.cancel}
        </button>
      </div>
      <Show when={error()}>
        {(failure) => (
          <ErrorMessage error={failure().cause} place={answer.place} />
        )}
      </Show>
    </form>
  );
}
