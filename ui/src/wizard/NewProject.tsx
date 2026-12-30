// «Новый проект»: four steps, one
// question each. On demo data the team step uses the same role form as the
// project's «Агенты» tab (ADE-10m), and the plan is a preview.
// On a core with `create_project` the code step takes a repository
// folder, the agents step the team or one agent, and the plan step is the
// core's plan and the creation (CoreCreate.tsx, projects.md).
import {
  Errored,
  For,
  Loading,
  Match,
  Show,
  Switch,
  createEffect,
  createMemo,
  createSignal,
  createUniqueId,
  onSettled,
  refresh,
  useContext,
} from "solid-js";
import { canPickFolder, pickFolder } from "../accounts/folderPicker";
import { ClientName } from "../clients/ClientMark";
import { modelIdAttributes } from "../clients/model-name";
import {
  ErrorMessage,
  Progress,
  createAction,
  createAnswerView,
  useCore,
} from "../core/parts";
import { teamClientIcon } from "../clients/marks";
import type { Project } from "../data/projects-source";
import { PlusIcon } from "../shell/icons";
import { useNotice } from "../shell/notice";
import { createPress } from "../shell/press";
import { showPlaceholderControls } from "../shell/placeholder-controls";
import { strings } from "../strings";
import { RoleForm } from "../team/RoleForm";
import {
  costOf,
  plannedShares,
  roomiestAccount,
  standingModel,
  type RoleChoice,
} from "../team/roles";
import { clientModel } from "../team/session";
import {
  TeamSourceContext,
  type ClientId,
  type RoleOptions,
} from "../team/team-source";
import { memoryAvailable } from "../core/MemoryDiscovery";
import { CoreAgentsStep, CorePlanStep } from "./CoreCreate";
import {
  changeDraft,
  chooseExisting,
  clearDraft,
  draft,
  goOn,
  linkNotKept,
  resumed,
  startsNobody,
  type Draft,
} from "./draft";
import { folderFor, maxFolder } from "./folder";
import { wizardSteps, type WizardNav, type WizardStep } from "./wizard-nav";
import "../team/team.css";
import "./wizard.css";

const text = strings.wizard;
const folderRule = /^[a-z0-9][a-z0-9-]*$/;

/** The fixed roles of every team: the PM and the development lead. */
interface FixedRole {
  name: string;
  hint: string;
  client: ClientId;
  model: string;
  account: string | null;
}

function Stepper(props: { current: WizardStep }) {
  const index = () => wizardSteps.indexOf(props.current);
  return (
    <ol class="wizard-steps" aria-label={text.stepsLabel}>
      <For each={wizardSteps}>
        {(step, position) => (
          <li
            class="wizard-step"
            data-state={
              position() < index()
                ? "done"
                : position() === index()
                  ? "current"
                  : "next"
            }
            aria-current={position() === index() ? "step" : undefined}
          >
            <span class="wizard-step-mark" aria-hidden="true">
              {position() < index() ? "✓" : strings.number(position() + 1)}
            </span>
            <span class="wizard-step-name">
              {position() < index()
                ? text.stepDone(text.steps[step])
                : text.steps[step]}
            </span>
          </li>
        )}
      </For>
    </ol>
  );
}

export function NewProject(props: {
  nav: WizardNav;
  step: WizardStep;
  projects: readonly Project[];
  projectHref: (projectId: string, tab: "agents") => string;
  /** Leave for a project: the one that has the folder, or the one made. */
  onOpenProject: (projectId: string, tab: "agents" | "overview") => void;
}) {
  const notice = useNotice();
  const source = useContext(TeamSourceContext);
  // Demo role options; the real core's steps read the core's accounts.
  const options = createMemo(() => source.getRoleOptions());
  const core = useCore();
  /** The core's creation operations; null on demo data. */
  const creation = () => core?.creation() ?? null;
  /** A creation on the real core that the wizard follows. */
  const following = () => !!core && !!draft().creation;
  /** «Пока никого не запускать»: the project joins the list, without a plan. */
  const joining = () => !!creation() && !following() && startsNobody();
  const join = createAction(core ?? undefined);
  const [checked, setChecked] = createSignal(false);
  const [adding, setAdding] = createSignal(false);
  /** The role whose settings the plan opens on the step «Агенты». */
  const [openRole, setOpenRole] = createSignal<string | null>(null);
  const [pickingFolder, setPickingFolder] = createSignal(false);
  const [pickFailed, setPickFailed] = createSignal(false);
  const ids = {
    question: createUniqueId(),
    title: createUniqueId(),
    folder: createUniqueId(),
    folderHint: createUniqueId(),
    titleError: createUniqueId(),
    folderError: createUniqueId(),
    code: createUniqueId(),
    source: createUniqueId(),
    sourceError: createUniqueId(),
    sourceHint: createUniqueId(),
    pickFailed: createUniqueId(),
    form: createUniqueId(),
  };
  let card: HTMLElement | undefined;
  const press = createPress();
  // The core's refusal stands over the button.
  const joinError = press.hold(join.error);
  const answer = createAnswerView(joinError, join.running, {
    error: join.error,
  });

  const change = (patch: Partial<Draft>) => changeDraft(patch);

  const titleError = () =>
    draft().title.trim() ? null : text.name.errors.empty;
  /** The project that already lives in the chosen folder. */
  const existing = () =>
    props.projects.find((project) => project.key === draft().folder) ?? null;
  const folderError = () => {
    const folder = draft().folder;
    if (!folderRule.test(folder) || folder.length > maxFolder)
      return text.name.errors.folder;
    if (existing()) return text.name.errors.taken(folder);
    return null;
  };
  const cloning = () => draft().code === "clone";
  const sourceError = () => {
    if (cloning()) return draft().cloneUrl.trim() ? null : text.core.urlEmpty;
    if (draft().code !== "existing" || draft().source.trim()) return null;
    return creation() ? text.core.pathError : text.code.errors.source;
  };
  // A creation under way is past every question.
  const stepValid = (step: WizardStep) =>
    draft().creation
      ? true
      : step === "name"
        ? !titleError() && !folderError()
        : step === "code"
          ? !sourceError()
          : step !== "agents" || !joining();

  // A new step puts focus on its question, however it came: «Далее»,
  // «Назад», «Изменить» or the browser's back.
  createEffect(
    () => props.step,
    (step, previous) => {
      const answers = draft();
      if (step !== "plan" && answers.deferStart && !answers.creation)
        changeDraft({ step, deferStart: false, deferFull: null });
      else if (step !== answers.step) changeDraft({ step });
      if (previous === undefined || step === previous) return;
      const role = step === "agents" ? openRole() : null;
      const client = role
        ? card?.querySelector<HTMLElement>(
            `[data-agent="${role}"] .wizard-agent-fields [role="combobox"]`,
          )
        : null;
      (client ?? document.getElementById(ids.question))?.focus();
    },
  );

  // A later step opened by its address before the earlier ones are answered
  // goes back to the first unanswered one.
  createEffect(
    () => {
      const at = wizardSteps.indexOf(props.step);
      return wizardSteps.find((step, index) => index < at && !stepValid(step));
    },
    (unanswered) => {
      if (unanswered) props.nav.replace(unanswered);
    },
  );

  // A creation the core has (or may have) under way owns the wizard: an
  // earlier step reached by the browser's back or its address shows its
  // progress instead, so answers it no longer reads cannot be edited.
  createEffect(
    () => (following() ? props.step : null),
    (step) => {
      if (step && step !== "plan") props.nav.replace("plan");
    },
  );

  const next = () => {
    setChecked(true);
    if (!stepValid(props.step)) {
      onSettled(() =>
        card?.querySelector<HTMLElement>('[aria-invalid="true"]')?.focus(),
      );
      return;
    }
    const at = wizardSteps.indexOf(props.step);
    const following = wizardSteps[at + 1];
    if (!following) return;
    setChecked(false);
    setOpenRole(null);
    goOn();
    props.nav.go(following);
  };

  const back = () => {
    setChecked(false);
    setOpenRole(null);
    goOn();
    props.nav.back(props.step);
  };

  const cancel = () => {
    clearDraft();
    props.nav.close();
  };

  const add = async () => {
    const { source, title, folder } = draft();
    let added: Project | undefined;
    await join.run(async (track) => {
      added = await core!.registerProject(source.trim(), track, {
        name: title.trim(),
        key: folder,
      });
    });
    if (!added) return;
    clearDraft();
    props.onOpenProject(added.id, "overview");
  };

  async function chooseFolder() {
    setPickingFolder(true);
    setPickFailed(false);
    try {
      const path = await pickFolder(text.core.path);
      if (path && props.step === "code" && draft().code === "existing") {
        change({ source: path });
      }
    } catch {
      if (props.step === "code" && draft().code === "existing") {
        setPickFailed(true);
        onSettled(() => document.getElementById(ids.source)?.focus());
      }
    } finally {
      setPickingFolder(false);
    }
  }

  const folderName = () => draft().folder || "…";
  const folderPath = () => `~/project/${folderName()}`;
  const worktreePath = () => `~/project/.worktrees/${folderName()}/`;

  return (
    <section class="wizard" aria-labelledby="wizard-title">
      <header class="wizard-head">
        <span class="wizard-icon" aria-hidden="true">
          <PlusIcon />
        </span>
        <div class="wizard-head-text">
          <h2 id="wizard-title" tabindex="-1">
            {text.title}
          </h2>
          <p class="muted">
            {text.stepOf(
              wizardSteps.indexOf(props.step) + 1,
              wizardSteps.length,
            )}
          </p>
        </div>
        <button type="button" class="ov-button" onClick={cancel}>
          {text.cancel}
        </button>
      </header>

      <Stepper current={props.step} />

      <Show when={resumed()}>
        <p class="role-note wizard-resumed" role="status">
          {text.core.resumed}
        </p>
      </Show>

      <section
        class="wizard-card"
        data-step={props.step}
        aria-labelledby={ids.question}
        ref={(element) => (card = element)}
        onPointerDown={press.begin}
      >
        <Switch>
          <Match when={props.step === "name"}>
            <h3 id={ids.question} tabindex="-1">
              {text.name.question}
            </h3>
            <div class="role-field">
              <label for={ids.title}>{text.name.field}</label>
              <input
                id={ids.title}
                class="role-input"
                type="text"
                autocomplete="off"
                value={draft().title}
                aria-invalid={checked() && titleError() ? "true" : undefined}
                aria-describedby={
                  checked() && titleError() ? ids.titleError : undefined
                }
                onInput={(event) => {
                  const title = event.currentTarget.value;
                  change(
                    draft().folderTyped
                      ? { title }
                      : { title, folder: folderFor(title) },
                  );
                }}
                onKeyDown={(event) => {
                  if (event.key === "Enter") {
                    event.preventDefault();
                    next();
                  }
                }}
              />
              <Show when={checked() && titleError()}>
                {(message) => (
                  <p id={ids.titleError} class="role-error" role="alert">
                    {message()}
                  </p>
                )}
              </Show>
            </div>
            <div class="role-field">
              <label for={ids.folder}>{text.name.folder}</label>
              <input
                id={ids.folder}
                class="role-input mono"
                type="text"
                autocomplete="off"
                spellcheck={false}
                translate="no"
                value={draft().folder}
                aria-invalid={checked() && folderError() ? "true" : undefined}
                aria-describedby={
                  checked() && folderError()
                    ? `${ids.folderError} ${ids.folderHint}`
                    : ids.folderHint
                }
                onInput={(event) =>
                  change({
                    folder: event.currentTarget.value.trim(),
                    folderTyped: true,
                  })
                }
              />
              <p id={ids.folderHint} class="role-hint" translate="no">
                {text.name.folderHint(folderPath())}
              </p>
              <Show when={checked() && folderError()}>
                {(message) => (
                  <p id={ids.folderError} class="role-error" role="alert">
                    {message()}
                  </p>
                )}
              </Show>
              <Show when={checked() && existing()}>
                {(project) => (
                  <div class="role-note wizard-existing">
                    <p>{text.name.existing(project().name)}</p>
                    <a
                      class="team-link"
                      href={props.projectHref(project().id, "agents")}
                      onClick={(event) => {
                        if (
                          event.button !== 0 ||
                          event.metaKey ||
                          event.ctrlKey ||
                          event.shiftKey ||
                          event.altKey
                        )
                          return;
                        event.preventDefault();
                        clearDraft();
                        props.onOpenProject(project().id, "agents");
                      }}
                    >
                      {text.name.openAgents(project().name)}
                    </a>
                  </div>
                )}
              </Show>
            </div>
          </Match>

          <Match when={props.step === "code"}>
            <h3 id={ids.question} tabindex="-1">
              {text.code.question}
            </h3>
            <div
              class="choices"
              role="radiogroup"
              aria-labelledby={ids.question}
            >
              <For each={["new", "existing"] as const}>
                {(kind) => (
                  <label class="choice">
                    <input
                      type="radio"
                      name={ids.code}
                      value={kind}
                      checked={draft().code === kind}
                      onChange={() =>
                        kind === "existing"
                          ? chooseExisting(creation() && core?.projectsRoot())
                          : change({ code: kind })
                      }
                    />
                    <span class="choice-text">
                      <span class="choice-label">
                        {kind === "new" ? text.code.new : text.code.existing}
                      </span>
                      <span class="choice-detail">
                        {kind === "new"
                          ? text.code.newHint
                          : creation()
                            ? text.core.existingHint
                            : text.code.existingHint}
                      </span>
                    </span>
                  </label>
                )}
              </For>
              <Show when={creation()}>
                <label class="choice">
                  <input
                    type="radio"
                    name={ids.code}
                    value="clone"
                    checked={cloning()}
                    onChange={() => change({ code: "clone" })}
                  />
                  <span class="choice-text">
                    <span class="choice-label">{text.core.clone}</span>
                    <span class="choice-detail">{text.core.cloneHint}</span>
                  </span>
                </label>
              </Show>
            </div>
            <Show when={draft().code !== "new"}>
              <div class="role-field">
                <label for={ids.source}>
                  {cloning()
                    ? text.core.url
                    : creation()
                      ? text.core.path
                      : text.code.source}
                </label>
                <div class="wizard-source-entry">
                  <input
                    id={ids.source}
                    class="role-input mono"
                    type="text"
                    autocomplete="off"
                    spellcheck={false}
                    translate="no"
                    value={cloning() ? draft().cloneUrl : draft().source}
                    aria-invalid={
                      checked() && sourceError() ? "true" : undefined
                    }
                    aria-describedby={
                      [
                        checked() && sourceError() ? ids.sourceError : null,
                        cloning() && linkNotKept() ? ids.sourceHint : null,
                        !cloning() && pickFailed() ? ids.pickFailed : null,
                      ]
                        .filter(Boolean)
                        .join(" ") || undefined
                    }
                    onInput={(event) => {
                      setPickFailed(false);
                      change(
                        cloning()
                          ? { cloneUrl: event.currentTarget.value }
                          : { source: event.currentTarget.value },
                      );
                    }}
                  />
                  <Show when={creation() && !cloning() && canPickFolder()}>
                    <button
                      type="button"
                      class="ov-button"
                      disabled={pickingFolder()}
                      onClick={() => void chooseFolder()}
                    >
                      {strings.control.projectCompaction.chooseFolder}
                    </button>
                  </Show>
                </div>
                <Show when={!cloning() && pickFailed()}>
                  <p id={ids.pickFailed} class="role-error" role="alert">
                    {strings.ownerPages.pickFailed}
                  </p>
                </Show>
                <Show when={cloning() && linkNotKept()}>
                  <p id={ids.sourceHint} class="role-hint">
                    {text.core.linkNotKept}
                  </p>
                </Show>
                <Show when={checked() && sourceError()}>
                  {(message) => (
                    <p id={ids.sourceError} class="role-error" role="alert">
                      {message()}
                    </p>
                  )}
                </Show>
              </div>
            </Show>
            <dl class="wizard-paths">
              <div>
                <dt>{text.code.folder}</dt>
                <dd class="mono" translate="no">
                  {folderPath()}
                </dd>
              </div>
              <div>
                <dt>{text.code.worktrees}</dt>
                <dd class="mono" translate="no">
                  {worktreePath()}
                </dd>
              </div>
            </dl>
            <p class="role-hint">{text.code.layout}</p>
          </Match>

          <Match when={props.step === "agents"}>
            <h3 id={ids.question} tabindex="-1">
              {text.agents.question}
            </h3>
            <Show when={creation()}>
              <CoreAgentsStep
                accounts={core?.accounts() ?? null}
                control={creation()?.roleControl() ?? false}
                busy={join.running()}
                hold={press.hold}
                openRole={openRole()}
              />
            </Show>
            <Show when={!creation()}>
              <Errored
                fallback={(_error, reset) => (
                  <div class="region-empty" role="alert">
                    <p>{text.agents.loadFailed}</p>
                    <button
                      type="button"
                      onClick={() => {
                        refresh(options).catch(() => undefined);
                        reset();
                      }}
                    >
                      {text.agents.retry}
                    </button>
                  </div>
                )}
              >
                <Loading
                  fallback={
                    <p class="muted" role="status">
                      {text.agents.loading}
                    </p>
                  }
                >
                  <TeamStep
                    options={options()}
                    roles={draft().roles}
                    adding={adding()}
                    formId={ids.form}
                    onAdding={(open) => {
                      setAdding(open);
                      onSettled(() =>
                        document
                          .getElementById(
                            open ? `${ids.form}-title` : `${ids.form}-add`,
                          )
                          ?.focus(),
                      );
                    }}
                    onAdd={(role) => {
                      change({ roles: [...draft().roles, role] });
                      setAdding(false);
                      notice.say(text.agents.joined(role.name));
                      onSettled(() =>
                        document.getElementById(`${ids.form}-add`)?.focus(),
                      );
                    }}
                    onRemove={(name) => {
                      change({
                        roles: draft().roles.filter(
                          (role) => role.name !== name,
                        ),
                      });
                      notice.say(text.agents.removed(name));
                      onSettled(() =>
                        document.getElementById(`${ids.form}-add`)?.focus(),
                      );
                    }}
                  />
                </Loading>
              </Errored>
            </Show>
          </Match>

          <Match when={props.step === "plan"}>
            <h3 id={ids.question} tabindex="-1">
              {text.plan.question(draft().title.trim())}
            </h3>
            <Show when={core && !joining() && creation()}>
              {(actions) => (
                <CorePlanStep
                  creation={actions()}
                  memorySetup={memoryAvailable(core)}
                  accounts={core?.accounts() ?? null}
                  hold={press.hold}
                  register={(path) => core!.registerProject(path)}
                  questionId={ids.question}
                  onStep={(step) => {
                    goOn();
                    props.nav.go(step);
                  }}
                  onRole={(role) => {
                    setOpenRole(role);
                    goOn();
                    props.nav.go("agents");
                  }}
                  onBack={back}
                  onOpenProject={props.onOpenProject}
                  onDone={(id, tab) => {
                    props.onOpenProject(id, tab);
                    core!.offerMemory?.(id);
                  }}
                  onClose={() => props.nav.close()}
                />
              )}
            </Show>
            <Show when={following() && !creation()}>
              <p class="role-note" role="status">
                {text.core.lost}
              </p>
            </Show>
            <Show when={!creation() && !following()}>
              <Loading
                fallback={
                  <p class="muted" role="status">
                    {text.agents.loading}
                  </p>
                }
              >
                <PlanStep
                  options={options()}
                  draft={draft()}
                  folderPath={folderPath()}
                  onChange={(step) => props.nav.go(step)}
                />
              </Loading>
            </Show>
          </Match>
        </Switch>

        <Show when={props.step === "agents" && joining()}>
          <Progress action={join} what={strings.core.newProject.adding} />
        </Show>
        <Show
          when={
            !(props.step === "agents" && adding()) &&
            !(props.step === "plan" && (creation() || following()))
          }
        >
          <div class="wizard-actions">
            <Show when={props.step !== "name"}>
              <button type="button" disabled={join.running()} onClick={back}>
                {text.back}
              </button>
            </Show>
            <Show
              when={props.step === "plan"}
              fallback={
                <Show
                  when={props.step === "agents" && joining()}
                  fallback={
                    <button type="button" class="team-confirm" onClick={next}>
                      {text.next}
                    </button>
                  }
                >
                  <button
                    type="button"
                    class="team-confirm"
                    disabled={join.running()}
                    onClick={() => void add()}
                  >
                    {strings.core.newProject.submit}
                  </button>
                </Show>
              }
            >
              <Show when={showPlaceholderControls}>
                <button
                  type="button"
                  class="team-confirm"
                  onClick={() => notice.say(text.plan.demo)}
                >
                  {text.plan.create}
                </button>
              </Show>
            </Show>
          </div>
        </Show>
        <Show when={props.step === "agents" && joining() && joinError()}>
          {(error) => <ErrorMessage error={error()} place={answer.place} />}
        </Show>
      </section>
    </section>
  );
}

/** The PM and the lead with the model and account the standing rule gives. */
function fixedRoles(options: RoleOptions): FixedRole[] {
  const model = standingModel(options);
  const client = model?.client ?? "claude";
  const shares = new Map<string, number>();
  const pick = () => {
    const account = roomiestAccount(options, client, shares);
    const cost = costOf(options, client, model?.model ?? "");
    if (account && cost)
      shares.set(account, (shares.get(account) ?? 0) + cost.weekShare);
    return account;
  };
  return [
    {
      name: text.agents.pm,
      hint: text.agents.pmHint,
      client,
      model: model?.model ?? "",
      account: pick(),
    },
    {
      name: text.agents.development,
      hint: text.agents.developmentHint,
      client,
      model: model?.model ?? "",
      account: pick(),
    },
  ];
}

function teamCost(options: RoleOptions, roles: readonly RoleChoice[]): number {
  return [...fixedRoles(options), ...roles].reduce(
    (sum, role) => sum + (costOf(options, role.client, role.model)?.usd7d ?? 0),
    0,
  );
}

function TeamStep(props: {
  options: RoleOptions;
  roles: readonly RoleChoice[];
  adding: boolean;
  formId: string;
  onAdding: (open: boolean) => void;
  onAdd: (role: RoleChoice) => void;
  onRemove: (name: string) => void;
}) {
  const fixed = createMemo(() => fixedRoles(props.options));
  const all = () => [
    ...fixed().map((role) => ({ ...role, account: role.account ?? "" })),
    ...props.roles,
  ];
  // Week share the team already takes, so the next role sees what is left.
  const planned = createMemo(() => plannedShares(props.options, all()));
  const members = () => [
    ...fixed().map(({ name }) => ({ name, state: "working" as const })),
    ...props.roles.map(({ name, area }) => ({
      name,
      state: "working" as const,
      standing: { area },
    })),
  ];
  const cost = (client: ClientId, model: string) =>
    costOf(props.options, client, model)?.usd7d ?? null;
  const teamTitle = createUniqueId();

  return (
    <div class="wizard-team-step">
      <section class="wizard-team" aria-labelledby={teamTitle}>
        <h4 id={teamTitle} class="visually-hidden">
          {text.agents.team}
        </h4>
        <ul class="wizard-team-list" aria-label={text.agents.team}>
          <For each={fixed()}>
            {(role) => (
              <li class="wizard-member">
                <span class="wizard-member-name">{role.name}</span>
                <span class="wizard-member-hint">{role.hint}</span>
                <span
                  class="wizard-member-model"
                  {...modelIdAttributes(role.model)}
                >
                  <ClientName client={teamClientIcon[role.client]}>
                    {clientModel(role)}
                  </ClientName>
                  <Show when={role.account}>
                    {(account) => (
                      <>
                        {", "}
                        <span translate="no">{account()}</span>
                      </>
                    )}
                  </Show>
                </span>
                <span class="wizard-member-state">{text.agents.always}</span>
                <span class="wizard-member-cost">
                  <Show when={cost(role.client, role.model)}>
                    {(usd) => text.agents.cost(usd())}
                  </Show>
                </span>
              </li>
            )}
          </For>
          <For each={props.roles}>
            {(role) => (
              <li class="wizard-member" data-added="">
                <span class="wizard-member-name">{role.name}</span>
                <span class="wizard-member-hint">
                  {strings.team.roleForm.reasons[role.reason]}
                </span>
                <span
                  class="wizard-member-model"
                  {...modelIdAttributes(role.model)}
                >
                  <ClientName client={teamClientIcon[role.client]}>
                    {clientModel(role)}
                  </ClientName>
                  {", "}
                  <span translate="no">{role.account}</span>
                </span>
                <span class="wizard-member-state">{text.agents.added}</span>
                <span class="wizard-member-cost">
                  <Show when={cost(role.client, role.model)}>
                    {(usd) => text.agents.cost(usd())}
                  </Show>
                </span>
                <button
                  type="button"
                  class="ov-button wizard-member-remove"
                  aria-label={text.agents.remove(role.name)}
                  onClick={() => props.onRemove(role.name)}
                >
                  {text.agents.removeShort}
                </button>
              </li>
            )}
          </For>
        </ul>
        <p class="wizard-total">
          {text.agents.total(
            fixed().length + props.roles.length,
            teamCost(props.options, props.roles),
          )}
        </p>
        <p class="role-hint">{text.agents.workers}</p>
      </section>

      <Show
        when={props.adding}
        fallback={
          <button
            type="button"
            id={`${props.formId}-add`}
            class="ov-button wizard-add"
            onClick={() => props.onAdding(true)}
          >
            <PlusIcon />
            {strings.team.roleForm.title}
          </button>
        }
      >
        <section class="wizard-role" aria-labelledby={`${props.formId}-title`}>
          <h4 id={`${props.formId}-title`} tabindex="-1">
            {strings.team.roleForm.title}
          </h4>
          <RoleForm
            options={props.options}
            team={members()}
            removed={[]}
            planned={planned()}
            place="wizard"
            labelledBy={`${props.formId}-title`}
            level={5}
            onSubmit={props.onAdd}
            onCancel={() => props.onAdding(false)}
          />
        </section>
      </Show>
    </div>
  );
}

function PlanStep(props: {
  options: RoleOptions;
  draft: Draft;
  folderPath: string;
  onChange: (step: WizardStep) => void;
}) {
  const names = () =>
    [
      text.agents.development,
      ...props.draft.roles.map((role) => role.name),
    ].join(", ");
  const team = () =>
    [
      text.agents.pm,
      text.agents.development,
      ...props.draft.roles.map((role) => role.name),
    ].join(", ");
  return (
    <div class="wizard-plan">
      <section class="wizard-answers" aria-label={text.plan.answers}>
        <h4>{text.plan.answers}</h4>
        <dl>
          <div>
            <dt>{text.steps.name}</dt>
            <dd>
              {props.draft.title.trim()}{" "}
              <span class="muted mono" translate="no">
                {props.folderPath}
              </span>
            </dd>
            <button
              type="button"
              class="team-link"
              aria-label={text.plan.change(text.steps.name)}
              onClick={() => props.onChange("name")}
            >
              {text.plan.edit}
            </button>
          </div>
          <div>
            <dt>{text.steps.code}</dt>
            <dd>
              {props.draft.code === "new"
                ? text.plan.repoNew(props.folderPath)
                : text.plan.repoExisting(props.draft.source.trim())}
            </dd>
            <button
              type="button"
              class="team-link"
              aria-label={text.plan.change(text.steps.code)}
              onClick={() => props.onChange("code")}
            >
              {text.plan.edit}
            </button>
          </div>
          <div>
            <dt>{text.steps.agents}</dt>
            <dd>{team()}</dd>
            <button
              type="button"
              class="team-link"
              aria-label={text.plan.change(text.steps.agents)}
              onClick={() => props.onChange("agents")}
            >
              {text.plan.edit}
            </button>
          </div>
        </dl>
      </section>
      <section class="role-plan" aria-label={text.plan.plan}>
        <h4>{text.plan.plan}</h4>
        <ol class="role-steps">
          <li>
            <span>{text.plan.folder}</span>
          </li>
          <li>
            <span>{text.plan.pm}</span>
          </li>
          <li>
            <span>{text.plan.roles(names())}</span>
          </li>
          <li>
            <span>{text.plan.ready}</span>
          </li>
        </ol>
        <p>{text.plan.cost(teamCost(props.options, props.draft.roles))}</p>
      </section>
    </div>
  );
}
