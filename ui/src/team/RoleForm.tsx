// The one form for a standing role (ADE-10m): the project's «Добавить роль»
// on «Агенты» and the team step of «Новый проект».
// Same fields, same plan and cost before «Да»; the caller says where it runs
// and what «Да» does. The owner's words only: no files, commands or ids.
import {
  For,
  Show,
  createMemo,
  createSignal,
  createUniqueId,
  untrack,
  type Signal,
} from "solid-js";
import type { JSX } from "@solidjs/web";
import { ClientName } from "../clients/ClientMark";
import { modelIdAttributes } from "../clients/model-name";
import { ModelPicker, demoModelOptions } from "../clients/ModelPicker";
import { teamClientIcon } from "../clients/marks";
import { Bar } from "../overview/parts";
import { Dropdown } from "../shell/Dropdown";
import { strings } from "../strings";
import { quotaRemaining, quotaTone } from "../i18n/quota";
import {
  emptyDraft,
  forecast,
  formErrors,
  maxInstruction,
  maxRoleName,
  nameProblem,
  nothingPlanned,
  roleName,
  roomiestAccount,
  toChoice,
  type FormErrors,
  type Planned,
  type RoleChoice,
  type RoleMember,
  type RoleDraft,
} from "./roles";
import { TeamBack } from "./parts";
import { clientModel, isExhausted, type TeamSession } from "./session";
import {
  availableRoleName,
  roleAreaNames,
  roleAreas,
  standingReasons,
  type Account,
  type ClientId,
  type RemovedRole,
  type RoleOptions,
  type RoleArea,
} from "./team-source";

const text = strings.team.roleForm;
const clients = Object.keys(strings.team.clients) as ClientId[];

/** A heading at the level the caller's outline needs. */
function Heading(props: { level: 4 | 5; children: JSX.Element }) {
  return (
    <Show when={props.level === 4} fallback={<h5>{props.children}</h5>}>
      <h4>{props.children}</h4>
    </Show>
  );
}

/**
 * The accounts of one client as choices, each with its use as «Лимиты»
 * shows it. The role form and «Снять паузу» pick an account with it.
 */
export function AccountChoices(props: {
  name: string;
  accounts: readonly Account[];
  selected: string | null;
  planned: Planned;
  invalid?: boolean;
  describedBy?: string;
  onSelect: (account: string) => void;
}) {
  return (
    <div
      class="choices role-accounts"
      role="radiogroup"
      aria-invalid={props.invalid ? "true" : undefined}
      aria-describedby={props.describedBy}
    >
      <For each={props.accounts}>
        {(account) => {
          const week = () =>
            Math.min(
              100,
              account.week + (props.planned.get(account.name) ?? 0),
            );
          const remaining = () => quotaRemaining(week());
          return (
            <label class="choice role-account">
              <input
                type="radio"
                name={props.name}
                value={account.name}
                checked={props.selected === account.name}
                onChange={() => props.onSelect(account.name)}
              />
              <span class="choice-text">
                <span class="choice-label" translate="no">
                  {account.name}
                </span>{" "}
                <span class="choice-detail">
                  {text.usage(account.fiveHour, week())}
                </span>{" "}
                <Show when={isExhausted(account) && account.reset}>
                  <span class="choice-warning">
                    {text.spent(account.reset ?? null)}
                  </span>
                </Show>
                <Bar value={remaining()} tone={quotaTone(remaining())} />
              </span>
            </label>
          );
        }}
      </For>
    </div>
  );
}

function roleIdentityIds() {
  return {
    area: createUniqueId(),
    areaHint: createUniqueId(),
    name: createUniqueId(),
    nameHint: createUniqueId(),
    nameError: createUniqueId(),
  };
}

function RoleIdentity(props: {
  ids: ReturnType<typeof roleIdentityIds>;
  area: RoleArea;
  name: string;
  error: string | null;
  customName?: boolean;
  onArea: (area: RoleArea) => void;
  onName: (name: string) => void;
}) {
  const ids = props.ids;
  const showName = () => props.customName || props.area === "other";
  return (
    <>
      <fieldset
        class="role-field"
        aria-describedby={
          !showName() && props.error
            ? `${ids.nameError} ${ids.areaHint}`
            : ids.areaHint
        }
      >
        <legend>{text.area}</legend>
        <div class="role-chips">
          <For each={roleAreas}>
            {(area) => (
              <label class="role-chip">
                <input
                  type="radio"
                  name={ids.area}
                  value={area}
                  checked={props.area === area}
                  onChange={() => props.onArea(area)}
                />
                <span>{text.areas[area]}</span>
              </label>
            )}
          </For>
        </div>
        <p id={ids.areaHint} class="role-hint">
          {text.areaHints[props.area]}
        </p>
        <Show when={!showName() && props.error}>
          {(message) => (
            <p id={ids.nameError} class="role-error" role="alert">
              {message()}
            </p>
          )}
        </Show>
      </fieldset>

      <Show when={showName()}>
        <div class="role-field">
          <label for={ids.name}>{text.name}</label>
          <input
            id={ids.name}
            class="role-input"
            type="text"
            autocomplete="off"
            maxlength={maxRoleName + 10}
            value={props.name}
            aria-invalid={props.error ? "true" : undefined}
            aria-describedby={
              props.error ? `${ids.nameError} ${ids.nameHint}` : ids.nameHint
            }
            onInput={(event) => props.onName(event.currentTarget.value)}
          />
          <p id={ids.nameHint} class="role-hint">
            {text.nameHint}
          </p>
          <Show when={props.error}>
            {(message) => (
              <p id={ids.nameError} class="role-error" role="alert">
                {message()}
              </p>
            )}
          </Show>
        </div>
      </Show>
    </>
  );
}

type PlannedRoleFormProps = {
  options: RoleOptions;
  /** Roles on the team, the wizard's planned ones too, for the name check. */
  team: readonly RoleMember[];
  /** Roles removed from the project; one of the same name comes back. */
  removed: readonly RemovedRole[];
  /** Week share the wizard already planned on each account. */
  planned: Planned;
  /** Where «Да» leads: a project's running team, or the wizard's draft. */
  place: "project" | "wizard";
  /** The id of the caller's title for this form. */
  labelledBy: string;
  /** Level of the form's own section headings in the caller's outline. */
  level: 4 | 5;
  onSubmit: (role: RoleChoice) => void;
  onCancel: () => void;
};

type LiveRoleFormProps = {
  place: "live";
  labelledBy: string;
  team: readonly RoleMember[];
  busy: boolean;
  fixedName?: string;
  submitLabel?: string;
  submitDisabled?: boolean;
  /** The line that says why the button is off. */
  submitDescribedBy?: string;
  submitPress?: {
    onPointerDown: (event: PointerEvent) => void;
    onKeyDown: (event: KeyboardEvent) => void;
    onClick: (event: MouseEvent) => void;
  };
  /** Kept by the caller around the form; without it they go with the form. */
  identity?: { area: Signal<RoleArea>; name: Signal<string> };
  children: JSX.Element;
  onSubmit: (role: { area: RoleArea; name: string }) => void;
  onCancel: () => void;
};

export function RoleForm(props: PlannedRoleFormProps | LiveRoleFormProps) {
  return props.place === "live" ? (
    <LiveRoleForm {...props} />
  ) : (
    <PlannedRoleForm {...props} />
  );
}

function LiveRoleForm(props: LiveRoleFormProps) {
  const ids = roleIdentityIds();
  const kept = untrack(() => props.identity);
  const [area, setArea] = kept?.area ?? createSignal<RoleArea>("other");
  const [name, setName] = kept?.name ?? createSignal("");
  const [checked, setChecked] = createSignal(false);
  const problem = () => nameProblem(name(), props.team);
  const generatedName = (area: RoleArea) =>
    availableRoleName(
      roleAreaNames[area],
      props.team.map(({ name }) => name),
    );
  const chooseArea = (next: RoleArea) => {
    if (!name().trim() || name() === generatedName(area())) {
      setName(generatedName(next));
    }
    setArea(next);
  };
  const error = () => {
    if (!checked()) return null;
    switch (problem()) {
      case "empty":
        return text.errors.empty;
      case "long":
        return text.errors.long;
      case "taken":
        return text.errors.taken(name().trim());
      case "paused":
        return text.errors.paused(name().trim());
      default:
        return null;
    }
  };
  return (
    <form
      class="role-form role-form-live"
      aria-labelledby={props.labelledBy}
      onKeyDown={(event) => {
        // Enter in a text field can otherwise synthesize another submit click.
        if (event.key === "Enter" && event.repeat) event.preventDefault();
      }}
      onSubmit={(event) => {
        event.preventDefault();
        if (props.busy || props.submitDisabled) return;
        if (props.fixedName) {
          props.onSubmit({ area: "other", name: props.fixedName });
          return;
        }
        setChecked(true);
        if (problem()) {
          event.currentTarget
            .querySelector<HTMLElement>(`#${ids.name}`)
            ?.focus();
          return;
        }
        props.onSubmit({ area: area(), name: name().trim() });
      }}
    >
      <Show when={!props.fixedName}>
        <RoleIdentity
          ids={ids}
          area={area()}
          name={name()}
          error={error()}
          customName
          onArea={chooseArea}
          onName={setName}
        />
      </Show>
      {props.children}
      <div class="role-form-actions">
        <button type="button" disabled={props.busy} onClick={props.onCancel}>
          {text.cancel}
        </button>
        <button
          type="submit"
          class="team-confirm"
          disabled={props.busy || props.submitDisabled}
          aria-describedby={props.submitDescribedBy}
          {...props.submitPress}
        >
          {props.submitLabel ?? strings.team.roster.live.startShort}
        </button>
      </div>
    </form>
  );
}

function PlannedRoleForm(props: PlannedRoleFormProps) {
  const ids = {
    ...roleIdentityIds(),
    client: createUniqueId(),
    modelHint: createUniqueId(),
    account: createUniqueId(),
    accountHint: createUniqueId(),
    accountError: createUniqueId(),
    reason: createUniqueId(),
    reasonNote: createUniqueId(),
    reasonError: createUniqueId(),
    instruction: createUniqueId(),
    instructionHint: createUniqueId(),
  };
  const [draft, setDraft] = createSignal<RoleDraft>(() =>
    emptyDraft(props.options, props.planned),
  );
  // Errors show once «Да» was pressed, then follow the fields.
  const [checked, setChecked] = createSignal(false);
  let form: HTMLFormElement | undefined;

  const change = (patch: Partial<RoleDraft>) =>
    setDraft((current) => ({ ...current, ...patch }));

  const plannedDraft = () => {
    const current = draft();
    return {
      ...current,
      model:
        current.model.trim() || props.options.models[current.client][0] || "",
    };
  };
  const errors = createMemo((): FormErrors =>
    formErrors(plannedDraft(), props.options, props.team, props.planned),
  );
  const shown = (key: keyof FormErrors) => (checked() ? errors()[key] : null);
  const outlook = createMemo(() =>
    forecast(props.options, plannedDraft(), props.planned),
  );
  const accounts = createMemo(() =>
    props.options.accounts.filter(
      (account) => account.client === draft().client,
    ),
  );
  const name = () => roleName(draft());
  const comesBack = createMemo(() => {
    const wanted = name().toLocaleLowerCase(strings.locale);
    if (!wanted) return undefined;
    return props.removed.find(
      (entry) =>
        entry.agent.name.trim().toLocaleLowerCase(strings.locale) === wanted,
    );
  });
  const by = () => (props.place === "project" ? text.by.pm : text.by.newPm);
  /** Why nothing would start on the chosen account, if so. */
  const noRoom = createMemo(() => {
    const { account, room } = outlook();
    if (!account || room !== "none") return null;
    return text.noRoom(
      account.name,
      isExhausted(account) ? (account.reset ?? null) : null,
    );
  });
  const modelLabel = () => clientModel(plannedDraft());

  const nameError = () => {
    const problem = shown("name");
    switch (problem) {
      case "empty":
        return text.errors.empty;
      case "long":
        return text.errors.long;
      case "taken":
        return text.errors.taken(name());
      case "paused":
        return text.errors.paused(name());
      default:
        return null;
    }
  };

  /** The first field a failed check points at, in the form's order. */
  const firstInvalid = (): HTMLElement | null => {
    const found = errors();
    const selector =
      found.name !== null
        ? draft().area === "other"
          ? `#${ids.name}`
          : `input[name="${ids.area}"]:checked`
        : found.account
          ? `input[name="${ids.account}"]:checked, input[name="${ids.account}"], #${ids.client}`
          : found.reason
            ? `input[name="${ids.reason}"]`
            : null;
    return selector
      ? (form?.querySelector<HTMLElement>(selector) ?? null)
      : null;
  };

  const submit = (event: SubmitEvent) => {
    event.preventDefault();
    setChecked(true);
    const role = toChoice(
      plannedDraft(),
      props.options,
      props.team,
      props.planned,
    );
    if (role) {
      props.onSubmit(role);
      return;
    }
    firstInvalid()?.focus();
  };

  return (
    <form
      class="role-form"
      aria-labelledby={props.labelledBy}
      novalidate
      ref={(element) => (form = element)}
      onSubmit={submit}
    >
      <p class="role-form-intro">{text.intro}</p>

      <div class="role-form-grid">
        <div class="role-form-fields">
          <RoleIdentity
            ids={ids}
            area={draft().area}
            name={draft().customName}
            error={nameError()}
            onArea={(area) => change({ area })}
            onName={(customName) => change({ customName })}
          />

          <div class="single-agent-fields">
            <div class="single-agent-field">
              <label for={ids.client}>{strings.terminal.single.client}</label>
              <Dropdown
                id={ids.client}
                label={strings.terminal.single.client}
                value={draft().client}
                options={clients.map((client) => ({
                  value: client,
                  label: strings.team.clients[client],
                }))}
                onChange={(client) =>
                  change({
                    client,
                    model: props.options.models[client][0] ?? "",
                    effort: "",
                    account: roomiestAccount(
                      props.options,
                      client,
                      props.planned,
                    ),
                  })
                }
              />
            </div>
            <Show when={draft().client} keyed>
              {(client) => (
                <ModelPicker
                  options={demoModelOptions(
                    client,
                    props.options.models[client],
                  )}
                  model={draft().model}
                  effort={draft().effort}
                  onModel={(model) => change({ model, effort: "" })}
                  onEffort={(effort) => change({ effort })}
                  describedBy={ids.modelHint}
                />
              )}
            </Show>
          </div>
          <p id={ids.modelHint} class="role-hint">
            {text.modelHint}
          </p>

          <fieldset
            class="role-field"
            aria-describedby={
              shown("account")
                ? `${ids.accountError} ${ids.accountHint}`
                : ids.accountHint
            }
          >
            <legend>{text.account}</legend>
            <p id={ids.accountHint} class="role-hint">
              {props.place === "wizard"
                ? text.accountHintPlanned
                : text.accountHint}
            </p>
            <Show
              when={accounts().length > 0}
              fallback={
                <p class="role-error">
                  {text.noAccounts(strings.team.clients[draft().client])}
                </p>
              }
            >
              <AccountChoices
                name={ids.account}
                accounts={accounts()}
                selected={draft().account}
                planned={props.planned}
                invalid={Boolean(shown("account"))}
                onSelect={(account) => change({ account })}
              />
            </Show>
            <Show when={shown("account")}>
              <p id={ids.accountError} class="role-error" role="alert">
                {text.errors.account}
              </p>
            </Show>
          </fieldset>

          <fieldset
            class="role-field"
            aria-describedby={
              shown("reason")
                ? `${ids.reasonError} ${ids.reasonNote}`
                : ids.reasonNote
            }
          >
            <legend>{text.reason}</legend>
            <div
              class="choices"
              role="radiogroup"
              aria-invalid={shown("reason") ? "true" : undefined}
            >
              <For each={standingReasons}>
                {(reason) => (
                  <label class="choice">
                    <input
                      type="radio"
                      name={ids.reason}
                      value={reason}
                      checked={draft().reason === reason}
                      onChange={() => change({ reason })}
                    />
                    <span class="choice-text">
                      <span>{text.reasons[reason]}</span>
                    </span>
                  </label>
                )}
              </For>
            </div>
            <p id={ids.reasonNote} class="role-hint">
              {text.reasonNote}
            </p>
            <Show when={shown("reason")}>
              <p id={ids.reasonError} class="role-error" role="alert">
                {text.errors.reason}
              </p>
            </Show>
          </fieldset>

          <div class="role-field">
            <label for={ids.instruction}>{text.instruction}</label>
            <textarea
              id={ids.instruction}
              class="role-input"
              rows="3"
              maxlength={maxInstruction}
              aria-describedby={ids.instructionHint}
              value={draft().instruction}
              onInput={(event) =>
                change({ instruction: event.currentTarget.value })
              }
            />
            <p id={ids.instructionHint} class="role-hint">
              {text.instructionHint}
            </p>
          </div>
        </div>

        <div class="role-form-side">
          <section class="role-plan" aria-label={text.plan}>
            <Heading level={props.level}>{text.plan}</Heading>
            <ol class="role-steps">
              <li>
                <span>{text.steps.brief}</span>
                <span class="role-step-by">{by()}</span>
              </li>
              <li>
                <span {...modelIdAttributes(plannedDraft().model)}>
                  {text.steps.launch(modelLabel(), draft().account)}
                </span>
                <span class="role-step-by">{text.by.ade}</span>
              </li>
              <li>
                <span>{text.steps.roster}</span>
                <span class="role-step-by">{by()}</span>
              </li>
              <li>
                <span>{text.steps.watch}</span>
                <span class="role-step-by">{text.by.ade}</span>
              </li>
            </ol>
            <Show when={props.place === "wizard"}>
              <p class="role-hint">{text.withProject}</p>
            </Show>
            <Show when={comesBack()}>
              {(entry) => (
                <p class="role-note">
                  {text.revive(entry().agent.name, entry().removedAt)}
                </p>
              )}
            </Show>
          </section>

          <section class="role-cost" aria-label={text.cost}>
            <Heading level={props.level}>{text.cost}</Heading>
            <p class="role-cost-model">
              <span
                class="role-cost-strong"
                {...modelIdAttributes(plannedDraft().model)}
              >
                <ClientName client={teamClientIcon[draft().client]}>
                  {modelLabel()}
                </ClientName>
              </span>
              <Show when={draft().account}>
                {(account) => (
                  <>
                    {", "}
                    <span translate="no">{account()}</span>
                  </>
                )}
              </Show>
            </p>
            <Show when={outlook().account}>
              {(account) => (
                <div class="role-cost-week">
                  <Show
                    when={outlook().after !== null && outlook().before !== null}
                    fallback={<p>{text.weekUnknown(account().name)}</p>}
                  >
                    <p>
                      {text.week(
                        account().name,
                        outlook().before ?? 0,
                        Math.min(100, outlook().after ?? 0),
                      )}
                      <Show when={account().reset}>
                        {(reset) => <>{`, ${text.reset(reset())}`}</>}
                      </Show>
                    </p>
                    <Bar
                      value={quotaRemaining(outlook().after ?? 100)}
                      tone={quotaTone(quotaRemaining(outlook().after ?? 100))}
                    />
                  </Show>
                </div>
              )}
            </Show>
            <p>
              <Show when={outlook().cost} keyed fallback={text.moneyUnknown}>
                {(cost) => text.money(cost.usd7d)}
              </Show>
            </p>
            <p class="role-hint">{text.idle}</p>
            <Show when={noRoom()}>
              {(message) => <p class="role-warning">{message()}</p>}
            </Show>
            <Show when={outlook().room === "tight" && outlook().account}>
              {(account) => (
                <p class="role-warning">{text.tight(account().name)}</p>
              )}
            </Show>
          </section>

          <div class="role-form-actions">
            <button type="button" onClick={() => props.onCancel()}>
              {text.cancel}
            </button>
            <button type="submit" class="team-confirm">
              {text.confirm}
            </button>
          </div>
          <p class="team-dialog-note">{text.note}</p>
        </div>
      </div>
    </form>
  );
}

/** «Добавить роль» on the «Агенты» tab: the form as a view of its own. */
export function AddRoleView(props: {
  session: TeamSession;
  backLabel: string;
  onBack: () => void;
  /** The role is on the team and starting; focus goes to its row. */
  onAdded: (agentId: string) => void;
}) {
  const titleId = createUniqueId();
  const options = (): RoleOptions => ({
    accounts: props.session.team.accounts,
    models: props.session.team.models,
    costs: props.session.team.costs ?? [],
  });
  return (
    <div class="team-view role-add-view" role="group" aria-labelledby={titleId}>
      <TeamBack label={props.backLabel} onBack={props.onBack} />
      <h3 id={titleId} tabindex="-1" data-view-title>
        {text.title}
      </h3>
      <RoleForm
        options={options()}
        team={props.session.team.agents}
        removed={props.session.removed()}
        planned={nothingPlanned}
        place="project"
        labelledBy={titleId}
        level={4}
        onSubmit={(role) => props.onAdded(props.session.addRole(role))}
        onCancel={props.onBack}
      />
    </div>
  );
}
