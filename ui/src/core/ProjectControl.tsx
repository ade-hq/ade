// A project's role control in its «Настройки» (control.md section 10): one
// agent or a team (`project.set_agent_mode`), and the consents to spending
// past a plan (5.4), each with «Отозвать».
import {
  For,
  Show,
  createEffect,
  createSignal,
  createUniqueId,
  onSettled,
} from "solid-js";
import { ClientName } from "../clients/ClientMark";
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
import { useNotice } from "../shell/notice";
import { strings } from "../strings";
import { settingText } from "./settings-registry";
import { createAction, ErrorMessage } from "./parts";
import "./control.css";

const text = strings.control;

const compactionSettings = [
  "compaction_records_directory",
  "compaction_rule_paths",
  "compaction_decisions_path",
] as const;

export function ProjectCompaction(props: {
  projectId: string;
  core: CoreActions;
}) {
  const [open, setOpen] = createSignal(false);
  return (
    <details
      class="settings-section"
      onToggle={(event) => setOpen(event.currentTarget.open)}
    >
      <summary>{text.role.rereadAfterCompaction}</summary>
      <Show when={open()}>
        <For each={compactionSettings}>
          {(id) => (
            <CompactionSetting
              id={id}
              core={props.core}
              projectId={props.projectId}
            />
          )}
        </For>
      </Show>
    </details>
  );
}

function CompactionSetting(props: {
  id: (typeof compactionSettings)[number];
  projectId: string;
  core: CoreActions;
}) {
  const id = createUniqueId();
  const action = createAction(props.core);
  const notice = useNotice();
  const [value, setValue] = createSignal<string | undefined>(undefined);
  const list = () => props.id === "compaction_rule_paths";
  const update = (value: unknown) => {
    setValue(
      Array.isArray(value)
        ? value
            .filter((path): path is string => typeof path === "string")
            .join("\n")
        : typeof value === "string"
          ? value
          : "",
    );
  };
  const read = () =>
    action.run(async () => {
      const result = await props.core
        .terminalClient()
        ?.request("settings.get", {
          id: props.id,
          project_id: props.projectId,
        });
      if (result) update(result.value);
    });
  onSettled(() => {
    void read();
  });
  const save = () =>
    action.run(async () => {
      const edited = value()?.trim() ?? "";
      const result = await props.core
        .terminalClient()
        ?.request("settings.set", {
          id: props.id,
          project_id: props.projectId,
          value: list()
            ? edited
                .split("\n")
                .map((path) => path.trim())
                .filter(Boolean)
            : edited || null,
        });
      if (result) {
        update(result.value);
        notice.say(text.role.rereadSaved);
      }
    });
  return (
    <form
      class="core-form compaction-project-field"
      onSubmit={(event) => {
        event.preventDefault();
        void save();
      }}
    >
      <label for={id}>{settingText(props.id, "label")}</label>
      <span class="muted" id={`${id}-hint`}>
        {settingText(props.id, "description")}
      </span>
      <Show
        when={value() !== undefined}
        fallback={
          <button
            type="button"
            disabled={action.running()}
            onClick={() => void read()}
          >
            {text.consents.retry}
          </button>
        }
      >
        <Show
          when={list()}
          fallback={
            <input
              id={id}
              type="text"
              aria-describedby={`${id}-hint`}
              value={value() ?? ""}
              onInput={(event) => setValue(event.currentTarget.value)}
            />
          }
        >
          <textarea
            id={id}
            aria-describedby={`${id}-hint`}
            value={value() ?? ""}
            onInput={(event) => setValue(event.currentTarget.value)}
          />
        </Show>
        <button type="submit" disabled={action.running()}>
          {text.role.save}
        </button>
      </Show>
      <Show when={action.error()}>
        {(failure) => <ErrorMessage error={failure()} />}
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
}) {
  const account = () => props.actions.account(props.consent.account_id);
  const label = () => account()?.label ?? text.consents.removedAccount;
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
          {/* ADE-167: a badge; its reason is the title a pointer shows, the
              line below on a phone, and the text a screen reader reads. */}
          <Show when={!props.consent.in_force}>
            <span
              class="ov-badge"
              data-status="warn"
              title={text.consents.notInForceWhy}
              aria-hidden="true"
            >
              {text.consents.notInForceBadge}
            </span>
            <span class="visually-hidden">{text.consents.notInForce}</span>
          </Show>
        </span>
        <span class="muted">
          {strings.accounts.overage[props.consent.overage]}
          {" · "}
          {text.consents.since(props.consent.consented_at)}
        </span>
        {/* A phone has no hover to show the badge's title. */}
        <Show when={!props.consent.in_force}>
          <span class="muted control-item-why" aria-hidden="true">
            {text.consents.notInForceWhy}
          </span>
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
    </li>
  );
}

/** «Траты сверх плана»: the project's consents, read each time the tab opens. */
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
                  />
                )}
              </For>
            </ul>
          </Show>
        )}
      </Show>
      <Show when={error()}>
        {(failure) => <ErrorMessage error={failure().cause} />}
      </Show>
    </section>
  );
}
