// «Новый проект»: four steps, one
// question each. The team step uses the same role form as the project's
// «Агенты» tab (ADE-10m), so a team set here can grow there later. On demo
// data nothing is created: «Да, создать» says so.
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
import { ClientName } from "../clients/ClientMark";
import { teamClientIcon } from "../clients/marks";
import type { Project } from "../data/projects-source";
import { PlusIcon } from "../shell/icons";
import { useNotice } from "../shell/notice";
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
import { wizardSteps, type WizardNav, type WizardStep } from "./wizard-nav";
import "../team/team.css";
import "./wizard.css";

const text = strings.wizard;
const draftKey = "ade.newProject";
const maxFolder = 40;
const folderRule = /^[a-z0-9][a-z0-9-]*$/;

type CodeKind = "new" | "existing";

interface Draft {
  title: string;
  folder: string;
  /** The owner typed the folder; the title no longer changes it. */
  folderTyped: boolean;
  code: CodeKind;
  source: string;
  roles: RoleChoice[];
}

const emptyDraft: Draft = {
  title: "",
  folder: "",
  folderTyped: false,
  code: "new",
  source: "",
  roles: [],
};

const latin: Record<string, string> = {
  а: "a",
  б: "b",
  в: "v",
  г: "g",
  д: "d",
  е: "e",
  ё: "e",
  ж: "zh",
  з: "z",
  и: "i",
  й: "y",
  к: "k",
  л: "l",
  м: "m",
  н: "n",
  о: "o",
  п: "p",
  р: "r",
  с: "s",
  т: "t",
  у: "u",
  ф: "f",
  х: "kh",
  ц: "ts",
  ч: "ch",
  ш: "sh",
  щ: "shch",
  ъ: "",
  ы: "y",
  ь: "",
  э: "e",
  ю: "yu",
  я: "ya",
};

/** The folder name a title suggests: Russian letters in Latin, dashes. */
export function folderFor(title: string): string {
  return [...title.toLocaleLowerCase(strings.locale)]
    .map((char) => latin[char] ?? char)
    .join("")
    .replace(/[^a-z0-9]+/g, "-")
    .replace(/^-+|-+$/g, "")
    .slice(0, maxFolder)
    .replace(/-+$/, "");
}

function readDraft(): Draft {
  try {
    const saved: unknown = JSON.parse(sessionStorage.getItem(draftKey) ?? "");
    if (typeof saved !== "object" || saved === null) return emptyDraft;
    return { ...emptyDraft, ...(saved as Partial<Draft>) };
  } catch {
    return emptyDraft;
  }
}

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
  /** Leave for a project that already has the folder, on its roles. */
  onOpenProject: (projectId: string, tab: "agents") => void;
}) {
  const notice = useNotice();
  const source = useContext(TeamSourceContext);
  const options = createMemo(() => source.getRoleOptions());
  const [draft, setDraft] = createSignal<Draft>(readDraft());
  const [checked, setChecked] = createSignal(false);
  const [adding, setAdding] = createSignal(false);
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
    form: createUniqueId(),
  };
  let card: HTMLElement | undefined;

  createEffect(
    () => JSON.stringify(draft()),
    (saved) => {
      sessionStorage.setItem(draftKey, saved);
    },
  );

  const change = (patch: Partial<Draft>) =>
    setDraft((current) => ({ ...current, ...patch }));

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
  const sourceError = () =>
    draft().code === "existing" && !draft().source.trim()
      ? text.code.errors.source
      : null;
  const stepValid = (step: WizardStep) =>
    step === "name"
      ? !titleError() && !folderError()
      : step === "code"
        ? !sourceError()
        : true;

  // A new step puts focus on its question, however it came: «Далее»,
  // «Назад», «Изменить» or the browser's back.
  createEffect(
    () => props.step,
    (step, previous) => {
      if (previous !== undefined && step !== previous)
        document.getElementById(ids.question)?.focus();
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
    props.nav.go(following);
  };

  const back = () => {
    setChecked(false);
    props.nav.back(props.step);
  };

  const cancel = () => {
    sessionStorage.removeItem(draftKey);
    props.nav.close();
  };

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

      <section
        class="wizard-card"
        data-step={props.step}
        aria-labelledby={ids.question}
        ref={(element) => (card = element)}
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
                        sessionStorage.removeItem(draftKey);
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
                      onChange={() => change({ code: kind })}
                    />
                    <span class="choice-text">
                      <span class="choice-label">
                        {kind === "new" ? text.code.new : text.code.existing}
                      </span>
                      <span class="choice-detail">
                        {kind === "new"
                          ? text.code.newHint
                          : text.code.existingHint}
                      </span>
                    </span>
                  </label>
                )}
              </For>
            </div>
            <Show when={draft().code === "existing"}>
              <div class="role-field">
                <label for={ids.source}>{text.code.source}</label>
                <input
                  id={ids.source}
                  class="role-input mono"
                  type="text"
                  autocomplete="off"
                  spellcheck={false}
                  translate="no"
                  value={draft().source}
                  aria-invalid={checked() && sourceError() ? "true" : undefined}
                  aria-describedby={
                    checked() && sourceError() ? ids.sourceError : undefined
                  }
                  onInput={(event) =>
                    change({ source: event.currentTarget.value })
                  }
                />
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
                      roles: draft().roles.filter((role) => role.name !== name),
                    });
                    notice.say(text.agents.removed(name));
                    onSettled(() =>
                      document.getElementById(`${ids.form}-add`)?.focus(),
                    );
                  }}
                />
              </Loading>
            </Errored>
          </Match>

          <Match when={props.step === "plan"}>
            <h3 id={ids.question} tabindex="-1">
              {text.plan.question(draft().title.trim())}
            </h3>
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
          </Match>
        </Switch>

        <Show when={!(props.step === "agents" && adding())}>
          <div class="wizard-actions">
            <Show when={props.step !== "name"}>
              <button type="button" onClick={back}>
                {text.back}
              </button>
            </Show>
            <Show
              when={props.step === "plan"}
              fallback={
                <button type="button" class="team-confirm" onClick={next}>
                  {text.next}
                </button>
              }
            >
              <button
                type="button"
                class="team-confirm"
                onClick={() => notice.say(text.plan.demo)}
              >
                {text.plan.create}
              </button>
            </Show>
          </div>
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
                <span class="wizard-member-model">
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
                <span class="wizard-member-model">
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
