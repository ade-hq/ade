// A project's role control in its «Настройки» (control.md section 10): one
// agent or a team (`project.set_agent_mode`), and the consents to spending
// past a plan (5.4), each with «Отозвать».
import type { JSX } from "@solidjs/web";
import {
  For,
  Show,
  createEffect,
  createSignal,
  createUniqueId,
  onSettled,
} from "solid-js";
import { canPickFolder, pickFolder } from "../accounts/folderPicker";
import { accountSettingsId } from "../accounts/AccountPlanStatus";
import { ClientName } from "../clients/ClientMark";
import { CoreNotReady } from "../data/core-source";
import type {
  ControlActions,
  CoreActions,
  Project,
} from "../data/projects-source";
import type {
  Common_AdapterAgentMode,
  Common_ControlConsent,
} from "../ipc/wire.generated";
import { Dropdown } from "../shell/Dropdown";
import { ChevronDown } from "../shell/icons";
import { useNotice } from "../shell/notice";
import { followInApp, settingsHref } from "../shell/section-list";
import { strings } from "../strings";
import { settingText } from "./settings-registry";
import {
  MemoryAdvanced,
  MemoryDiscovery,
  memoryAvailable,
} from "./MemoryDiscovery";
import { ErrorMessage, createAction, createAnswerView } from "./parts";
import "./control.css";

const text = strings.control;

const recordsDirectory = "compaction_records_directory";
const compactionSources = [
  "compaction_rule_paths",
  "compaction_decisions_path",
] as const;
const compactionSettings = [recordsDirectory, ...compactionSources] as const;

type CompactionSettingId = (typeof compactionSettings)[number];
type CompactionValues = Record<CompactionSettingId, string>;

function compactionText(value: unknown): string {
  if (Array.isArray(value)) {
    return value
      .filter((path): path is string => typeof path === "string")
      .join("\n");
  }
  return typeof value === "string" ? value : "";
}

export function ProjectCompaction(props: {
  projectId: string;
  core: CoreActions;
  sandbox?: boolean;
}) {
  const [opened, setOpened] = createSignal(false);
  const [reopened, setReopened] = createSignal(0);
  return (
    <details
      class="settings-section compaction-project"
      onToggle={(event) => {
        if (event.currentTarget.open) {
          if (opened()) setReopened((value) => value + 1);
          else setOpened(true);
        }
      }}
    >
      <summary>
        <h4>
          {text.role.compactionSettings}
          <ChevronDown />
        </h4>
      </summary>
      <Show when={opened() && props.projectId} keyed>
        {(projectId) => (
          <CompactionForm
            core={props.core}
            projectId={projectId}
            reopened={reopened()}
            sandbox={props.sandbox}
          />
        )}
      </Show>
    </details>
  );
}

function CompactionForm(props: {
  projectId: string;
  core: CoreActions;
  reopened: number;
  sandbox?: boolean;
}) {
  const action = createAction(props.core);
  const notice = useNotice();
  const idPrefix = createUniqueId();
  const [saved, setSaved] = createSignal<CompactionValues>();
  const [draft, setDraft] = createSignal<CompactionValues>();
  const [revision, setRevision] = createSignal(0);
  const discovery = () => !props.sandbox && memoryAvailable(props.core);
  const changed = (id: CompactionSettingId) => draft()?.[id] !== saved()?.[id];
  // Nobody pressed for the first reading, before which nothing is saved here.
  const answer = createAnswerView(
    action.error,
    () => action.running() && saved() !== undefined,
  );

  function client() {
    const connection = props.core.terminalClient();
    if (!connection) throw new CoreNotReady("disconnected");
    return connection;
  }

  const read = () =>
    action.run(async () => {
      const connection = client();
      const entries = await Promise.all(
        compactionSettings.map(async (id) => {
          const result = await connection.request("settings.get", {
            id,
            project_id: props.projectId,
          });
          return [id, compactionText(result.value)] as const;
        }),
      );
      const values = Object.fromEntries(entries) as CompactionValues;
      setSaved(values);
      setDraft(values);
    }, "shown");

  onSettled(() => {
    void read();
  });

  function edit(id: CompactionSettingId, value: string) {
    const values = draft();
    if (values) setDraft({ ...values, [id]: value });
  }

  function save() {
    const values = draft();
    if (!values || action.running() || !compactionSettings.some(changed))
      return;
    void action.run(async () => {
      const connection = client();
      // Sources must stop referring to an external folder before it is cleared.
      const order: readonly CompactionSettingId[] = values[
        recordsDirectory
      ].trim()
        ? compactionSettings
        : [...compactionSources, recordsDirectory];
      for (const id of order.filter(changed)) {
        const value = values[id].trim();
        const result = await connection.request("settings.set", {
          id,
          project_id: props.projectId,
          value:
            id === "compaction_rule_paths"
              ? value
                  .split("\n")
                  .map((path) => path.trim())
                  .filter(Boolean)
              : value || null,
        });
        const persisted = compactionText(result.value);
        // Keep successful writes if a later field fails. Retry the remaining edits.
        setSaved((previous) => previous && { ...previous, [id]: persisted });
        edit(id, persisted);
      }
      setRevision((value) => value + 1);
      notice.say(text.role.rereadSaved);
    });
  }

  function chooseFolder() {
    void action.run(async () => {
      const path = await pickFolder(settingText(recordsDirectory, "label"));
      if (path !== null) edit(recordsDirectory, path);
    });
  }

  return (
    <form
      class="core-form compaction-project-form"
      onSubmit={(event) => {
        event.preventDefault();
        save();
      }}
    >
      <p class="settings-intro">{text.projectCompaction.intro}</p>
      <p class="settings-intro">
        {discovery()
          ? text.projectCompaction.skipFiles
          : text.projectCompaction.optional}
      </p>
      <Show when={discovery()}>
        <MemoryDiscovery
          core={props.core}
          scope={{ project_id: props.projectId }}
          revision={revision() + props.reopened}
          disabled={
            action.running() || !draft() || compactionSettings.some(changed)
          }
          onSaved={() => void read()}
        />
      </Show>
      <MemoryAdvanced discover={discovery()}>
        <Show
          when={draft()}
          fallback={
            <Show when={!action.running()}>
              <button type="button" onClick={() => void read()}>
                {text.consents.retry}
              </button>
            </Show>
          }
        >
          <fieldset disabled={action.running()}>
            <For each={compactionSettings}>
              {(setting) => {
                const id = idPrefix + "-" + setting;
                const hintId = id + "-hint";
                const records = setting === recordsDirectory;
                return (
                  <div class="compaction-project-field">
                    <label for={id}>{settingText(setting, "label")}</label>
                    <Show when={!records}>
                      <span class="muted" id={hintId}>
                        {settingText(setting, "description")}
                      </span>
                    </Show>
                    <Show
                      when={setting === "compaction_rule_paths"}
                      fallback={
                        <div class="compaction-project-path">
                          <input
                            id={id}
                            type="text"
                            aria-describedby={records ? undefined : hintId}
                            value={draft()?.[setting] ?? ""}
                            onInput={(event) =>
                              edit(setting, event.currentTarget.value)
                            }
                          />
                          <Show when={records && canPickFolder()}>
                            <button type="button" onClick={chooseFolder}>
                              {text.projectCompaction.chooseFolder}
                            </button>
                          </Show>
                        </div>
                      }
                    >
                      <textarea
                        class="core-textarea"
                        id={id}
                        aria-describedby={hintId}
                        rows={2}
                        value={draft()?.[setting] ?? ""}
                        onInput={(event) =>
                          edit(setting, event.currentTarget.value)
                        }
                      />
                    </Show>
                  </div>
                );
              }}
            </For>
            <button type="submit" disabled={!compactionSettings.some(changed)}>
              {text.role.save}
            </button>
          </fieldset>
        </Show>
      </MemoryAdvanced>
      <Show when={action.error()}>
        {(failure) => <ErrorMessage error={failure()} place={answer.place} />}
      </Show>
    </form>
  );
}

/** «Режим проекта»: «Один агент» or «Команда». */
export function ProjectMode(props: {
  project: Project;
  actions: ControlActions;
}) {
  const notice = useNotice();
  const labelId = createUniqueId();
  const hintId = createUniqueId();
  const [busy, setBusy] = createSignal(false);
  const [error, setError] = createSignal<{ cause: unknown } | null>(null);
  const answer = createAnswerView(error, busy);
  const mode = (): Common_AdapterAgentMode =>
    props.project.agent_mode ?? "single";
  const change = async (next: Common_AdapterAgentMode) => {
    if (next === mode()) return;
    setBusy(true);
    setError(null);
    try {
      await props.actions.setAgentMode(props.project.id, next);
      notice.say(text.mode.changed(text.mode[next]));
    } catch (cause) {
      setError({ cause });
    } finally {
      setBusy(false);
    }
  };
  return (
    <section
      class="settings-section control-project-mode"
      aria-labelledby={labelId}
    >
      <h4 id={labelId}>{settingText("agent_mode", "label")}</h4>
      <div class="settings-group">
        <div class="settings-row">
          <span class="settings-row-text">
            <span>{settingText("agent_mode", "description")}</span>
            <span id={hintId} class="muted">
              {mode() === "team" ? text.mode.teamHint : text.mode.singleHint}
            </span>
          </span>
          <Dropdown
            label={settingText("agent_mode", "label")}
            labelledBy={labelId}
            describedBy={hintId}
            value={mode()}
            disabled={busy()}
            saving={busy()}
            options={(["single", "team"] as const).map((value) => ({
              value,
              label: text.mode[value],
              hint:
                value === "team" ? text.mode.teamHint : text.mode.singleHint,
            }))}
            onChange={(value) => void change(value)}
          />
        </div>
      </div>
      <Show when={error()}>
        {(failure) => (
          <ErrorMessage
            error={failure().cause}
            place={answer.place}
            // control.md 6.2: `single` with more than one live role.
            texts={(code, details) =>
              code === "conflict" && details.state === "several_roles"
                ? text.mode.severalRoles
                : undefined
            }
          />
        )}
      </Show>
    </section>
  );
}

function ConsentItem(props: {
  consent: Common_ControlConsent;
  actions: ControlActions;
  busy: boolean;
  onRevoke: (consent: Common_ControlConsent, label: string) => void;
  /** Why this consent was not revoked. */
  children: JSX.Element;
}) {
  const account = () => props.actions.account(props.consent.account_id);
  const label = () => account()?.label ?? text.consents.removedAccount;
  const paidWork = strings.control.consents.paidWork;
  const overage = () => {
    const known = account();
    return known?.kind === "subscription" ? known.overage : undefined;
  };
  const href = () =>
    `${settingsHref("accounts")}#${accountSettingsId(props.consent.account_id)}`;
  return (
    <li
      class="control-item settings-row"
      data-consent={props.consent.account_id}
    >
      <span class="control-item-text settings-row-text">
        <span class="control-item-head">
          <span class="control-item-name" translate="no">
            <Show when={account()} fallback={label()}>
              {(known) => (
                <ClientName client={known().client}>{known().label}</ClientName>
              )}
            </Show>
          </span>
          <Show when={!props.consent.in_force}>
            <span class="ov-badge" data-status="warn">
              {text.consents.notInForceBadge}
            </span>
          </Show>
        </span>
        <span class="muted">
          <Show when={overage()}>
            {(value) => (
              <>
                {paidWork[value()]}
                <Show when={value() === "unknown"}>
                  {". "}
                  <a
                    href={href()}
                    onClick={(event) => followInApp(event, href())}
                  >
                    {paidWork.accountSettings}
                  </a>
                </Show>
                {" · "}
              </>
            )}
          </Show>
          {text.consents.since(
            props.consent.consented_at,
            props.consent.in_force,
          )}
        </span>
        <Show when={!props.consent.in_force}>
          <span class="muted">{text.consents.notInForceWhy}</span>
        </Show>
      </span>
      <button
        type="button"
        disabled={props.busy}
        aria-label={text.consents.revokeLabel(label())}
        onClick={() => props.onRevoke(props.consent, label())}
      >
        {text.consents.revoke}
      </button>
      {props.children}
    </li>
  );
}

/** The project's paid-work permissions, read each time the tab opens. */
export function ProjectConsents(props: {
  projectId: string;
  actions: ControlActions;
  open: boolean;
}) {
  const notice = useNotice();
  const heading = createUniqueId();
  const [consents, setConsents] = createSignal<
    readonly Common_ControlConsent[] | null
  >(null);
  const [failed, setFailed] = createSignal(false);
  const [retry, setRetry] = createSignal(0);
  const [busy, setBusy] = createSignal(false);
  const [error, setError] = createSignal<{ cause: unknown } | null>(null);
  const answer = createAnswerView(error, busy);
  let title: HTMLHeadingElement | undefined;
  let list: HTMLUListElement | undefined;

  createEffect(
    () => [props.open, props.projectId, props.actions, retry()] as const,
    ([open, projectId, actions]) => {
      if (!open) return;
      let current = true;
      setFailed(false);
      actions.consents(projectId).then(
        (found) => {
          if (current) setConsents(found);
        },
        () => {
          if (current) setFailed(true);
        },
      );
      return () => {
        current = false;
      };
    },
  );

  const revoke = async (consent: Common_ControlConsent, label: string) => {
    const index = consents()?.indexOf(consent) ?? 0;
    answer.pressed(consent.account_id);
    setBusy(true);
    setError(null);
    try {
      setConsents(
        await props.actions.setConsent(
          props.projectId,
          consent.account_id,
          false,
        ),
      );
      notice.say(text.consents.revoked(label));
      onSettled(() => {
        const buttons = list?.isConnected
          ? list.querySelectorAll<HTMLButtonElement>("button")
          : undefined;
        const next = buttons?.[Math.min(index, buttons.length - 1)];
        (next ?? title)?.focus();
      });
    } catch (cause) {
      setError({ cause });
    } finally {
      setBusy(false);
    }
  };

  return (
    // ADE-183: a card like «Слияние», its title inside it: WebKit drew a
    // fieldset's legend on the card's top border. A group, as the fieldset was.
    <section
      class="settings-section control-consents"
      role="group"
      aria-labelledby={heading}
    >
      <h4 id={heading} ref={(element) => (title = element)} tabindex="-1">
        {text.consents.title}
      </h4>
      <p class="muted control-hint">
        {settingText("project_overage", "description")}
      </p>
      <Show when={failed()}>
        <p class="muted" role="status">
          {text.consents.failed}{" "}
          <button
            type="button"
            class="ov-button quiet"
            onClick={() => setRetry((value) => value + 1)}
          >
            {text.consents.retry}
          </button>
        </p>
      </Show>
      <Show when={consents()}>
        {(found) => (
          <Show
            when={found().length > 0}
            fallback={
              <div class="settings-group">
                <p class="settings-row">{text.consents.empty}</p>
              </div>
            }
          >
            <ul
              class="control-list settings-group"
              aria-labelledby={heading}
              ref={(element) => (list = element)}
            >
              <For each={found()} keyed={(item) => item.account_id}>
                {(consent) => (
                  <ConsentItem
                    consent={consent()}
                    actions={props.actions}
                    busy={busy()}
                    onRevoke={(item, label) => void revoke(item, label)}
                  >
                    <Show when={answer.at(consent().account_id) && error()}>
                      {(failure) => (
                        <ErrorMessage
                          error={failure().cause}
                          place={answer.place}
                        />
                      )}
                    </Show>
                  </ConsentItem>
                )}
              </For>
            </ul>
          </Show>
        )}
      </Show>
    </section>
  );
}
