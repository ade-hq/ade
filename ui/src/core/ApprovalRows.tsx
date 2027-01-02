// «Ждёт вас» for role control (control.md 5.3 and section 10): one row per
// pending approval with who asks, what for and why. The opened row names the
// terms the owner approves, and holds «Разрешить» and «Отклонить»; a card
// about a subscription that can spend past its plan adds «Разрешать в этом
// проекте», which gives the consent of 5.4 and then approves. A consent that
// was saved while its approval then failed stays said above the rows until
// the owner closes it; where the approval's reply was lost with the
// connection, the note says so and reads the approval again once the core is
// back.
import {
  For,
  Show,
  createEffect,
  createMemo,
  createSignal,
  createUniqueId,
  onSettled,
  untrack,
  useContext,
} from "solid-js";
import type { JSX } from "@solidjs/web";
import { ClientName } from "../clients/ClientMark";
import { modelIdAttributes, modelName } from "../clients/model-name";
import { effortLabel } from "../clients/ModelPicker";
import { CoreNotReady } from "../data/core-source";
import {
  ProjectsSourceContext,
  type ControlActions,
  type ControlState,
} from "../data/projects-source";
import { en } from "../i18n/en";
import { CoreError } from "../ipc/client";
import type {
  Common_ControlApproval,
  Common_ControlApprovalLetter,
} from "../ipc/wire.generated";
import { ListPreview } from "../overview/parts";
import { createStrictness } from "../overview/StrictnessCard";
import { ChevronDown, ShieldIcon } from "../shell/icons";
import { useNotice } from "../shell/notice";
import { requireFreshEnter } from "../shell/press";
import { shownRoleTitle } from "../team/role-titles";
import { strings } from "../strings";
import { KeyText } from "../team/parts";
import { NoticeMark } from "../waiting/NoticeMark";
import {
  approvalTags,
  approvalWhat,
  standingRolePromotion,
  approvalWho,
  approvalWhy,
  changedAccount,
  decisionText,
  minutesSince,
  overageConsent,
  proposalWithdrawn,
  taskStepClosed,
  taskStepUnavailable,
  proposedStep,
  reapNames,
} from "./approvals";
import { ErrorMessage, createAnswerView } from "./parts";
import "./control.css";

const text = strings.control.waiting;
const paidWork = strings.control.consents.paidWork;

/** Role control as the page's source offers it; null where it is not known. */
export function useControl(): () => ControlState | null {
  const source = useContext(ProjectsSourceContext);
  return () => source.control?.() ?? null;
}

/** The owner's control actions where the core offers role control. */
export function useControlActions(): () => ControlActions | null {
  const control = useControl();
  return () => {
    const state = control();
    return state?.offered ? state.actions : null;
  };
}

/** What became of the request: refused, or not known while its reply is lost. */
type KeptOutcome = keyof typeof text.keptOutcome;

/** A consent saved while the approval after it failed (control.md 5.4). */
interface KeptConsent {
  id: string;
  projectId: string;
  account: string;
  approvalId: string;
  outcome: KeptOutcome;
}

/**
 * The answer to a role whose command had ended: what becomes of the letter
 * that the core wrote to it (control.md 5.2).
 */
export interface KeptAnswer {
  id: string;
  projectId: string;
  letter: Common_ControlApprovalLetter;
  who: string;
  /** The role that asked, whose tab the note can open; null for another caller. */
  roleId: string | null;
  what: string;
}

type KeptNote = KeptConsent | KeptAnswer;

const isAnswer = (note: KeptNote): note is KeptAnswer => "letter" in note;

// Outlives the row and its card: a lost connection or an expiry can take the
// approval away, while the consent stays in force, and a decided row leaves
// while the person may still have to write to the agent.
const [kept, setKept] = createSignal<readonly KeptNote[]>([]);
let keptSerial = 0;

function keepAnswer(
  approval: Common_ControlApproval,
  letter: Common_ControlApprovalLetter,
  what: string,
) {
  keptSerial += 1;
  const note = {
    id: String(keptSerial),
    projectId: approval.project_id ?? "",
    letter,
    who: approvalWho(approval),
    roleId:
      approval.requester.kind === "role" ? approval.requester.role_id : null,
    what,
  };
  setKept((notes) => [...notes, note]);
}

function keepConsent(note: Omit<KeptConsent, "id">) {
  keptSerial += 1;
  setKept((notes) => [
    ...notes.filter(
      (item) =>
        isAnswer(item) ||
        item.projectId !== note.projectId ||
        item.account !== note.account,
    ),
    { ...note, id: String(keptSerial) },
  ]);
}

/**
 * A reply that came from the core, or a request that never left, is a known
 * failure. Any other, such as a connection that dropped while the request
 * was out, may have come after the core decided (control.md 6.2).
 */
function knownFailure(cause: unknown) {
  return cause instanceof CoreError || cause instanceof CoreNotReady;
}

function outcomeOf(approval: Common_ControlApproval | undefined): KeptOutcome {
  if (!approval) return "forgotten";
  if (approval.state === "approved" || approval.state === "used")
    return "allowed";
  return approval.state === "pending" ? "waiting" : "refused";
}

/**
 * Reads again each approval whose reply was lost; one still out of reach
 * waits for the next connection.
 */
function recheck(actions: ControlActions) {
  for (const note of kept()) {
    if (isAnswer(note) || note.outcome !== "unknown") continue;
    actions.readApproval(note.approvalId, note.projectId).then(
      (approval) =>
        setKept((notes) =>
          notes.map((item) =>
            item.id === note.id && !isAnswer(item)
              ? { ...item, outcome: outcomeOf(approval) }
              : item,
          ),
        ),
      () => undefined,
    );
  }
}

/** The notes of one project, or of all of them. */
export function keptNotes(projectId?: string): readonly KeptNote[] {
  return kept().filter(
    (note) => projectId === undefined || note.projectId === projectId,
  );
}

/**
 * What stays on screen after a row is gone, until «Понятно»: a consent
 * that was saved while its approval failed, with where to take it back (one
 * note per account), and how an agent whose command had ended gets the yes.
 * Where the person has to write to that agent or start it, the note opens its
 * tab, while it has one. With `projectName`, each note names its project.
 */
export function KeptNotes(props: {
  projectId?: string;
  projectName?: (projectId: string) => string;
  onTerminal: (projectId: string, terminalId: string) => void;
}) {
  const source = useContext(ProjectsSourceContext);
  const tabOf = (note: KeptAnswer) =>
    note.letter === "unwoken" || note.letter === "stopped"
      ? source.core
          ?.terminals(note.projectId)
          .find((tab) => tab.agent?.role_id === note.roleId)
      : undefined;
  // Control is offered only on a live connection, so this runs once the core
  // is back after a drop.
  const control = useControlActions();
  createEffect(
    () => control(),
    (actions) => {
      if (actions) recheck(actions);
    },
  );
  // A request read as still waiting follows its row once the owner answers.
  const outcome = (note: KeptConsent): KeptOutcome => {
    if (note.outcome !== "waiting") return note.outcome;
    const approval = control()
      ?.approvals()
      .find((item) => item.id === note.approvalId);
    return approval ? outcomeOf(approval) : note.outcome;
  };
  const close = (note: KeptNote, element: HTMLElement) => {
    const heading = element
      .closest("section")
      ?.querySelector<HTMLElement>("h1, h2, h3");
    setKept((notes) => notes.filter((item) => item.id !== note.id));
    onSettled(() => {
      if (!heading?.isConnected) return;
      if (!heading.hasAttribute("tabindex")) heading.tabIndex = -1;
      heading.focus();
    });
  };
  return (
    <For each={keptNotes(props.projectId)} keyed={(note) => note.id}>
      {(note) => {
        const answer = () => {
          const value = note();
          return isAnswer(value) ? value : null;
        };
        const consent = () => {
          const value = note();
          return isAnswer(value) ? null : value;
        };
        const inProject = (line: string) =>
          props.projectName
            ? `${props.projectName(note().projectId)} · ${line}`
            : line;
        return (
          <div
            class="approval-kept"
            data-kept={note().projectId}
            data-letter={answer()?.letter}
            data-outcome={consent() ? outcome(consent()!) : undefined}
          >
            <Show
              when={answer()}
              fallback={
                <Show when={consent()}>
                  {(kept) => (
                    <p role="status">
                      {props.projectName
                        ? text.consentKeptIn(
                            kept().account,
                            props.projectName(kept().projectId),
                            text.keptOutcome[outcome(kept())],
                          )
                        : text.consentKept(
                            kept().account,
                            text.keptOutcome[outcome(kept())],
                          )}
                    </p>
                  )}
                </Show>
              }
            >
              {(given) => (
                <p>
                  {text.letter[given().letter]}
                  <span class="approval-kept-about">
                    <KeyText
                      text={inProject(`${given().who}: ${given().what}`)}
                    />
                  </span>
                </p>
              )}
            </Show>
            <span class="approval-kept-actions">
              <Show when={answer() ? tabOf(answer()!) : undefined}>
                {(tab) => (
                  <button
                    type="button"
                    class="ov-button quiet"
                    onClick={() => props.onTerminal(note().projectId, tab().id)}
                  >
                    {strings.overview.waiting.openTerminal}
                  </button>
                )}
              </Show>
              <button
                type="button"
                class="ov-button quiet"
                onClick={(event) => close(note(), event.currentTarget)}
              >
                {text.keptDismiss}
              </button>
            </span>
          </div>
        );
      }}
    </For>
  );
}

function Fact(props: { label: string; children: JSX.Element }) {
  return (
    <div>
      <dt>{props.label}</dt>
      <dd>{props.children}</dd>
    </div>
  );
}

/** The terms and what explains them (control.md 5.3), as far as they apply. */
function ApprovalFacts(props: {
  approval: Common_ControlApproval;
  actions: ControlActions;
}) {
  const facts = text.facts;
  const subject = () => props.approval.subject;
  const terms = () => subject().terms;
  // Where nobody knows who pays, the card does not say what the account is stored as.
  const payment = () =>
    props.approval.reasons.includes("payer_unknown")
      ? undefined
      : terms().account_kind;
  const subscriptionOverage = () =>
    payment() === "subscription" ? terms().overage : undefined;
  const program = () => {
    const client = terms().client;
    return client && strings.accounts.clients[client];
  };
  const account = () => {
    const id = terms().account_id;
    return subject().account_label ?? (id && props.actions.account(id)?.label);
  };
  const now = () => {
    const id = terms().account_id;
    return changedAccount(
      props.approval,
      id ? props.actions.account(id) : undefined,
    );
  };
  const ignored = () => {
    const found = subject().ignored;
    if (!found) return null;
    const groups = found.groups
      .map((group) => `${group.path} (${strings.number(group.files)})`)
      .join(", ");
    return text.ignored(
      found.count,
      found.truncated ? `${groups} ${text.ignoredMore}` : groups,
    );
  };
  return (
    <dl class="approval-facts">
      {/* The row of a proposed step names these three itself. */}
      <Show when={!proposedStep(props.approval)}>
        <Fact label={facts.why}>{approvalWhy(props.approval)}</Fact>
        <Fact label={facts.requester}>
          <KeyText text={approvalWho(props.approval)} />
        </Fact>
      </Show>
      <Show when={terms().set}>
        {(set) => <Fact label={facts.set}>{en.control.sets[set()]}</Fact>}
      </Show>
      <Show when={terms().sandbox}>
        {(mode) => (
          <Fact label={strings.worktreeSandbox.label}>
            {strings.worktreeSandbox[mode()]}
          </Fact>
        )}
      </Show>
      <Show when={terms().client}>
        {(client) => (
          <Fact label={facts.client}>
            <ClientName client={client()}>
              {strings.accounts.clients[client()]}
            </ClientName>
          </Fact>
        )}
      </Show>
      <Show when={terms().managed}>
        <Fact label={strings.terminal.dialogue.composer.enable}>
          {strings.worktreeSandbox.worktree}
        </Fact>
      </Show>
      <Show when={terms().account_id}>
        <Fact label={facts.account}>
          <span translate="no">{account() || text.unknownAccount}</span>
        </Fact>
      </Show>
      <Show when={payment()}>
        {(kind) => (
          <Fact label={facts.kind}>
            {strings.accounts.kind[kind()]}
            <Show when={now()?.kind !== kind() && now()}>
              {(current) => (
                <span class="approval-now">
                  {" · "}
                  {text.now(strings.accounts.kind[current().kind])}
                </span>
              )}
            </Show>
          </Fact>
        )}
      </Show>
      <Show when={subscriptionOverage()}>
        {(overage) => (
          <Fact label={paidWork.title}>
            {paidWork[overage()]}
            <Show
              when={
                now()?.kind === "subscription" &&
                now()?.overage !== overage() &&
                now()
              }
            >
              {(current) => (
                <span class="approval-now">
                  {" · "}
                  {text.now(paidWork[current().overage])}
                </span>
              )}
            </Show>
          </Fact>
        )}
      </Show>
      <Show when={terms().local}>
        {(choice) => (
          <Fact label={strings.terminal.single.local.source}>
            <span translate="no">
              {choice().address} · {choice().model}
            </span>
          </Fact>
        )}
      </Show>
      <Show when={!terms().local && "model" in terms()}>
        <Fact label={facts.model}>
          <span translate="no" {...modelIdAttributes(terms().model)}>
            {(() => {
              const model = terms().model;
              return model ? modelName(model) : text.byClient(program());
            })()}
          </span>
        </Fact>
      </Show>
      <Show when={"effort" in terms()}>
        <Fact label={facts.effort}>
          {(() => {
            const effort = terms().effort;
            return effort ? effortLabel(effort) : text.byClient(program());
          })()}
        </Fact>
      </Show>
      <Show when={subject().worktree_path}>
        {(path) => (
          <Fact label={facts.folder}>
            <span class="path" translate="no">
              {path()}
            </span>
          </Fact>
        )}
      </Show>
      <Show when={!proposedStep(props.approval) && subject().branch}>
        {(branch) => (
          <Fact label={facts.branch}>
            <span class="path" translate="no">
              {branch()}
            </span>
          </Fact>
        )}
      </Show>
      <Show when={proposedStep(props.approval)}>
        {(proposed) => (
          <>
            <Show when={proposed().task}>
              {(task) => (
                <>
                  <Fact label={facts.task}>
                    <KeyText text={task().key} />
                  </Fact>
                  <Fact label={facts.branch}>
                    <span class="path" translate="no">
                      {proposed().branch}
                    </span>
                  </Fact>
                </>
              )}
            </Show>
            <Fact label={facts.strictnessNow}>{proposed().now}</Fact>
            <Fact label={facts.strictnessNext}>{proposed().next}</Fact>
            <Show when={proposed().task}>
              {(task) => (
                <Fact label={facts.strictnessChecks}>{task().checks}</Fact>
              )}
            </Show>
          </>
        )}
      </Show>
      <Show when={props.approval.subject.same_maker}>
        {(asked) => (
          <>
            <Fact label={facts.task}>
              <KeyText text={`${asked().key} · ${asked().title}`} />
            </Fact>
            <Fact label={facts.reviewerMaker}>
              {asked()
                .vendors.map((vendor) => strings.team.task.maker[vendor])
                .join(", ")}
            </Fact>
          </>
        )}
      </Show>
      <Show when={ignored()}>
        {(said) => <Fact label={facts.ignored}>{said()}</Fact>}
      </Show>
      <Show when={terms().session_name}>
        {(name) => (
          <Fact label={facts.session}>
            <span translate="no">
              <KeyText text={name()} />
            </span>
          </Fact>
        )}
      </Show>
      <Show when={subject().session_expires_at}>
        {(at) => (
          <Fact label={facts.sessionEnds}>
            {strings.control.sessions.ends(at())}
          </Fact>
        )}
      </Show>
      <Show when={subject().replaces}>
        {(replaces) => (
          <Fact label={facts.replaces}>
            {text.replaces(
              strings.control.sessions.ends(replaces().created_at),
              replaces().open_tasks,
            )}
          </Fact>
        )}
      </Show>
    </dl>
  );
}

/** The first lines of a brief or a message; the rest one press away. */
function ApprovalText(props: {
  title: string;
  text: string;
  truncated: boolean;
}) {
  const id = createUniqueId();
  const [whole, setWhole] = createSignal(false);
  const long = () =>
    props.text.split("\n").length > 4 || props.text.length > 320;
  return (
    <div class="approval-text">
      <p class="approval-text-title">{props.title}</p>
      <div class="approval-text-box">
        <p
          id={id}
          class="approval-text-body"
          data-clamped={long() && !whole() ? "" : undefined}
        >
          <KeyText text={props.text} />
        </p>
      </div>
      <Show when={props.truncated && (whole() || !long())}>
        <p class="muted approval-text-note">{text.truncated}</p>
      </Show>
      <Show when={long()}>
        <button
          type="button"
          class="ov-button quiet approval-text-toggle"
          aria-controls={id}
          aria-expanded={whole() ? "true" : "false"}
          onClick={() => setWhole((value) => !value)}
        >
          {whole() ? text.textLess : text.textMore}
        </button>
      </Show>
    </div>
  );
}

/** Which rows are open, where the page keeps that: a notice opens one there. */
interface Panels {
  isOpen(id: string): boolean;
  isMarked(id: string): boolean;
  setOpen(id: string, open: boolean): void;
}

function ApprovalRow(props: {
  approval: Common_ControlApproval;
  actions: ControlActions;
  /**
   * Asked as a decision starts, while the row and its block are on the page;
   * what it returns moves focus on once the row has left the list.
   */
  handOff: () => () => void;
  /** Named on the row where the list holds several projects. */
  project?: string;
  /** The row's id for the page that keeps the focus in its lists. */
  waiting?: string;
  panels?: Panels;
}) {
  const notice = useNotice();
  const panelId = createUniqueId();
  const hintId = createUniqueId();
  // A proposed step stands open at once (ADE-694): its warning is read, and
  // one press answers it.
  const [own, setOwn] = createSignal(
    untrack(() => proposedStep(props.approval) !== null),
  );
  const open = () =>
    own() || (props.panels?.isOpen(props.approval.id) ?? false);
  const marked = () => props.panels?.isMarked(props.approval.id) ?? false;
  const toggle = () => {
    const next = !open();
    if (props.panels) {
      props.panels.setOpen(props.approval.id, next);
      if (!next) setOwn(false);
    } else setOwn(next);
  };
  const [busy, setBusy] = createSignal(false);
  // A step proposed for a task may ask for a second maker (strictness.md 4).
  // The page's own reading of the steps says whether the project has one, and
  // it is read again as the project's accounts change. Until it answers, yes
  // is open and the core decides at the press.
  const ofTask = () =>
    props.approval.project_id !== null &&
    props.approval.subject.terms.strictness?.task !== undefined;
  const steps = createStrictness(() => props.approval.project_id ?? "", ofTask);
  // The core refused a yes for this reason before any reading said so.
  const [refused, setRefused] = createSignal(false);
  const closed = () =>
    taskStepClosed(props.approval, steps.shown()) ??
    (refused() && !steps.shown() ? `${strings.core.oneMaker.refused}.` : null);
  const closedId = createUniqueId();
  // The core's error, or a line of this card's own.
  const [error, setError] = createSignal<{ cause: unknown } | string | null>(
    null,
  );
  // The core's refusal of a yes says what the line of the closed yes says.
  const refusedNow = () => {
    const shown = error();
    return (
      shown !== null &&
      typeof shown === "object" &&
      taskStepUnavailable(props.approval, shown.cause)
    );
  };
  // The second maker is back, so the refusal is no longer true.
  createEffect(closed, (why) => {
    if (why === null && untrack(refusedNow)) setError(null);
  });
  const source = useContext(ProjectsSourceContext);
  const roleTitle = (key: string) => {
    const role = source.core
      ?.liveRoles?.(props.approval.project_id ?? "")
      ?.find((role) => role.key === key);
    return role ? shownRoleTitle(role) : key;
  };
  const what = () => approvalWhat(props.approval, roleTitle);
  const promotion = () => standingRolePromotion(props.approval);
  // control.md 5.2: the window has heard that the account's billing or its
  // spending past the plan changed since the request.
  const changed = () => {
    const id = props.approval.subject.terms.account_id;
    return changedAccount(
      props.approval,
      id ? props.actions.account(id) : undefined,
    );
  };
  // 5.4: the consent is given only for the terms this card shows.
  const consent = () => (changed() ? null : overageConsent(props.approval));
  const accountLabel = () => {
    const id = props.approval.subject.terms.account_id;
    return (
      props.approval.subject.account_label ??
      (id ? props.actions.account(id)?.label : undefined) ??
      text.unknownAccount
    );
  };

  const answer = createAnswerView(error, busy);
  // With a null line a note stays instead, and its sentence is announced.
  async function settle(work: () => Promise<string | null>) {
    setBusy(true);
    setError(null);
    const moveOn = props.handOff();
    try {
      const said = await work();
      if (said !== null) notice.say(said);
      moveOn();
    } catch (cause) {
      setError({ cause });
    } finally {
      setBusy(false);
    }
  }

  const decide = (decision: "approve" | "deny") =>
    settle(async () => {
      const asked = props.approval;
      let letter: Common_ControlApprovalLetter | undefined;
      try {
        ({ letter } = await props.actions.decide(asked.id, decision));
      } catch (cause) {
        const withdrawn = proposalWithdrawn(props.approval, cause);
        // The row leaves with the request, so its card cannot say this.
        if (withdrawn) return withdrawn;
        // The reason stands on the card, and a yes would be refused again
        // until the project's accounts change.
        if (taskStepUnavailable(asked, cause)) {
          setRefused(true);
          void steps.read();
        }
        throw cause;
      }
      if (letter) {
        keepAnswer(asked, letter, what());
        notice.announce(text.letter[letter]);
        return null;
      }
      return decision === "approve"
        ? text.approved(what())
        : text.denied(what());
    });

  // control.md 5.4 and 6.2: the consent first, then the approval. A consent
  // that fails approves nothing. One that is saved stays said, with where to
  // take it back, when the approval after it fails or its reply is lost.
  async function allowInProject(given: {
    projectId: string;
    accountId: string;
  }) {
    if (changed()) return;
    setBusy(true);
    setError(null);
    const moveOn = props.handOff();
    try {
      await props.actions.setConsent(given.projectId, given.accountId, true);
    } catch {
      setError(text.consentFailed);
      setBusy(false);
      return;
    }
    const account = accountLabel();
    const asked = props.approval;
    try {
      const { letter } = await props.actions.decide(asked.id, "approve");
      if (letter) {
        keepAnswer(asked, letter, what());
        notice.announce(text.letter[letter]);
      }
    } catch (cause) {
      const known = knownFailure(cause);
      keepConsent({
        projectId: given.projectId,
        account,
        approvalId: props.approval.id,
        outcome: known ? "refused" : "unknown",
      });
      if (known) {
        notice.say(text.keptSaid(account));
        setError({ cause });
      } else {
        notice.say(text.keptUnsure(account));
        recheck(props.actions);
      }
      setBusy(false);
      return;
    }
    notice.say(text.allowed(what(), account));
    moveOn();
    setBusy(false);
  }

  return (
    <li
      class="approval"
      data-approval={props.approval.id}
      data-waiting={props.waiting}
      data-open={open() ? "" : undefined}
      data-from-notice={marked() ? "" : undefined}
    >
      <button
        type="button"
        class="ov-row approval-row"
        aria-expanded={open() ? "true" : "false"}
        aria-controls={panelId}
        onClick={toggle}
      >
        <ShieldIcon />
        <span class="approval-summary">
          <span class="approval-head">
            <span class="approval-who" title={approvalWho(props.approval)}>
              <KeyText text={approvalWho(props.approval)} />
            </span>
            <span class="approval-tags">
              <For each={approvalTags(props.approval)}>
                {(tag) => <span class="approval-tag">{tag}</span>}
              </For>
              <Show when={marked()}>
                <NoticeMark />
              </Show>
            </span>
          </span>
          <span class="approval-what">
            <KeyText text={what()} />
          </span>
          <Show when={props.project}>
            {(project) => <span class="approval-project">{project()}</span>}
          </Show>
        </span>
        <span class="ov-row-meta">
          {text.asked(minutesSince(props.approval.created_at))}
        </span>
        <span class="chevron" aria-hidden="true">
          <ChevronDown />
        </span>
      </button>
      <div id={panelId} class="approval-panel" hidden={!open()}>
        <ApprovalFacts approval={props.approval} actions={props.actions} />
        <Show when={props.approval.subject.same_maker}>
          {(asked) => (
            <ApprovalText
              title={text.sameMaker.words}
              text={asked().why}
              truncated={false}
            />
          )}
        </Show>
        <Show when={promotion()}>
          {(asked) => <p>{text.promotion.explanation(asked().task)}</p>}
        </Show>
        <Show when={proposedStep(props.approval)?.task}>
          <p>{text.strictness.task.title}</p>
        </Show>
        <Show when={!promotion() && props.approval.subject.text}>
          {(said) => (
            <ApprovalText
              title={
                proposedStep(props.approval)
                  ? text.strictness.words
                  : props.approval.op === "role.reap"
                    ? text.reapList
                    : text.text
              }
              text={
                props.approval.op === "role.reap"
                  ? reapNames(said(), roleTitle).join(", ")
                  : said()
              }
              truncated={props.approval.subject.text_truncated === true}
            />
          )}
        </Show>
        <Show when={proposedStep(props.approval)?.loose}>
          <p class="approval-loose">
            {proposedStep(props.approval)?.task
              ? strings.overview.strictness.loose
              : text.strictness.loose}
          </p>
        </Show>
        <p class="muted approval-expires">
          {text.expires(props.approval.expires_at)}
        </p>
        <Show when={changed()}>
          {(current) => (
            <p class="approval-changed">
              {text.termsChanged(
                accountLabel(),
                current().kind === "api_key"
                  ? text.termsMetered
                  : current().kind === "subscription" ||
                      props.approval.reasons.includes("overage_account")
                    ? paidWork[current().overage]
                    : strings.accounts.overage[current().overage],
              )}
            </p>
          )}
        </Show>
        <Show when={!refusedNow() && closed()}>
          {(why) => (
            <p id={closedId} class="approval-changed">
              {why()}
            </p>
          )}
        </Show>
        <div class="approval-actions">
          {/* control.md 5.2: the core compares the terms again as the start
              arrives and refuses it, so there is nothing to approve. */}
          <Show when={!changed()}>
            <button
              type="button"
              class="primary"
              disabled={busy() || closed() !== null}
              aria-describedby={closed() ? closedId : undefined}
              ref={requireFreshEnter}
              onClick={() => void decide("approve")}
            >
              {text.approve}
            </button>
          </Show>
          <button
            type="button"
            class="quiet"
            disabled={busy()}
            onClick={() => void decide("deny")}
          >
            {text.deny}
          </button>
          {/* After the two answers, so on a narrow card it wraps alone and
              its hint follows it. */}
          <Show when={consent()}>
            {(given) => (
              <button
                type="button"
                disabled={busy()}
                aria-describedby={hintId}
                ref={requireFreshEnter}
                onClick={() => void allowInProject(given())}
              >
                {text.allowInProject}
              </button>
            )}
          </Show>
        </div>
        <Show when={consent()}>
          <p id={hintId} class="muted approval-hint">
            {paidWork.explanation} {text.allowHint(accountLabel())}
          </p>
        </Show>
        <Show when={error()}>
          {(failure) => {
            const shown = failure();
            return typeof shown === "string" ? (
              <div
                class="core-error press-answer"
                role="alert"
                ref={answer.place}
              >
                <p>{shown}</p>
              </div>
            ) : (
              <ErrorMessage
                error={shown.cause}
                place={answer.place}
                texts={decisionText}
              />
            );
          }}
        </Show>
      </div>
    </li>
  );
}

/**
 * The pending approvals as rows; three show at first. After a decision the
 * row leaves the list, and focus goes to the row now in its place, else to
 * the heading of the block the list is in. Where that block leaves with its
 * last row, `afterLast` names the place: it is asked while the block is
 * still on the page and answers once it has gone. With `projectName` the list
 * is one of «Обзор»: each row names its project, and that page moves the focus.
 */
export function ApprovalRows(props: {
  approvals: readonly Common_ControlApproval[];
  actions: ControlActions;
  initial?: number;
  afterLast?: (block: Element | null) => () => HTMLElement | null | undefined;
  projectName?: (projectId: string | null) => string;
  panels?: Panels;
}) {
  let list: HTMLUListElement | undefined;
  let heading: HTMLElement | null | undefined;
  const count = createMemo(() => props.approvals.length);
  // Found once the list is on the page, while it still is.
  onSettled(() => {
    heading = list
      ?.closest("section")
      ?.querySelector<HTMLElement>("h2, h3, h4");
  });
  // Where focus goes is taken as the decision starts: the event that
  // removes the row can come before the reply, and with it the block.
  const handOff = (index: number) => {
    if (props.projectName) return () => undefined;
    const elsewhere = props.afterLast?.(list?.closest("section") ?? null);
    return () =>
      onSettled(() => {
        const rows = list?.isConnected
          ? list.querySelectorAll<HTMLButtonElement>(".approval-row")
          : undefined;
        const next = rows?.[Math.min(index, rows.length - 1)];
        if (next) {
          next.focus();
          return;
        }
        const target = heading?.isConnected ? heading : elsewhere?.();
        if (!target) return;
        if (!target.hasAttribute("tabindex")) target.tabIndex = -1;
        target.focus();
      });
  };
  return (
    <ListPreview count={count()} initial={props.initial ?? 3}>
      {(limit, id) => (
        <ul
          class="ov-rows approval-rows"
          id={id}
          aria-label={text.label}
          ref={(element) => (list = element)}
        >
          <For
            each={props.approvals.slice(0, limit())}
            keyed={(item) => item.id}
          >
            {(item, index) => (
              <ApprovalRow
                approval={item()}
                actions={props.actions}
                handOff={() => handOff(index())}
                project={props.projectName?.(item().project_id)}
                waiting={props.projectName && item().id}
                panels={props.panels}
              />
            )}
          </For>
        </ul>
      )}
    </ListPreview>
  );
}
