// «Новый проект» on a core with `create_project` (projects.md): the agents
// step with the «Команда» or «Один агент» choice and each role's client,
// account and model; the plan the core reads (`project.plan`) with its
// problems; one «Да» with the `op_id` kept in the draft; then the creation's
// steps, its failure with the next action, a retry or another account under
// a new approval, and cancel.
import {
  For,
  Show,
  createEffect,
  createMemo,
  createSignal,
  createUniqueId,
  onSettled,
} from "solid-js";
import { ceilingText } from "../accounts/gates";
import { ClientMark, ClientName } from "../clients/ClientMark";
import { ErrorMessage } from "../core/parts";
import type {
  AccountActions,
  CreationActions,
  Project,
} from "../data/projects-source";
import { CoreError, newOpId } from "../ipc/client";
import type { Args } from "../ipc/wire";
import type {
  Common_Account,
  Common_AccountClient,
  Common_ProjectCreatePlan,
  Common_ProjectCreation,
} from "../ipc/wire.generated";
import { Dropdown } from "../shell/Dropdown";
import { strings } from "../strings";
import {
  creationLine,
  draftArgs,
  failedLine,
  failureText,
  failedStart,
  plannedSteps,
  problemActions,
  problemText,
  roleTitle,
  stepName,
  writeLine,
  type ProblemAction,
} from "./creation";
import {
  changeAgent,
  changeDraft,
  clearDraft,
  draft,
  type AgentKey,
  type AgentMode,
} from "./draft";
import type { WizardStep } from "./wizard-nav";

const text = strings.wizard.core;
const clients: readonly Common_AccountClient[] = [
  "claude_code",
  "codex",
  "qwen_code",
  "antigravity",
];

interface Member {
  key: AgentKey;
  name: string;
  hint: string;
  now: boolean;
}

function members(mode: AgentMode): Member[] {
  const agents = strings.wizard.agents;
  return mode === "single"
    ? [{ key: "agent", name: text.agent, hint: text.agentHint, now: true }]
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
    : ceilingText(account);
}

function AgentRow(props: {
  member: Member;
  accounts: readonly Common_Account[];
}) {
  const [open, setOpen] = createSignal(false);
  const ids = {
    fields: createUniqueId(),
    client: createUniqueId(),
    account: createUniqueId(),
    model: createUniqueId(),
  };
  const pick = () => draft().agents[props.member.key];
  const own = () =>
    props.accounts.filter((account) => account.client === pick().client);
  const accountLabel = () =>
    own().find((account) => account.id === pick().account)?.label ??
    text.launchOrder;
  return (
    <li class="wizard-member wizard-member-core" data-agent={props.member.key}>
      <span class="wizard-member-name">{props.member.name}</span>
      <span class="wizard-member-hint">{props.member.hint}</span>
      <span class="wizard-member-model">
        <ClientName client={pick().client}>
          <span>
            {`${strings.accounts.clients[pick().client]}, ${
              pick().model.trim() || text.modelDefault
            }, ${accountLabel()}`}
          </span>
        </ClientName>
      </span>
      <span class="wizard-member-state">
        {props.member.now ? text.startsNow : text.waits}
      </span>
      <button
        type="button"
        class="ov-button wizard-member-remove"
        aria-expanded={open() ? "true" : "false"}
        aria-controls={ids.fields}
        aria-label={text.configure(props.member.name)}
        onClick={() => setOpen(!open())}
      >
        {text.configureShort}
      </button>
      <div id={ids.fields} class="wizard-agent-fields" hidden={!open()}>
        <div class="single-agent-field">
          <label for={ids.client}>{text.client}</label>
          <Dropdown
            id={ids.client}
            label={text.client}
            value={pick().client}
            options={clients.map((client) => ({
              value: client,
              label: strings.accounts.clients[client],
              icon: () => <ClientMark client={client} />,
            }))}
            onChange={(client) =>
              changeAgent(props.member.key, { client, account: "" })
            }
          />
        </div>
        <div class="single-agent-field">
          <label for={ids.account}>{text.account}</label>
          <Dropdown
            id={ids.account}
            label={text.account}
            value={pick().account}
            options={[
              { value: "", label: text.launchOrder },
              ...own().map((account) => ({
                value: account.id,
                label: account.label,
                hint: accountHint(account),
              })),
            ]}
            onChange={(account) => changeAgent(props.member.key, { account })}
          />
          <Show when={own().length === 0}>
            <p class="role-hint">{text.noAccounts}</p>
          </Show>
        </div>
        <div class="single-agent-field">
          <label for={ids.model}>{text.model}</label>
          <input
            id={ids.model}
            class="role-input"
            maxlength={200}
            autocomplete="off"
            spellcheck={false}
            placeholder={text.modelDefault}
            value={pick().model}
            onInput={(event) =>
              changeAgent(props.member.key, {
                model: event.currentTarget.value,
              })
            }
          />
        </div>
      </div>
    </li>
  );
}

/** The agents step on the real core: the mode, then each role that is made. */
export function CoreAgentsStep(props: { accounts: AccountActions | null }) {
  const modeName = createUniqueId();
  const modeLabel = createUniqueId();
  const accounts = () => props.accounts?.list() ?? [];
  // The rows follow the mode alone: rebuilt on every change of the draft,
  // they would lose the field being typed in and their open settings.
  const mode = createMemo(() => draft().mode);
  const team = createMemo(() => members(mode()));
  return (
    <div class="wizard-team-step">
      <p id={modeLabel} class="visually-hidden">
        {text.mode}
      </p>
      <div
        class="choices wizard-modes"
        role="radiogroup"
        aria-labelledby={modeLabel}
      >
        <For each={["team", "single"] as const}>
          {(mode) => (
            <label class="choice">
              <input
                type="radio"
                name={modeName}
                value={mode}
                checked={draft().mode === mode}
                onChange={() => changeDraft({ mode })}
              />
              <span class="choice-text">
                <span class="choice-label">
                  {mode === "team" ? text.team : text.single}
                </span>
                <span class="choice-detail">
                  {mode === "team" ? text.teamHint : text.singleHint}
                </span>
              </span>
            </label>
          )}
        </For>
      </div>
      <ul class="wizard-team-list" aria-label={strings.wizard.agents.team}>
        <For each={team()}>
          {(member) => <AgentRow member={member} accounts={accounts()} />}
        </For>
      </ul>
      <Show when={draft().mode === "team"}>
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

function PlanCard(props: {
  planned: Planned;
  accounts: readonly Common_Account[];
  id: string;
}) {
  return (
    <section class="role-plan wizard-writes" aria-labelledby={props.id}>
      <h4 id={props.id} tabindex="-1">
        {text.writes}
      </h4>
      <ol class="role-steps">
        <For each={props.planned.plan.writes}>
          {(write) => (
            <li data-state={write.state}>
              <span>
                {writeLine(write, props.planned.plan, props.accounts)}
              </span>
              <Show when={write.state === "done"}>
                <span class="muted">{text.done}</span>
              </Show>
            </li>
          )}
        </For>
      </ol>
    </section>
  );
}

function Problems(props: {
  plan: Common_ProjectCreatePlan;
  firstId: string;
  onAction: (action: ProblemAction) => void;
}) {
  const title = createUniqueId();
  const label = (action: ProblemAction) => {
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
            <li>
              <p id={index() === 0 ? props.firstId : undefined}>
                {problemText(problem)}
              </p>
              <Show when={problemActions(problem).length > 0}>
                <div class="wizard-problem-actions">
                  <For each={problemActions(problem)}>
                    {(action) => (
                      <button
                        type="button"
                        class="ov-button"
                        onClick={() => props.onAction(action)}
                      >
                        {label(action)}
                      </button>
                    )}
                  </For>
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
  planned: Planned | null;
  mode: AgentMode;
  id: string;
}) {
  const steps = () =>
    props.creation?.steps ??
    (props.planned ? plannedSteps(props.planned.plan) : []);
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
                {stepName(step.step, props.mode)}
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
                          {`${roleTitle(item.key)}: ${text.itemState[item.state]}`}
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
  accounts: AccountActions | null;
  register: (path: string) => Promise<Project>;
  questionId: string;
  onStep: (step: WizardStep) => void;
  onBack: () => void;
  onOpenProject: (projectId: string, tab: "agents" | "overview") => void;
  onDone: (projectId: string, tab: "agents" | "overview") => void;
  onClose: () => void;
}) {
  const ids = {
    plan: createUniqueId(),
    progress: createUniqueId(),
    problem: createUniqueId(),
    blocked: createUniqueId(),
    account: createUniqueId(),
  };
  const [review, setReview] = createSignal<Review>({ kind: "new" });
  const [planned, setPlanned] = createSignal<Planned | null>(null);
  const [planning, setPlanning] = createSignal(false);
  const [planError, setPlanError] = createSignal<unknown>(null);
  const [changed, setChanged] = createSignal(false);
  const [sending, setSending] = createSignal(false);
  const [sendError, setSendError] = createSignal<unknown>(null);
  const [record, setRecord] = createSignal<Common_ProjectCreation | null>(null);
  const accounts = () => props.accounts?.list() ?? [];
  const bound = () => draft().creation;
  const current = createMemo(() => {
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

  let asked = 0;
  /** Where focus goes once the plan under review has arrived. */
  let focusAfterPlan: string | null = null;
  async function loadPlan(request: Args<"project.plan">) {
    const turn = ++asked;
    setPlanning(true);
    setPlanError(null);
    try {
      const result = await props.creation.plan(request);
      if (turn !== asked) return;
      setPlanned(result);
      if (focusAfterPlan) focus(focusAfterPlan);
      focusAfterPlan = null;
    } catch (error) {
      if (turn === asked) {
        setPlanned(null);
        setPlanError(error);
      }
    } finally {
      if (turn === asked) setPlanning(false);
    }
  }

  // The plan follows the answers, or the continue under review.
  createEffect(
    () => {
      const shown = review();
      if (shown.kind === "new")
        return bound() ? null : JSON.stringify({ args: draftArgs(draft()) });
      return JSON.stringify(
        shown.kind === "choose" && shown.accountId
          ? {
              continue: shown.creationId,
              choose: { key: shown.key, account_id: shown.accountId },
            }
          : { continue: shown.creationId },
      );
    },
    (request) => {
      if (request) void loadPlan(JSON.parse(request) as Args<"project.plan">);
    },
  );

  let finished = false;
  function finish(creation: Common_ProjectCreation | null) {
    if (finished || creation?.state !== "done" || !creation.project_id) return;
    finished = true;
    clearDraft();
    props.onDone(creation.project_id, tab(creation.agent_mode));
  }
  createEffect(current, (creation) => finish(creation));

  function focus(id: string) {
    onSettled(() => document.getElementById(id)?.focus());
  }

  function refused(error: unknown, shown: Review) {
    if (!(error instanceof CoreError)) {
      setSendError(error);
      return;
    }
    const { admitted, details } = error.payload;
    // The core runs it already, or it failed after admission: the record shows it.
    if (admitted || error.code === "op_in_progress") return;
    if (shown.kind === "new") changeDraft({ creation: null, planHash: null });
    if (isPlan(details.plan) && typeof details.plan_hash === "string") {
      setPlanned({ plan: details.plan, plan_hash: details.plan_hash });
      setReview(shown);
      focus(ids.plan);
    }
    if (error.code === "plan_changed") setChanged(true);
    else setSendError(error);
  }

  async function approve() {
    const shown = review();
    const approved = planned();
    if (!approved || approved.plan.problems.length > 0 || sending()) return;
    const opId = newOpId();
    setChanged(false);
    setSendError(null);
    setSending(true);
    if (shown.kind === "new")
      changeDraft({ creation: opId, planHash: approved.plan_hash });
    setReview({ kind: "new" });
    focus(ids.progress);
    try {
      const result =
        shown.kind === "new"
          ? await props.creation.create(
              { args: draftArgs(draft()), plan_hash: approved.plan_hash },
              opId,
            )
          : shown.kind === "continue"
            ? await props.creation.create(
                { continue: shown.creationId, plan_hash: approved.plan_hash },
                opId,
              )
            : await props.creation.chooseAccount(
                {
                  creation_id: shown.creationId,
                  key: shown.key,
                  account_id: shown.accountId ?? "",
                  plan_hash: approved.plan_hash,
                },
                opId,
              );
      setRecord(result.creation);
      finish(result.creation);
    } catch (error) {
      refused(error, shown);
    } finally {
      setSending(false);
    }
  }

  // After a reload the wizard sends its «Да» again with the same `op_id`:
  // the core answers with the stored outcome (core-ipc 2.8).
  {
    const saved = draft();
    if (saved.creation && saved.planHash) {
      const opId = saved.creation;
      const planHash = saved.planHash;
      setSending(true);
      props.creation
        .create({ args: draftArgs(saved), plan_hash: planHash }, opId)
        .then((result) => {
          setRecord(result.creation);
          finish(result.creation);
        })
        .catch((error: unknown) => refused(error, { kind: "new" }))
        .finally(() => setSending(false));
    }
  }

  async function cancel() {
    const id = bound();
    if (!id || sending()) return;
    setSending(true);
    setSendError(null);
    try {
      setRecord(await props.creation.cancel(id));
    } catch (error) {
      setSendError(error);
    } finally {
      setSending(false);
    }
  }

  async function dismiss() {
    const id = bound();
    if (id) {
      try {
        await props.creation.dismiss(id);
      } catch (error) {
        setSendError(error);
        return;
      }
    }
    clearDraft();
    props.onClose();
  }

  /** Leaves a creation that stopped at its folder for a new answer. */
  async function abandon(change: () => void) {
    const id = bound();
    if (id) {
      try {
        await props.creation.cancel(id);
        await props.creation.dismiss(id);
      } catch (error) {
        setSendError(error);
        return;
      }
    }
    changeDraft({ creation: null, planHash: null });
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
    else if (action.kind === "open_as_folder") {
      changeDraft({ code: "existing", source: action.path });
      props.onStep("code");
    } else void openProject(action);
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
        focusAfterPlan = ids.plan;
        setReview({ kind: "continue", creationId: creation.id });
        break;
      case "choose_account":
        setPlanned(null);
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
              <Show when={changed()}>
                <p class="role-note" role="alert">
                  {text.changed}
                </p>
              </Show>
              <PlanCard planned={shown()} accounts={accounts()} id={ids.plan} />
              <Show when={shown().plan.problems.length > 0}>
                <Problems
                  plan={shown().plan}
                  firstId={ids.problem}
                  onAction={onProblem}
                />
              </Show>
            </>
          )}
        </Show>
      </Show>

      <Show when={bound() && !reviewing()}>
        <Progress
          creation={current()}
          planned={planned()}
          mode={mode()}
          id={ids.progress}
        />
        <Show when={current()?.state === "failed" ? current() : null}>
          {(creation) => (
            <div class="wizard-failure" role="alert">
              <p class="wizard-failure-title">{failedLine(creation())}</p>
              <Show when={creation().failure}>
                {(failure) => (
                  <>
                    <p>{failureText(failure().error)}</p>
                    <Show when={failure().next.includes("sign_in")}>
                      <p class="muted">{text.signIn}</p>
                    </Show>
                    <Show when={failure().next.includes("install_client")}>
                      <p class="muted">{text.install}</p>
                    </Show>
                    <div class="wizard-problem-actions">
                      <For
                        each={failure().next.filter(
                          (next) => text.next[next] !== undefined,
                        )}
                      >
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

      <Show when={sendError()}>
        {(error) => <ErrorMessage error={error()} />}
      </Show>

      <div class="wizard-actions">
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
              focus(ids.progress);
            }}
          >
            {strings.wizard.back}
          </button>
        </Show>
        <Show
          when={
            bound() &&
            !reviewing() &&
            (current()?.state === "running" || current()?.state === "failed")
          }
        >
          <button
            type="button"
            disabled={sending()}
            onClick={() => void cancel()}
          >
            {text.cancel}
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
          <p id={ids.blocked} class="visually-hidden">
            {text.blocked}
          </p>
          <button
            type="button"
            class="team-confirm"
            disabled={!approvable()}
            aria-describedby={
              planned()?.plan.problems.length
                ? `${ids.problem} ${ids.blocked}`
                : undefined
            }
            onClick={() => void approve()}
          >
            {sending() ? text.sending : approveLabel()}
          </button>
        </Show>
      </div>
    </div>
  );
}
