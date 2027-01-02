// «Новый проект» on a core with `create_project` (projects.md): the agents
// step with the «Команда» or «Один агент» choice, each role's client,
// account and model, and the standing roles a team adds; the plan the core
// reads (`project.plan`) with its problems and the repository it approves;
// one «Да», kept in the draft exactly as sent until the core answers it;
// then the creation's steps, its failure with the next action, a retry or
// another account under a new approval, and cancel while it runs.
import {
  For,
  Show,
  createEffect,
  createMemo,
  createSignal,
  createUniqueId,
  onCleanup,
  onSettled,
  untrack,
} from "solid-js";
import { ceilingText } from "../accounts/gates";
import {
  ModelPicker,
  createModelOptions,
  heldModelOptions,
} from "../clients/ModelPicker";
import { ExtraChargesDialog } from "../accounts/ExtraCharges";
import { leftAccounts } from "../accounts/extra-charges";
import { SettingsSwitch } from "../components/SettingsSwitch";
import { RoleFieldRow } from "../core/RoleFieldRow";
import {
  antigravityCloudWarning,
  usesAccountLaunchOrder,
} from "../core/launch-account";
import { LocalServerField } from "../core/LocalServerField";
import { createClientChoice, type ClientChoice } from "../clients/ClientChoice";
import { ClientName } from "../clients/ClientMark";
import { HooksQuestion } from "../clients/HooksQuestion";
import { modelIdAttributes, modelName } from "../clients/model-name";
import { ErrorMessage, createAnswerView } from "../core/parts";
import type {
  AccountActions,
  CreationActions,
  Project,
} from "../data/projects-source";
import { PathSegments } from "../core/parts";
import { CoreError, newOpId } from "../ipc/client";
import type { Args } from "../ipc/wire";
import type {
  Common_Account,
  Common_AccountClient,
  Common_ProjectCreatePlan,
  Common_ProjectCreation,
} from "../ipc/wire.generated";
import { Dropdown } from "../shell/Dropdown";
import { requireFreshEnter, type Hold } from "../shell/press";
import { strings } from "../strings";
import {
  FirstTaskField,
  IntroductionField,
  RoleTextField,
} from "../team/FirstMessage";
import type { AddedKind, Introduced } from "../team/first-message";
import { maxRoleName } from "../team/roles";
import {
  availableRoleName,
  roleAreaNames,
  roleAreas,
  standingReasons,
} from "../team/team-source";
import { ClientSetup } from "./ClientSetup";
import {
  accountsToName,
  addedTitle,
  agentIntroduction,
  canDeferStarts,
  clientsToSetUp,
  creationLine,
  deferHint,
  draftArgs,
  failedLine,
  failureActions,
  failureText,
  failedStart,
  fullList,
  isGitConfigProblem,
  planChanges,
  isSetUp,
  leftProblem,
  uncheckedChargeProblem,
  repositoryChanges,
  plannedSteps,
  problemActions,
  problemRole,
  problemText,
  repositoryLine,
  roleTitle,
  setupLabel,
  signedIn,
  stepName,
  writeLine,
  type ProblemAction,
} from "./creation";
import {
  changeAddedPick,
  changeAgent,
  changeDraft,
  clearDraft,
  draft,
  newPick,
  startsNobody,
  type AddedRole,
  type AgentKey,
  type AgentMode,
  type AgentPick,
  type Approval,
  type RoleDraft,
} from "./draft";
import { createPlanCheck } from "./plan-check";
import type { WizardStep } from "./wizard-nav";

const text = strings.wizard.core;

/** Focus after what is drawn now has settled. */
function focusOn(id: string) {
  onSettled(() => document.getElementById(id)?.focus());
}

const focusWithin = (id: string) =>
  document.getElementById(id)?.contains(document.activeElement) === true;

interface Member {
  key: AgentKey;
  name: string;
  hint: string;
  now: boolean;
}

function members(mode: AgentMode): Member[] {
  const agents = strings.wizard.agents;
  return mode === "single"
    ? [{ key: "agent", name: "Agent", hint: text.agentHint, now: true }]
    : [
        { key: "pm", name: agents.pm, hint: agents.pmHint, now: true },
        {
          key: "lead",
          name: agents.development,
          hint: agents.developmentHint,
          now: false,
        },
      ];
}

function accountHint(account: Common_Account): string | undefined {
  if (account.sign_in.state === "signed_out")
    return strings.core.unusable.signed_out;
  return account.limit_ceiling_percent == null
    ? undefined
    : ceilingText(account, true);
}

/** The longest introduction of a single agent the core takes (projects.md 1.2). */
const maxAgentIntroduction = 4_000;

/** The single agent's introduction, read with the person's first message. */
function AgentIntroductionField(props: {
  client: Common_AccountClient;
  control: boolean;
  prompt: string | null;
  onPrompt: (prompt: string) => void;
}) {
  return (
    <RoleTextField
      label={text.agentIntroduction}
      hint={
        // The core passes it to every client (adapters.md 4.6), and no real run has shown yet that
        // Antigravity reads it.
        props.client === "antigravity"
          ? text.agentIntroductionUnchecked
          : text.agentIntroductionHint
      }
      maxLength={maxAgentIntroduction}
      value={props.prompt ?? agentIntroduction(props.control)}
      onInput={props.onPrompt}
    />
  );
}

function AgentRow(props: {
  /** The row's mark for tests and styles: the role's key, or `added-<n>`. */
  agent: string;
  name: string;
  hint: string;
  now: boolean;
  /** Whose introduction is its first message; null for the single agent. */
  introduction: Introduced | null;
  control: boolean;
  pick: AgentPick;
  busy: boolean;
  onPick: (patch: Partial<AgentPick>) => void;
  /** An added role can leave the team again. */
  onRemove?: () => void;
  /** How often a role at or above this row has left: it then shows another one. */
  moved?: number;
  accounts: readonly Common_Account[];
  choice: ClientChoice;
  actions: AccountActions | null;
  /** The wizard's press: the rows stand over its buttons. */
  hold: Hold;
  /** Its settings are open at once: the plan sent the person to this role. */
  open?: boolean;
}) {
  const [open, setOpen] = createSignal(untrack(() => props.open === true));
  // Read from the pick each time: a row shows another role once one above left.
  const local = () => Boolean(props.pick.local);
  const source = strings.terminal.single.local.source;
  const ids = {
    fields: createUniqueId(),
    client: createUniqueId(),
    account: createUniqueId(),
    accountHint: createUniqueId(),
    setup: createUniqueId(),
    add: createUniqueId(),
  };
  const options = heldModelOptions(
    createModelOptions(
      () => props.actions,
      () =>
        // A closed row that starts Codex now still says what Codex will ask.
        !local() && (open() || (props.now && props.pick.client === "codex"))
          ? {
              client: props.pick.client,
              account_id: props.pick.account || undefined,
            }
          : undefined,
    ),
    props.hold,
  );
  const own = () =>
    props.accounts.filter((account) => account.client === props.pick.client);
  const accountLabel = () =>
    own().find((account) => account.id === props.pick.account)?.label ??
    text.launchOrder;
  // The client whose accounts are open here; another choice closes them.
  const [settingUp, setSettingUp] = createSignal<Common_AccountClient | null>(
    null,
  );
  const setup = () => settingUp() === props.pick.client;
  const [defaultOffer, setDefaultOffer] = createSignal(false);
  createEffect(
    () => setup() && !defaultOffer() && own().some(signedIn),
    (done) => {
      if (!done) return;
      const within = focusWithin(ids.setup);
      setSettingUp(null);
      if (within) focusOn(ids.account);
    },
  );
  return (
    <li class="wizard-member wizard-member-core" data-agent={props.agent}>
      <span class="wizard-member-name">{props.name}</span>
      <span class="wizard-member-hint">{props.hint}</span>
      <span
        class="wizard-member-model"
        {...modelIdAttributes(props.pick.model.trim())}
      >
        <ClientName client={props.pick.client}>
          <span>
            {local()
              ? [source, props.pick.local?.model].filter(Boolean).join(" · ")
              : [
                  strings.accounts.clients[props.pick.client],
                  modelName(props.pick.model.trim()) ||
                    // ADE-817: OpenCode has no default to speak of.
                    (props.pick.client === "open_code2"
                      ? ""
                      : text.modelDefault),
                  accountLabel(),
                ]
                  .filter(Boolean)
                  .join(", ")}
          </span>
        </ClientName>
      </span>
      <span class="wizard-member-state">
        {props.now ? text.startsNow : text.waits}
      </span>
      <span class="wizard-member-remove wizard-member-buttons">
        <button
          type="button"
          class="ov-button"
          aria-expanded={open() ? "true" : "false"}
          aria-controls={ids.fields}
          aria-label={text.configure(props.name)}
          onClick={() => setOpen(!open())}
        >
          {text.configureShort}
        </button>
        <Show when={props.onRemove}>
          {(remove) => (
            <button
              type="button"
              class="ov-button"
              aria-label={text.removeRole(props.name)}
              onClick={() => remove()()}
            >
              {text.removeShort}
            </button>
          )}
        </Show>
      </span>
      <Show when={!local()}>
        <HooksQuestion live={options} />
      </Show>
      <div
        id={ids.fields}
        class="wizard-agent-fields role-fields"
        hidden={!open()}
      >
        <Show
          when={local() || props.choice.local() || props.choice.localPending()}
        >
          <SettingsSwitch
            class={
              local() || props.choice.local()
                ? "role-model-server"
                : "role-model-server local-pending"
            }
            label={source}
            checked={local()}
            disabled={props.busy}
            onChange={(enabled) => {
              const { client, account, model, effort, before } = props.pick;
              const none = {
                client: "open_code2" as const,
                account: "",
                model: "",
                effort: "",
              };
              props.onPick(
                enabled
                  ? {
                      local: { address: "", model: "" },
                      before: {
                        client,
                        account,
                        model,
                        effort: effort ?? "",
                      },
                      ...none,
                    }
                  : {
                      local: undefined,
                      before: undefined,
                      ...(before ?? none),
                    },
              );
            }}
          />
          <Show when={props.choice.local()}>
            {(support) => (
              <Show when={local() ? `after ${props.moved ?? 0}` : false} keyed>
                <LocalServerField
                  support={support()}
                  initial={untrack(() => props.pick.local)}
                  client={() => props.actions?.localServerClient?.()}
                  busy={props.busy}
                  change={(choice) =>
                    props.onPick({
                      local: choice ?? { address: "", model: "" },
                    })
                  }
                />
              </Show>
            )}
          </Show>
        </Show>
        <Show when={!local()}>
          <RoleFieldRow class="wizard-role-fields">
            <div class="single-agent-field">
              <label for={ids.client}>{text.client}</label>
              <Dropdown
                id={ids.client}
                label={text.client}
                value={props.pick.client}
                options={props.choice.options(props.pick.client, true)}
                onChange={(client) =>
                  props.onPick({ client, account: "", model: "", effort: "" })
                }
              />
            </div>
            <div class="single-agent-field">
              <label for={ids.account}>{text.account}</label>
              <Dropdown
                id={ids.account}
                fullValueTitle
                label={text.account}
                describedBy={own().length === 0 ? ids.accountHint : undefined}
                value={props.pick.account}
                options={[
                  { value: "", label: strings.terminal.single.launchOrder },
                  ...own().map((account) => ({
                    value: account.id,
                    label: account.label,
                    hint: accountHint(account),
                  })),
                ]}
                onChange={(account) => props.onPick({ account })}
              />
              <Show
                when={antigravityCloudWarning(
                  own().find((account) => account.id === props.pick.account),
                )}
              >
                {(line) => <p class="role-launch-cost">{line()}</p>}
              </Show>
              <Show when={own().length === 0}>
                <p id={ids.accountHint} class="role-hint">
                  {text.problem.noAccount(
                    strings.accounts.clients[props.pick.client],
                  )}
                </p>
                <button
                  id={ids.add}
                  type="button"
                  class="ov-button wizard-add"
                  onClick={() => {
                    setSettingUp(props.pick.client);
                    focusOn(ids.setup);
                  }}
                >
                  {text.setup.add}
                </button>
              </Show>
            </div>
          </RoleFieldRow>
          <Show when={setup()}>
            <ClientSetup
              id={ids.setup}
              client={props.pick.client}
              actions={props.actions}
              onDefaultOffer={setDefaultOffer}
              onClose={() => {
                setSettingUp(null);
                focusOn(own().length === 0 ? ids.add : ids.account);
              }}
            />
          </Show>
          <Show when={props.pick.client} keyed>
            {(_client) => (
              <RoleFieldRow class="wizard-role-fields">
                <ModelPicker
                  roleLayout
                  launchOrder={usesAccountLaunchOrder(own(), {
                    account: props.pick.account,
                  })}
                  live={options}
                  model={props.pick.model}
                  effort={props.pick.effort}
                  onModel={(model) => props.onPick({ model, effort: "" })}
                  onEffort={(effort) => props.onPick({ effort })}
                />
              </RoleFieldRow>
            )}
          </Show>
        </Show>
        <Show
          when={props.introduction}
          fallback={
            <AgentIntroductionField
              client={props.pick.client}
              control={props.control}
              prompt={props.pick.prompt}
              onPrompt={(prompt) => props.onPick({ prompt })}
            />
          }
        >
          {(kind) => (
            <FirstTaskField
              kind={kind()}
              control={props.control}
              prompt={props.pick.prompt}
              hint={
                props.now ? text.firstTaskNow(props.name) : text.firstTaskHint
              }
              emptyHint={props.now ? text.firstTaskNone(props.name) : undefined}
              onPrompt={(prompt) => props.onPick({ prompt })}
            />
          )}
        </Show>
      </div>
    </li>
  );
}

const newRole: RoleDraft = {
  area: "design",
  name: "",
  reason: "",
  introduction: "worker",
  prompt: null,
};

/**
 * A standing role for a team on the real core (projects.md 1): its area,
 * its editable name, why it stands and its first message. Its
 * client, account and model are set on its row, as the fixed roles' are.
 */
function AddRoleForm(props: {
  titleId: string;
  /** The titles already in the team: a second one of a name is refused. */
  taken: readonly string[];
  control: boolean;
  onAdd: (role: AddedRole) => void;
  onCancel: () => void;
}) {
  const form = strings.team.roleForm;
  const ids = {
    area: createUniqueId(),
    name: createUniqueId(),
    nameHint: createUniqueId(),
    reason: createUniqueId(),
    error: createUniqueId(),
  };
  // In the draft, so a closed window does not lose a role half typed.
  const role = () => draft().adding ?? newRole;
  const change = (patch: Partial<RoleDraft>) =>
    changeDraft({ adding: { ...role(), ...patch } });
  const area = () => role().area;
  const name = () =>
    role().nameEdited || role().name
      ? role().name
      : availableRoleName(roleAreaNames[area()], props.taken);
  const reason = () => role().reason;
  const kind = () => role().introduction;
  const prompt = () => role().prompt;
  const [checked, setChecked] = createSignal(false);
  const title = () => name().trim();
  const nameError = () => {
    if (!title()) return form.errors.empty;
    if (title().length > maxRoleName) return form.errors.long;
    if (props.taken.includes(title())) return form.errors.taken(title());
    return null;
  };
  const error = () => nameError() ?? (reason() ? null : form.errors.reason);
  const submit = () => {
    setChecked(true);
    const chosen = reason();
    if (error() || !chosen) {
      onSettled(() =>
        document.getElementById(nameError() ? ids.name : ids.reason)?.focus(),
      );
      return;
    }
    props.onAdd({
      area: area(),
      name: title(),
      reason: chosen,
      introduction: kind(),
      pick: { ...newPick(), prompt: prompt() },
    });
  };
  return (
    <section class="role-plan wizard-add-role" aria-labelledby={props.titleId}>
      <h4 id={props.titleId} tabindex="-1">
        {text.addRole}
      </h4>
      <div class="wizard-agent-fields">
        <div class="single-agent-field">
          <label for={ids.area}>{form.area}</label>
          <Dropdown
            id={ids.area}
            label={form.area}
            value={area()}
            options={roleAreas.map((value) => ({
              value,
              label: form.areas[value],
              hint: form.areaHints[value],
            }))}
            onChange={(area) => change({ area })}
          />
        </div>
        <div class="single-agent-field">
          <label for={ids.name}>{form.name}</label>
          <input
            id={ids.name}
            class="role-input"
            maxlength={maxRoleName}
            autocomplete="off"
            aria-describedby={ids.nameHint}
            aria-invalid={checked() && nameError() ? "true" : undefined}
            value={name()}
            onInput={(event) =>
              change({ name: event.currentTarget.value, nameEdited: true })
            }
          />
          <p id={ids.nameHint} class="role-hint">
            {form.nameHint}
          </p>
        </div>
        <div class="single-agent-field">
          <label for={ids.reason}>{form.reason}</label>
          <Dropdown
            id={ids.reason}
            label={form.reason}
            value={reason()}
            options={[
              { value: "", label: text.pickReason, disabled: true },
              ...standingReasons.map((value) => ({
                value,
                label: form.reasons[value],
              })),
            ]}
            onChange={(value) => {
              if (value) change({ reason: value });
            }}
          />
        </div>
        <Show when={props.control}>
          <IntroductionField
            kind={kind()}
            onKind={(introduction: AddedKind) => change({ introduction })}
          />
        </Show>
        <FirstTaskField
          kind={kind()}
          control={props.control}
          prompt={prompt()}
          hint={text.firstTaskHint}
          onPrompt={(prompt) => change({ prompt })}
        />
      </div>
      <Show when={checked() && error()}>
        {(message) => (
          <p id={ids.error} class="role-error" role="alert">
            {message()}
          </p>
        )}
      </Show>
      <div class="wizard-problem-actions">
        <button type="button" class="team-confirm" onClick={submit}>
          {form.confirm}
        </button>
        <button type="button" onClick={() => props.onCancel()}>
          {form.cancel}
        </button>
      </div>
    </section>
  );
}

/** The agents step on the real core: the mode, then each role that is made. */
export function CoreAgentsStep(props: {
  accounts: AccountActions | null;
  /** The core offers role control (control.md 3.3). */
  control: boolean;
  /** The project is being added: its answer clears the draft, so none is given. */
  busy: boolean;
  hold: Hold;
  /** The role the plan sent the person to, by its key. */
  openRole: string | null;
}) {
  const ids = {
    mode: createUniqueId(),
    modeLabel: createUniqueId(),
    add: createUniqueId(),
    form: createUniqueId(),
  };
  const accounts = props.hold(() => props.accounts?.list() ?? []);
  const choice = createClientChoice(
    () => props.accounts,
    () => true,
    true,
  );
  const adding = createMemo(() => draft().adding !== null);
  /** By the position of an added row, as the rows are keyed. */
  const [moved, setMoved] = createSignal<number[]>([]);
  // The rows follow the mode alone: rebuilt on every change of the draft,
  // they would lose the field being typed in and their open settings.
  const mode = createMemo(() => draft().mode);
  const team = createMemo(() => members(mode()));
  const titles = () => [
    ...team().map((member) => member.name),
    ...draft().added.map(addedTitle),
  ];
  return (
    <div class="wizard-team-step">
      <p id={ids.modeLabel} class="visually-hidden">
        {text.mode}
      </p>
      <div
        class="choices wizard-modes"
        role="radiogroup"
        aria-labelledby={ids.modeLabel}
      >
        <For each={["team", "single"] as const}>
          {(choice) => (
            <label class="choice">
              <input
                type="radio"
                name={ids.mode}
                value={choice}
                checked={!startsNobody() && draft().mode === choice}
                disabled={props.busy}
                onChange={() => changeDraft({ mode: choice, nobody: false })}
              />
              <span class="choice-text">
                <span class="choice-label">
                  {choice === "team" ? text.team : text.single}
                </span>
                <span class="choice-detail">
                  {choice === "team" ? text.teamHint : text.singleHint}
                </span>
              </span>
            </label>
          )}
        </For>
        <Show when={draft().code === "existing"}>
          <label class="choice">
            <input
              type="radio"
              name={ids.mode}
              value="nobody"
              checked={startsNobody()}
              disabled={props.busy}
              onChange={() => changeDraft({ nobody: true })}
            />
            <span class="choice-text">
              <span class="choice-label">{text.nobody}</span>
              <span class="choice-detail">{text.nobodyHint}</span>
            </span>
          </label>
        </Show>
      </div>
      <Show when={!startsNobody()}>
        <ul class="wizard-team-list" aria-label={strings.wizard.agents.team}>
          <For each={team()}>
            {(member) => (
              <AgentRow
                busy={props.busy}
                agent={member.key}
                name={member.name}
                hint={member.hint}
                now={member.now}
                introduction={member.key === "agent" ? null : member.key}
                control={props.control}
                pick={draft().agents[member.key]}
                onPick={(patch) => changeAgent(member.key, patch)}
                accounts={accounts()}
                choice={choice}
                actions={props.accounts}
                hold={props.hold}
                open={props.openRole === member.key}
              />
            )}
          </For>
          <Show when={mode() === "team"}>
            {/* By position, so a row keeps its open settings while it is edited. */}
            <For each={draft().added} keyed={false}>
              {(role, index) => (
                <AgentRow
                  busy={props.busy}
                  agent={`added-${index}`}
                  name={addedTitle(role())}
                  hint={text.standing(text.reasons[role().reason])}
                  now={false}
                  introduction={role().introduction}
                  control={props.control}
                  pick={role().pick}
                  onPick={(patch) => changeAddedPick(index, patch)}
                  moved={moved()[index]}
                  onRemove={() => {
                    setMoved((counts) =>
                      draft().added.map(
                        (_, at) => (counts[at] ?? 0) + (at >= index ? 1 : 0),
                      ),
                    );
                    changeDraft({
                      added: draft().added.filter((_, at) => at !== index),
                    });
                    focusOn(ids.add);
                  }}
                  accounts={accounts()}
                  choice={choice}
                  actions={props.accounts}
                  hold={props.hold}
                />
              )}
            </For>
          </Show>
        </ul>
      </Show>
      <Show when={mode() === "team" && !startsNobody()}>
        <Show
          when={adding()}
          fallback={
            <button
              id={ids.add}
              type="button"
              class="ov-button wizard-add"
              onClick={() => {
                changeDraft({ adding: newRole });
                focusOn(ids.form);
              }}
            >
              {text.addRole}
            </button>
          }
        >
          <AddRoleForm
            titleId={ids.form}
            taken={titles()}
            control={props.control}
            onAdd={(role) => {
              changeDraft({ added: [...draft().added, role], adding: null });
              focusOn(ids.add);
            }}
            onCancel={() => {
              changeDraft({ adding: null });
              focusOn(ids.add);
            }}
          />
        </Show>
        <p class="role-hint">{strings.wizard.agents.workers}</p>
      </Show>
    </div>
  );
}

interface Planned {
  plan: Common_ProjectCreatePlan;
  plan_hash: string;
}

/** What the plan card shows: the draft's plan, or a continue's under a new «Да». */
type Review =
  | { kind: "new" }
  | { kind: "continue"; creationId: string }
  | {
      kind: "choose";
      creationId: string;
      key: string;
      accountId: string | null;
    };

function isPlan(value: unknown): value is Common_ProjectCreatePlan {
  return (
    typeof value === "object" &&
    value !== null &&
    "writes" in value &&
    "problems" in value
  );
}

function newer(
  a: Common_ProjectCreation | null | undefined,
  b: Common_ProjectCreation | null | undefined,
): Common_ProjectCreation | null {
  if (!a) return b ?? null;
  if (!b) return a;
  return a.updated_at >= b.updated_at ? a : b;
}

/** The plan a creation stopped with when its repository moved after «Да». */
function changedPlan(
  creation: Common_ProjectCreation | null,
): Common_ProjectCreatePlan | null {
  const error = creation?.state === "failed" ? creation.failure?.error : null;
  return error?.code === "plan_changed" && isPlan(error.details.plan)
    ? error.details.plan
    : null;
}

/** The lines of what changed between two plans, read as one list. */
function ChangeList(props: { lines: readonly string[] }) {
  return (
    <Show when={props.lines.length > 0}>
      <ul class="wizard-changes" aria-label={text.changes.title}>
        <For each={props.lines}>{(line) => <li>{line}</li>}</For>
      </ul>
    </Show>
  );
}

/** The review an approval came from: a new creation, a continue or a choice. */
function reviewOf(approval: Approval): Review {
  if (approval.op === "project.create_choose_account")
    return {
      kind: "choose",
      creationId: approval.args.creation_id,
      key: approval.args.key,
      accountId: approval.args.account_id,
    };
  return "continue" in approval.args
    ? { kind: "continue", creationId: approval.args.continue }
    : { kind: "new" };
}

function isCreationResult(
  value: unknown,
): value is { creation: Common_ProjectCreation } {
  if (typeof value !== "object" || value === null || !("creation" in value))
    return false;
  const { creation } = value;
  return (
    typeof creation === "object" && creation !== null && "state" in creation
  );
}

/** A text a role is given, under its name in the wizard. */
interface RoleText {
  label: string;
  value: string;
}

function PlanCard(props: {
  planned: Planned;
  accounts: readonly Common_Account[];
  /** The texts under approval, by role; the plan has their hashes. */
  texts: ReadonlyMap<string, RoleText>;
  id: string;
  blockedStart: boolean;
}) {
  const roleText = (write: Common_ProjectCreatePlan["writes"][number]) =>
    write.what === "role" ? props.texts.get(write.key ?? "") : undefined;
  return (
    <section class="role-plan wizard-writes" aria-labelledby={props.id}>
      <h4 id={props.id} tabindex="-1">
        {text.writes}
      </h4>
      <Show when={repositoryLine(props.planned.plan)}>
        {(line) => <p class="wizard-repository">{line()}</p>}
      </Show>
      <ol class="role-steps">
        <For
          each={props.planned.plan.writes.filter(
            (write) =>
              !props.blockedStart ||
              write.what !== "start" ||
              write.state === "done",
          )}
        >
          {(write) => (
            <li data-state={write.state}>
              <span
                {...modelIdAttributes(
                  write.what === "role"
                    ? props.planned.plan.roles.find(
                        (role) => role.key === write.key,
                      )?.model
                    : undefined,
                )}
              >
                {writeLine(
                  write,
                  props.planned.plan,
                  props.accounts,
                  !props.blockedStart,
                )}
              </span>
              <Show when={write.state === "done"}>
                <span class="muted">{text.done}</span>
              </Show>
              <Show when={roleText(write)}>
                {(own) => (
                  <details class="wizard-first-task">
                    <summary>{own().label}</summary>
                    <p>{own().value}</p>
                  </details>
                )}
              </Show>
            </li>
          )}
        </For>
      </ol>
      <Show when={props.planned.plan.memory_files?.length}>
        <p>{strings.control.memoryDiscovery.setupConsent}</p>
        <ul class="role-steps">
          <For each={props.planned.plan.memory_files}>
            {(file) => (
              <li>
                <details>
                  <summary class="memory-path" translate="no">
                    <PathSegments path={file.path} />
                  </summary>
                  <p class="wizard-memory-contents">{file.contents}</p>
                </details>
              </li>
            )}
          </For>
        </ul>
      </Show>
    </section>
  );
}

function Problems(props: {
  plan: Common_ProjectCreatePlan;
  accounts: readonly Common_Account[];
  firstId: string;
  gitConfigId: string;
  gitRetryId: string;
  onGitRetry: () => void;
  /**
   * The answers can still change: false for a creation's continue, which
   * plans from its stored arguments, so «Изменить» on a step is left out.
   */
  editable: boolean;
  defer?: () => void;
  planning: boolean;
  onAction: (action: ProblemAction) => void;
  /** An account the person names for the role that the project's accounts do not start. */
  onAccount: (role: string, account: string) => void;
  /** Opens the one window about extra charges. */
  onCheck: () => void;
}) {
  const title = createUniqueId();
  const deferId = createUniqueId();
  const accountId = createUniqueId();
  type Problem = Common_ProjectCreatePlan["problems"][number];
  const naming = (problem: Problem) => {
    const role = problemRole(problem, props.plan.roles);
    if (!props.editable || !role) return null;
    const options = accountsToName(problem, role.client, props.accounts);
    // The button names the only one.
    const named = options.length === 1 && charged(problem)?.only;
    return options.length > 0 && !named ? { role, options } : null;
  };
  const charged = (problem: Problem) => {
    const role = problemRole(problem, props.plan.roles);
    if (!role) return null;
    const left = leftProblem(problem, role.client, props.accounts);
    if (!left)
      return uncheckedChargeProblem(problem, role.client, props.accounts)
        ? { role, only: undefined, check: true }
        : null;
    const found = leftAccounts(left);
    const only = props.editable && found.length === 1 ? found[0] : undefined;
    /** An answer about extra charges changes nothing for a token. */
    return { role, only, check: left.charged.length > 0 };
  };
  const actions = (problem: Problem) =>
    props.editable && charged(problem)
      ? []
      : problemActions(problem, props.plan.roles).filter(
          (action) =>
            props.editable ||
            (action.kind !== "step" && action.kind !== "agent"),
        );
  const label = (action: ProblemAction) => {
    if (action.kind === "setup") return setupLabel(action.need);
    if (action.kind === "agent") return text.setup.other;
    if (action.kind === "open_project") return text.next.open_project!;
    if (action.kind === "open_as_folder") return text.next.open_as_folder!;
    return strings.wizard.plan.change(strings.wizard.steps[action.step]);
  };
  return (
    <section class="wizard-problems" aria-labelledby={title}>
      <h4 id={title}>{text.problems}</h4>
      <ul>
        <For each={props.plan.problems}>
          {(problem, index) => (
            <li
              id={isGitConfigProblem(problem) ? props.gitConfigId : undefined}
              tabindex={isGitConfigProblem(problem) ? -1 : undefined}
            >
              <p id={index() === 0 ? props.firstId : undefined}>
                {problemText(
                  problem,
                  props.accounts,
                  problemRole(problem, props.plan.roles),
                )}
              </p>
              <Show when={naming(problem)}>
                {(named) => (
                  <div class="single-agent-field wizard-name-account">
                    <label for={`${accountId}-${index()}`}>
                      {text.chooseFor(named().role.title)}
                    </label>
                    <Dropdown
                      id={`${accountId}-${index()}`}
                      label={text.chooseFor(named().role.title)}
                      value=""
                      options={[
                        { value: "", label: text.pickAccount, disabled: true },
                        ...named().options,
                      ]}
                      disabled={props.planning}
                      onChange={(account) => {
                        if (account) props.onAccount(named().role.key, account);
                      }}
                    />
                  </div>
                )}
              </Show>
              <Show
                when={
                  isGitConfigProblem(problem) ||
                  actions(problem).length > 0 ||
                  charged(problem)
                }
              >
                <div class="wizard-problem-actions">
                  <Show when={isGitConfigProblem(problem)}>
                    <button
                      id={props.gitRetryId}
                      type="button"
                      class="ov-button"
                      aria-disabled={props.planning ? "true" : undefined}
                      onClick={props.onGitRetry}
                    >
                      {props.planning
                        ? text.problem.gitConfigChecking
                        : text.problem.gitConfigRetry}
                    </button>
                  </Show>
                  <Show when={charged(problem)}>
                    {(found) => (
                      <>
                        <Show when={found().only}>
                          {(account) => (
                            <button
                              type="button"
                              class="ov-button"
                              disabled={props.planning}
                              onClick={() =>
                                props.onAccount(found().role.key, account().id)
                              }
                            >
                              {strings.accounts.extraCharges.startOn(
                                account().label,
                              )}
                            </button>
                          )}
                        </Show>
                        <Show when={found().check}>
                          <button
                            type="button"
                            class="ov-button"
                            aria-haspopup="dialog"
                            onClick={() => props.onCheck()}
                          >
                            {strings.accounts.extraCharges.check}
                          </button>
                        </Show>
                      </>
                    )}
                  </Show>
                  <For each={actions(problem)}>
                    {(action) => (
                      <button
                        type="button"
                        class="ov-button"
                        data-setup={
                          action.kind === "setup" ? action.client : undefined
                        }
                        onClick={() => props.onAction(action)}
                      >
                        {label(action)}
                      </button>
                    )}
                  </For>
                  <Show when={props.defer}>
                    <div class="wizard-defer">
                      <button
                        type="button"
                        class="ov-button"
                        aria-describedby={`${deferId}-${index()}`}
                        disabled={props.planning}
                        onClick={() => props.defer?.()}
                      >
                        {text.deferStart.button}
                      </button>
                      <p id={`${deferId}-${index()}`} class="muted">
                        {deferHint(fullList(props.plan, props.accounts))}
                      </p>
                    </div>
                  </Show>
                </div>
              </Show>
            </li>
          )}
        </For>
      </ul>
    </section>
  );
}

function Progress(props: {
  creation: Common_ProjectCreation | null;
  plan: Common_ProjectCreatePlan | null;
  mode: AgentMode;
  id: string;
}) {
  const steps = () =>
    props.creation?.steps ?? (props.plan ? plannedSteps(props.plan) : []);
  return (
    <section class="role-plan wizard-progress" aria-labelledby={props.id}>
      <h4 id={props.id} tabindex="-1">
        {text.progress}
      </h4>
      <ol class="wizard-progress-steps">
        <For each={steps().filter((step) => step.state !== "skipped")}>
          {(step) => (
            <li data-state={step.state} data-step={step.step}>
              <span class="wizard-progress-name">
                {stepName(
                  step.step,
                  props.mode,
                  props.creation?.kind ?? props.plan?.kind,
                )}
              </span>
              <span class="wizard-progress-state">
                {text.stepState[step.state]}
              </span>
              <Show when={step.items && step.items.length > 0 && step.items}>
                {(items) => (
                  <ul class="wizard-progress-items">
                    <For each={items()}>
                      {(item) => (
                        <li data-state={item.state}>
                          {`${roleTitle(item.key, props.plan)}: ${text.itemState[item.state]}`}
                        </li>
                      )}
                    </For>
                  </ul>
                )}
              </Show>
            </li>
          )}
        </For>
      </ol>
      <p class="visually-hidden" role="status">
        {props.creation ? creationLine(props.creation) : ""}
      </p>
    </section>
  );
}

/** The plan step on the real core, and the creation it starts. */
export function CorePlanStep(props: {
  creation: CreationActions;
  memorySetup?: boolean;
  accounts: AccountActions | null;
  /** The wizard's press: what the core answers stands over its buttons. */
  hold: Hold;
  register: (path: string) => Promise<Project>;
  questionId: string;
  onStep: (step: WizardStep) => void;
  /** «Выбрать другого агента»: the step «Агенты» with this role open. */
  onRole: (role: string) => void;
  onBack: () => void;
  onOpenProject: (projectId: string, tab: "agents" | "overview") => void;
  onDone: (projectId: string, tab: "agents" | "overview") => void;
  onClose: () => void;
}) {
  const ids = {
    plan: createUniqueId(),
    progress: createUniqueId(),
    problem: createUniqueId(),
    gitConfig: createUniqueId(),
    gitRetry: createUniqueId(),
    approve: createUniqueId(),
    blocked: createUniqueId(),
    account: createUniqueId(),
    cloudWarning: createUniqueId(),
    setup: createUniqueId(),
    solved: createUniqueId(),
  };
  const [review, setReview] = createSignal<Review>({ kind: "new" });
  const [latestPlan, setPlanned] = createSignal<Planned | null>(null);
  /** What stopped the answers before the page's own next question failed. */
  const [stopped, setStopped] = createSignal<Planned | null>(null);
  const [asking, setPlanning] = createSignal(false);
  const [planFailure, setPlanError] = createSignal<unknown>(null);
  /** Set when the core refused a «Да» for a changed plan: what changed. */
  const [difference, setChanges] = createSignal<string[] | null>(null);
  const [sending, setSending] = createSignal(false);
  const [cancelling, setCancelling] = createSignal(false);
  /** The answer to the kept «Да» was lost with the connection. */
  const [lost, setLost] = createSignal(false);
  const [sendFailure, setSendError] = createSignal<unknown>(null);
  const [record, setRecord] = createSignal<Common_ProjectCreation | null>(null);
  // A press approves the plan it was made on, so the plan is held with the lines.
  const planned = props.hold(latestPlan);
  const planning = props.hold(asking);
  const planError = props.hold(planFailure);
  const changes = props.hold(difference);
  const sendError = props.hold(sendFailure);
  const [leaving, setLeaving] = createSignal(false);
  const answer = createAnswerView(
    sendError,
    () => sending() || cancelling() || leaving(),
    { error: sendFailure },
  );
  const accounts = () => props.accounts?.list() ?? [];
  const bound = () => draft().creation;
  const current = props.hold(() => {
    const id = bound();
    if (!id) return null;
    const own = record();
    return newer(
      props.creation.list().find((item) => item.id === id),
      own?.id === id ? own : null,
    );
  });
  const mode = (): AgentMode => current()?.agent_mode ?? draft().mode;
  const tab = (single: AgentMode) =>
    single === "single" ? ("overview" as const) : ("agents" as const);
  const reviewing = () => review().kind !== "new";
  /** The plan whose titles the progress uses. */
  const shownPlan = () => planned()?.plan ?? draft().approval?.plan ?? null;

  /** The client whose accounts are open under the plan's problems. */
  const setup = createMemo(() => draft().setup);
  const setSetup = (client: Common_AccountClient | null) =>
    changeDraft({ setup: client });
  const [defaultOffer, setDefaultOffer] = createSignal(false);
  const [checkingCharges, setCheckingCharges] = createSignal(false);
  /** The plan asked again by itself found nothing left to set up. */
  const [solved, setSolved] = createSignal(false);

  let asked = 0;
  let lastRequest: Args<"project.plan"> | null = null;
  /** Where focus goes once the plan under review has arrived. */
  let focusAfterPlan: string | null = null;
  let retryingGit = false;
  const [gitRetryFocus, setGitRetryFocus] = createSignal<string | null>(null);
  onCleanup(() => {
    asked += 1;
    retryingGit = false;
  });
  async function loadPlan(request: Args<"project.plan">, again = false) {
    const turn = ++asked;
    lastRequest = request;
    check.asked();
    setPlanning(true);
    setPlanError(null);
    if (!again) setSolved(false);
    try {
      const result = await props.creation.plan(request);
      if (turn !== asked) return;
      // The same answer again leaves its buttons, and the focus on them, alone.
      setPlanned((before) =>
        before && JSON.stringify(before) === JSON.stringify(result)
          ? before
          : result,
      );
      setStopped(null);
      if (again && clientsToSetUp(result.plan).length === 0) setSolved(true);
      return result;
    } catch (error) {
      if (turn === asked) {
        // The same answers are still stopped by it until an answer comes, so
        // the next change of the accounts asks again. Other answers may not be.
        const last = again ? (latestPlan() ?? stopped()) : null;
        setStopped(last);
        setPlanned(null);
        setPlanError(error);
      }
    } finally {
      if (turn === asked) setPlanning(false);
    }
  }

  async function checkGitSettingsAgain() {
    if (asking() || retryingGit || !lastRequest) return;
    retryingGit = true;
    const result = await loadPlan(lastRequest);
    if (!retryingGit || !result) {
      retryingGit = false;
      return;
    }
    const problems = result.plan.problems;
    setGitRetryFocus(
      problems.some(isGitConfigProblem)
        ? ids.gitRetry
        : problems.length > 0
          ? ids.plan
          : ids.approve,
    );
  }

  // The pressed controls retain the displayed plan until the press has settled.
  createEffect(
    () => (!planning() && planned() === latestPlan() ? gitRetryFocus() : null),
    (target) => {
      if (!target) return;
      onSettled(() => {
        if (!retryingGit) return;
        document.getElementById(target)?.focus();
        retryingGit = false;
        setGitRetryFocus(null);
      });
    },
  );

  const check = createPlanCheck({
    plan: () => (latestPlan() ?? stopped())?.plan ?? null,
    asking,
    accounts: () => props.accounts,
    again: () => {
      if (lastRequest) void loadPlan(lastRequest, true);
    },
  });
  // What was open is done: the client's account is there and signed in.
  createEffect(
    () => {
      const client = setup();
      const shown = planned();
      return (
        client !== null &&
        !!shown &&
        !defaultOffer() &&
        !planning() &&
        isSetUp(shown.plan, client, accounts())
      );
    },
    (done) => {
      if (!done) return;
      const within = focusWithin(ids.setup);
      setSetup(null);
      setSolved(true);
      if (within) focusOn(ids.solved);
    },
  );
  function closeSetup() {
    const client = setup();
    setSetup(null);
    onSettled(() =>
      (
        document.querySelector<HTMLElement>(
          `.wizard-problems [data-setup="${client}"]`,
        ) ?? document.getElementById(ids.plan)
      )?.focus(),
    );
  }

  createEffect(planned, (shown) => {
    if (!shown || retryingGit) return;
    if (shown.plan.problems.some(isGitConfigProblem)) {
      onSettled(() => {
        const warning = document.getElementById(ids.gitConfig);
        warning?.scrollIntoView({ block: "center" });
        warning?.focus({ preventScroll: true });
      });
    } else if (focusAfterPlan) {
      focusOn(focusAfterPlan);
    }
    focusAfterPlan = null;
  });

  const setUpMemory = () => draft().setUpMemory !== false;
  const draftAnswers = () =>
    draftArgs(draft(), props.creation.roleControl(), props.accounts?.list());
  const canSetUpMemory = () =>
    props.memorySetup &&
    draftAnswers().code.kind === "new" &&
    draftAnswers().roles.some(
      (role) =>
        role.client === "claude_code" &&
        (role.standing || ["agent", "pm", "lead"].includes(role.key)),
    );
  const answers = () => ({
    ...draftAnswers(),
    ...(canSetUpMemory() && setUpMemory() && { set_up_memory: true }),
  });
  // A memo, since an effect runs again for an equal value too: an account's
  // update or an opened panel changes no answer, and asks for no plan.
  const planRequest = createMemo(() => {
    const shown = review();
    if (shown.kind === "new")
      return bound() ? null : JSON.stringify({ args: answers() });
    return JSON.stringify(
      shown.kind === "choose" && shown.accountId
        ? {
            continue: shown.creationId,
            choose: { key: shown.key, account_id: shown.accountId },
          }
        : { continue: shown.creationId },
    );
  });
  // The plan follows the answers, or the continue under review.
  createEffect(planRequest, (request) => {
    if (request) void loadPlan(JSON.parse(request) as Args<"project.plan">);
  });

  let finished = false;
  function finish(creation: Common_ProjectCreation | null) {
    if (finished || creation?.state !== "done" || !creation.project_id) return;
    finished = true;
    clearDraft();
    props.onDone(creation.project_id, tab(creation.agent_mode));
  }
  createEffect(current, (creation) => finish(creation));

  // The core's record names the creation's latest operation, kept for a
  // reload: a creation opened from Projects, or one another window went on
  // with. One approved here stays until the record catches up with it.
  createEffect(
    () => {
      const creation = current();
      return creation?.op_id && creation.id === bound() ? creation.op_id : null;
    },
    (opId) => {
      const id = bound();
      const latest = draft().latest;
      if (!opId || !id) return;
      if (latest?.creation === id && (latest.opId === opId || latest.approval))
        return;
      changeDraft({ latest: { creation: id, opId, approval: null } });
    },
  );

  /** The plan this creation's last «Да» here approved, kept after its answer. */
  const approvedPlan = () => {
    const latest = draft().latest;
    return latest && latest.creation === bound()
      ? (latest.approval?.plan ?? null)
      : null;
  };
  /**
   * What moved in the repository since that «Да» (projects.md 7.1): the core
   * stopped the creation at its registration with the plan as it is now, and
   * «Повторить» shows the plan to approve again against the approved one.
   */
  const moved = createMemo(() => {
    const before = approvedPlan();
    const after = reviewing() ? planned()?.plan : changedPlan(current());
    if (!before || !after) return null;
    const lines = repositoryChanges(before, after);
    return lines.length > 0 ? lines : null;
  });

  /** The core answered this approval, so it is no longer kept for a resend. */
  function settle(approval: Approval) {
    if (draft().approval?.opId === approval.opId)
      changeDraft({ approval: null });
  }

  function refused(error: unknown, approval: Approval) {
    if (!(error instanceof CoreError)) {
      // The answer was lost with the connection: the kept «Да» goes again
      // once it is back (core-ipc 2.8).
      setLost(true);
      return;
    }
    // The core runs it: its events show the steps, a reconnect asks again.
    if (error.code === "op_in_progress") return;
    settle(approval);
    const { admitted, details } = error.payload;
    // It failed after admission: the creation's record shows the failure.
    if (admitted) return;
    const shown = reviewOf(approval);
    if (shown.kind === "new") changeDraft({ creation: null });
    if (isPlan(details.plan) && typeof details.plan_hash === "string") {
      setPlanned({ plan: details.plan, plan_hash: details.plan_hash });
      setReview(shown);
      focusAfterPlan = ids.plan;
      if (error.code === "plan_changed") {
        setChanges(planChanges(approval.plan, details.plan, accounts()));
        return;
      }
    }
    setSendError(error);
  }

  /** The `op_id` being sent now, so a remount and a reconnect send it once. */
  let inFlight: string | null = null;
  async function send(approval: Approval) {
    if (inFlight === approval.opId) return;
    inFlight = approval.opId;
    setSending(true);
    setSendError(null);
    setLost(false);
    try {
      const result =
        approval.op === "project.create"
          ? await props.creation.create(approval.args, approval.opId)
          : await props.creation.chooseAccount(approval.args, approval.opId);
      settle(approval);
      setRecord(result.creation);
      finish(result.creation);
    } catch (error) {
      refused(error, approval);
    } finally {
      if (inFlight === approval.opId) inFlight = null;
      setSending(false);
    }
  }

  async function approve() {
    const shown = review();
    const approved = planned();
    if (!approved || !approvable()) return;
    const opId = newOpId();
    const plan = approved.plan;
    const plan_hash = approved.plan_hash;
    const args = answers();
    if (shown.kind === "new" && args.code.kind === "clone") {
      if (args.code.url !== plan.clone_url) return;
    }
    let approval: Approval;
    if (shown.kind === "choose") {
      if (!shown.accountId) return;
      approval = {
        op: "project.create_choose_account",
        opId,
        plan,
        args: {
          creation_id: shown.creationId,
          key: shown.key,
          account_id: shown.accountId,
          plan_hash,
        },
      };
    } else
      approval = {
        op: "project.create",
        opId,
        plan,
        args:
          shown.kind === "continue"
            ? { continue: shown.creationId, plan_hash }
            : { args, plan_hash },
      };
    setChanges(null);
    // Kept before it is sent (projects.md 6): every resend is this record,
    // and after its answer it stays the creation's latest operation.
    const creation = shown.kind === "new" ? opId : shown.creationId;
    const latest = { creation, opId, approval };
    changeDraft(
      shown.kind === "new"
        ? { approval, latest, creation, setup: null }
        : { approval, latest, setup: null },
    );
    setSolved(false);
    setReview({ kind: "new" });
    focusOn(ids.progress);
    await send(approval);
  }

  /**
   * On a mount (a reload, the browser's back, the reconnect that brings the
   * step back) and after a reconnect: the kept «Да» goes again with its own
   * `op_id` and arguments, and the core answers with the stored outcome or
   * `op_in_progress` while it runs (core-ipc 2.8). Without one, the core is
   * asked how the creation's last operation ended, since the list it sends
   * again leaves out a creation that finished meanwhile.
   */
  async function recover() {
    const kept = draft().approval;
    if (kept) {
      await send(kept);
      return;
    }
    const id = bound();
    if (!id || finished) return;
    const known = current();
    if (known && known.state !== "running" && known.state !== "cancelling")
      return;
    const latest = draft().latest;
    try {
      const operation = await props.creation.outcome(
        known?.op_id ?? (latest?.creation === id ? latest.opId : id),
      );
      if (
        operation.state === "succeeded" &&
        isCreationResult(operation.result)
      ) {
        setRecord(operation.result.creation);
        finish(operation.result.creation);
      }
    } catch {
      // Unknown or expired: the Projects list shows what the core holds.
    }
  }
  void recover();
  createEffect(
    () => props.creation.live(),
    (live, was) => {
      if (live && was === false) void recover();
    },
  );

  async function cancel() {
    const id = bound();
    if (!id || cancelling()) return;
    setCancelling(true);
    setSendError(null);
    try {
      // While «Да» runs as well: the core takes the cancel up to its final
      // transaction, and the running create then answers `creation_cancelled`.
      setRecord(await props.creation.cancel(id));
    } catch (error) {
      setSendError(error);
    } finally {
      setCancelling(false);
    }
  }

  /** Lets go of the creation in the core; false when that was refused, which is said. */
  async function leave(work: () => Promise<unknown>) {
    setLeaving(true);
    setSendError(null);
    try {
      await work();
      return true;
    } catch (error) {
      setSendError(error);
      return false;
    } finally {
      setLeaving(false);
    }
  }

  async function dismiss() {
    const id = bound();
    if (id && !(await leave(() => props.creation.dismiss(id)))) return;
    clearDraft();
    props.onClose();
  }

  /** Leaves a creation that stopped at its folder for a new answer. */
  async function abandon(change: () => void) {
    const id = bound();
    const left =
      !id ||
      (await leave(async () => {
        await props.creation.cancel(id);
        await props.creation.dismiss(id);
      }));
    if (!left) return;
    changeDraft({ creation: null, approval: null });
    setRecord(null);
    change();
  }

  async function openProject(action: ProblemAction & { kind: "open_project" }) {
    if (!action.register) {
      clearDraft();
      props.onOpenProject(action.projectId, tab(draft().mode));
      return;
    }
    const plan = planned()?.plan;
    const path =
      draft().code === "existing"
        ? draft().source.trim()
        : (plan?.target.display ?? "");
    setSending(true);
    setSendError(null);
    try {
      const project = await props.register(path);
      clearDraft();
      props.onOpenProject(project.id, "overview");
    } catch (error) {
      setSendError(error);
    } finally {
      setSending(false);
    }
  }

  function onProblem(action: ProblemAction) {
    if (action.kind === "step") props.onStep(action.step);
    else if (action.kind === "agent") {
      setSetup(null);
      props.onRole(action.role);
    } else if (action.kind === "setup") {
      // Never closes them: the button that solves it stands in there.
      setSetup(action.client);
      focusOn(ids.setup);
    } else if (action.kind === "open_as_folder") {
      changeDraft({ code: "existing", source: action.path });
      props.onStep("code");
    } else void openProject(action);
  }

  function deferStart() {
    const shown = planned();
    if (planning() || bound() || !shown || !canDeferStarts(shown.plan)) return;
    setPlanned(null);
    setChanges(null);
    focusAfterPlan = ids.plan;
    changeDraft({
      deferStart: true,
      deferFull: fullList(shown.plan, accounts()),
      setup: null,
    });
  }

  function nameAccount(role: string, account: string) {
    if (planning() || bound() || (role !== "pm" && role !== "agent")) return;
    focusAfterPlan = ids.plan;
    changeAgent(role, { account });
  }

  function onNext(next: string, creation: Common_ProjectCreation) {
    const failure = creation.failure;
    const path =
      typeof failure?.error.details.path === "string"
        ? failure.error.details.path
        : creation.path;
    switch (next) {
      case "retry":
        setPlanned(null);
        setChanges(null);
        focusAfterPlan = ids.plan;
        setReview({ kind: "continue", creationId: creation.id });
        break;
      case "choose_account":
        setPlanned(null);
        setChanges(null);
        focusAfterPlan = ids.account;
        setReview({
          kind: "choose",
          creationId: creation.id,
          key: failedStart(creation) ?? "",
          accountId: null,
        });
        break;
      case "open_project":
      case "restart": {
        const id =
          creation.project_id ??
          (typeof failure?.error.details.project_id === "string"
            ? failure.error.details.project_id
            : null);
        if (id) {
          clearDraft();
          props.onOpenProject(id, tab(creation.agent_mode));
        }
        break;
      }
      case "choose_another_name":
        void abandon(() => props.onStep("name"));
        break;
      case "open_as_folder":
        void abandon(() => {
          changeDraft({ code: "existing", source: path });
          props.onStep("code");
        });
        break;
    }
  }

  const chosenRole = () => {
    const shown = review();
    if (shown.kind !== "choose") return null;
    return planned()?.plan.roles.find((role) => role.key === shown.key) ?? null;
  };
  const cloudWarning = props.hold(() => {
    const shown = review();
    const ids =
      shown.kind === "choose"
        ? [shown.accountId]
        : planned()
            ?.plan.roles.filter((role) => role.start === "now")
            .map((role) => role.account_id);
    return accounts()
      .map((account) =>
        ids?.includes(account.id)
          ? antigravityCloudWarning(account)
          : undefined,
      )
      .find(Boolean);
  });
  const approveLabel = () => {
    const shown = review();
    if (shown.kind === "continue") return text.continue;
    if (shown.kind === "choose") return text.startOn;
    return strings.wizard.plan.create;
  };
  const approvable = () => {
    const shown = review();
    const approved = planned();
    return (
      !!approved &&
      approved.plan.problems.length === 0 &&
      !planning() &&
      !sending() &&
      (shown.kind !== "choose" || !!shown.accountId)
    );
  };
  const showPlan = () => !bound() || reviewing();
  /** Why «Да» is switched off, beside it. */
  const blocked = () => {
    if (planned()?.plan.problems.length) return text.blocked;
    return planning() && planned() ? text.planLoading : null;
  };
  // A continue plans from the core's stored arguments, which this window may
  // not have, so only a new creation shows the texts.
  const texts = createMemo(() => {
    const shown = new Map<string, RoleText>();
    if (reviewing()) return shown;
    const introduced = new Set(
      planned()?.plan.roles.flatMap((role) =>
        role.introduction_sha256 ? [role.key] : [],
      ),
    );
    for (const { key, prompt, introduction } of answers().roles) {
      if (prompt)
        shown.set(key, {
          label: strings.team.roleForm.instruction,
          value: prompt,
        });
      else if (introduction && introduced.has(key))
        shown.set(key, { label: text.agentIntroduction, value: introduction });
    }
    return shown;
  });
  const cancellable = () => {
    const state = current()?.state;
    return state === "running" || state === "failed" || state === "cancelling";
  };

  return (
    <div class="wizard-plan" data-review={review().kind}>
      <Show when={showPlan()}>
        <Show when={chosenRole()}>
          {(role) => (
            <div class="single-agent-field">
              <label for={ids.account}>{text.chooseFor(role().title)}</label>
              <Dropdown
                id={ids.account}
                label={text.chooseFor(role().title)}
                value={(() => {
                  const shown = review();
                  return shown.kind === "choose" ? (shown.accountId ?? "") : "";
                })()}
                options={[
                  { value: "", label: text.pickAccount, disabled: true },
                  ...accounts()
                    .filter((account) => account.client === role().client)
                    .map((account) => ({
                      value: account.id,
                      label: account.label,
                      hint: accountHint(account),
                    })),
                ]}
                onChange={(accountId) => {
                  const shown = review();
                  if (shown.kind === "choose" && accountId)
                    setReview({ ...shown, accountId });
                }}
              />
            </div>
          )}
        </Show>
        <Show
          when={planned()}
          fallback={
            <Show
              when={planError()}
              fallback={
                <p class="muted" role="status">
                  {text.planLoading}
                </p>
              }
            >
              {(error) => (
                <>
                  <p>{text.planFailed}</p>
                  <ErrorMessage error={error()} />
                </>
              )}
            </Show>
          }
        >
          {(shown) => (
            <>
              <Show when={changes() ?? moved()}>
                {(lines) => (
                  <div class="role-note wizard-changed" role="alert">
                    <p>{text.changed}</p>
                    <ChangeList lines={lines()} />
                  </div>
                )}
              </Show>
              <Show
                when={
                  !bound() &&
                  !reviewing() &&
                  canSetUpMemory() &&
                  shown().plan.found === "none"
                }
              >
                <label class="role-reread-toggle">
                  <input
                    type="checkbox"
                    checked={setUpMemory()}
                    onChange={(event) =>
                      changeDraft({
                        setUpMemory: event.currentTarget.checked
                          ? undefined
                          : false,
                      })
                    }
                  />
                  <span>{strings.control.memoryDiscovery.setup}</span>
                </label>
              </Show>
              <PlanCard
                planned={shown()}
                accounts={accounts()}
                texts={texts()}
                id={ids.plan}
                blockedStart={!bound() && canDeferStarts(shown().plan)}
              />
              <Show when={!reviewing() && draft().deferStart}>
                <p class="muted">{deferHint(draft().deferFull)}</p>
              </Show>
              <Show when={shown().plan.problems.length > 0}>
                <Problems
                  plan={shown().plan}
                  accounts={accounts()}
                  firstId={ids.problem}
                  gitConfigId={ids.gitConfig}
                  gitRetryId={ids.gitRetry}
                  onGitRetry={() => void checkGitSettingsAgain()}
                  editable={!bound()}
                  defer={
                    !bound() && canDeferStarts(shown().plan)
                      ? deferStart
                      : undefined
                  }
                  planning={planning()}
                  onAction={onProblem}
                  onAccount={nameAccount}
                  onCheck={() => setCheckingCharges(true)}
                />
              </Show>
            </>
          )}
        </Show>
        <Show when={checkingCharges() && props.accounts}>
          {(actions) => (
            <ExtraChargesDialog
              actions={actions()}
              onClose={() => {
                setCheckingCharges(false);
                focusOn(ids.plan);
              }}
            />
          )}
        </Show>
        <Show when={setup()} keyed>
          {(client) => (
            <ClientSetup
              id={ids.setup}
              client={client}
              actions={props.accounts}
              onClose={closeSetup}
              onDefaultOffer={setDefaultOffer}
            />
          )}
        </Show>
        <Show
          when={solved() && !setup() && planned()?.plan.problems.length === 0}
        >
          <p id={ids.solved} class="wizard-solved" role="status" tabindex="-1">
            {text.setup.solved}
          </p>
        </Show>
      </Show>

      <Show when={bound() && !reviewing()}>
        <Progress
          creation={current()}
          plan={shownPlan()}
          mode={mode()}
          id={ids.progress}
        />
        <Show when={lost() && draft().approval}>
          <p class="role-note" role="status">
            {text.lost}
          </p>
        </Show>
        <Show when={current()?.state === "failed" ? current() : null}>
          {(creation) => (
            <div class="wizard-failure" role="alert">
              <p class="wizard-failure-title">{failedLine(creation())}</p>
              <Show when={creation().failure}>
                {(failure) => (
                  <>
                    <p>{failureText(failure().error, accounts())}</p>
                    <Show when={moved()}>
                      {(lines) => <ChangeList lines={lines()} />}
                    </Show>
                    <Show when={failure().next.includes("sign_in")}>
                      <p class="muted">{text.signIn}</p>
                    </Show>
                    <Show when={failure().next.includes("install_client")}>
                      <p class="muted">{text.install}</p>
                    </Show>
                    <div class="wizard-problem-actions">
                      <For each={failureActions(failure())}>
                        {(next) => (
                          <button
                            type="button"
                            class="ov-button"
                            disabled={sending()}
                            onClick={() => onNext(next, creation())}
                          >
                            {text.next[next]}
                          </button>
                        )}
                      </For>
                    </div>
                  </>
                )}
              </Show>
            </div>
          )}
        </Show>
        <Show when={current()?.state === "cancelled" ? current() : null}>
          {(creation) => (
            <div class="role-note wizard-cancelled" role="status">
              <p>{text.cancelled}</p>
              <Show when={creation().left.length > 0}>
                <p>{text.left}</p>
                <ul class="wizard-left">
                  <For each={creation().left}>
                    {(path) => (
                      <li class="mono" translate="no">
                        {path}
                      </li>
                    )}
                  </For>
                </ul>
                <p class="muted">{text.leftHint}</p>
              </Show>
            </div>
          )}
        </Show>
      </Show>

      <Show when={showPlan() && cloudWarning()}>
        {(line) => (
          <p class="role-launch-cost" id={ids.cloudWarning}>
            {line()}
          </p>
        )}
      </Show>
      <div class="wizard-actions">
        <Show when={showPlan() && blocked()}>
          {(why) => (
            <p id={ids.blocked} class="wizard-blocked">
              {why()}
            </p>
          )}
        </Show>
        <Show when={!bound() && !reviewing()}>
          <button type="button" onClick={() => props.onBack()}>
            {strings.wizard.back}
          </button>
        </Show>
        <Show when={reviewing()}>
          <button
            type="button"
            onClick={() => {
              setReview({ kind: "new" });
              setChanges(null);
              focusOn(ids.progress);
            }}
          >
            {strings.wizard.back}
          </button>
        </Show>
        <Show when={bound() && !reviewing() && cancellable()}>
          <button
            type="button"
            disabled={cancelling() || current()?.state === "cancelling"}
            onClick={() => void cancel()}
          >
            {cancelling() || current()?.state === "cancelling"
              ? text.cancelling
              : text.cancel}
          </button>
        </Show>
        <Show when={bound() && current()?.state === "cancelled"}>
          <button
            type="button"
            class="team-confirm"
            onClick={() => void dismiss()}
          >
            {text.dismiss}
          </button>
        </Show>
        <Show when={showPlan()}>
          <button
            id={ids.approve}
            type="button"
            class="team-confirm"
            disabled={!approvable()}
            aria-describedby={
              [
                planned()?.plan.problems.length ? ids.problem : undefined,
                blocked() ? ids.blocked : undefined,
                cloudWarning() ? ids.cloudWarning : undefined,
              ]
                .filter(Boolean)
                .join(" ") || undefined
            }
            ref={requireFreshEnter}
            onClick={() => void approve()}
          >
            {sending() ? text.sending : approveLabel()}
          </button>
        </Show>
      </div>
      <Show when={sendError()}>
        {(error) => <ErrorMessage error={error()} place={answer.place} />}
      </Show>
    </div>
  );
}
