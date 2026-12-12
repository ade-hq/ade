// «Ждёт вас» for role control (control.md 5.3 and section 10): one row per
// pending approval with who asks, what for and why. The opened row names the
// terms the owner approves, and holds «Разрешить» and «Отклонить»; a card
// about a subscription that can spend past its plan adds «Разрешать в этом
// проекте», which gives the consent of 5.4 and then approves.
import {
  For,
  Show,
  createMemo,
  createSignal,
  createUniqueId,
  onSettled,
  useContext,
} from "solid-js";
import type { JSX } from "@solidjs/web";
import { ClientName } from "../clients/ClientMark";
import {
  ProjectsSourceContext,
  type ControlActions,
  type ControlState,
} from "../data/projects-source";
import type { Common_ControlApproval } from "../ipc/wire.generated";
import { ListPreview } from "../overview/parts";
import { ChevronDown, ShieldIcon } from "../shell/icons";
import { useNotice } from "../shell/notice";
import { strings } from "../strings";
import { minutesSince, overageConsent } from "./approvals";
import { ErrorMessage } from "./parts";
import "./control.css";

const text = strings.control.waiting;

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

/** Who asks: the role, the named session, or the command line. */
export function approvalWho(approval: Common_ControlApproval): string {
  const { requester } = approval;
  if (requester.kind === "role") return requester.title;
  return requester.session ? text.session(requester.session) : text.cli;
}

/** What for, in the owner's words; an operation without words keeps its name. */
export function approvalWhat(approval: Common_ControlApproval): string {
  const { subject } = approval;
  const role = subject.role_title ?? subject.role_key ?? text.agent;
  return text.what[approval.op]?.(role) ?? approval.op;
}

export function approvalWhy(approval: Common_ControlApproval): string {
  return text.why(approval.reasons.map((reason) => text.reasons[reason]));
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
  const account = () => {
    const id = terms().account_id;
    return subject().account_label ?? (id && props.actions.account(id)?.label);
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
      <Fact label={facts.requester}>{approvalWho(props.approval)}</Fact>
      <Show when={terms().set}>
        {(set) => <Fact label={facts.set}>{strings.control.sets[set()]}</Fact>}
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
      <Show when={terms().account_id}>
        <Fact label={facts.account}>
          <span translate="no">{account() || text.unknownAccount}</span>
        </Fact>
      </Show>
      <Show when={terms().account_kind}>
        {(kind) => (
          <Fact label={facts.kind}>{strings.accounts.kind[kind()]}</Fact>
        )}
      </Show>
      <Show when={terms().overage}>
        {(overage) => (
          <Fact label={facts.overage}>
            {strings.accounts.overage[overage()]}
          </Fact>
        )}
      </Show>
      <Show when={"model" in terms()}>
        <Fact label={facts.model}>
          <span translate="no">{terms().model ?? text.byClient}</span>
        </Fact>
      </Show>
      <Show when={"effort" in terms()}>
        <Fact label={facts.effort}>{terms().effort ?? text.byClient}</Fact>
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
      <Show when={subject().branch}>
        {(branch) => (
          <Fact label={facts.branch}>
            <span class="path" translate="no">
              {branch()}
            </span>
          </Fact>
        )}
      </Show>
      <Show when={ignored()}>
        {(said) => <Fact label={facts.ignored}>{said()}</Fact>}
      </Show>
      <Show when={terms().session_name}>
        {(name) => (
          <Fact label={facts.session}>
            <span translate="no">{name()}</span>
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
function ApprovalText(props: { text: string; truncated: boolean }) {
  const id = createUniqueId();
  const [whole, setWhole] = createSignal(false);
  const long = () =>
    props.text.split("\n").length > 4 || props.text.length > 320;
  return (
    <div class="approval-text">
      <p class="approval-text-title">{text.text}</p>
      <p
        id={id}
        class="approval-text-body"
        data-clamped={long() && !whole() ? "" : undefined}
      >
        {props.text}
      </p>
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

function ApprovalRow(props: {
  approval: Common_ControlApproval;
  actions: ControlActions;
  /** Moves focus on once the row has left the list. */
  onDecided: () => void;
}) {
  const notice = useNotice();
  const panelId = createUniqueId();
  const hintId = createUniqueId();
  const [open, setOpen] = createSignal(false);
  const [busy, setBusy] = createSignal(false);
  // The core's error, or a line of this card's own.
  const [error, setError] = createSignal<{ cause: unknown } | string | null>(
    null,
  );
  const what = () => approvalWhat(props.approval);
  const consent = () => overageConsent(props.approval);
  const accountLabel = () => {
    const id = props.approval.subject.terms.account_id;
    return (
      props.approval.subject.account_label ??
      (id ? props.actions.account(id)?.label : undefined) ??
      text.unknownAccount
    );
  };

  async function settle(work: () => Promise<string>) {
    setBusy(true);
    setError(null);
    try {
      const said = await work();
      notice.say(said);
      props.onDecided();
    } catch (cause) {
      setError({ cause });
    } finally {
      setBusy(false);
    }
  }

  const decide = (decision: "approve" | "deny") =>
    settle(async () => {
      await props.actions.decide(props.approval.id, decision);
      return decision === "approve"
        ? text.approved(what())
        : text.denied(what());
    });

  // control.md 5.4 and 6.2: the consent first, then the approval. A consent
  // that fails approves nothing.
  async function allowInProject(given: {
    projectId: string;
    accountId: string;
  }) {
    setBusy(true);
    setError(null);
    try {
      await props.actions.setConsent(given.projectId, given.accountId, true);
    } catch {
      setError(text.consentFailed);
      setBusy(false);
      return;
    }
    await settle(async () => {
      await props.actions.decide(props.approval.id, "approve");
      return text.allowed(what(), accountLabel());
    });
  }

  return (
    <li
      class="approval"
      data-approval={props.approval.id}
      data-open={open() ? "" : undefined}
    >
      <button
        type="button"
        class="ov-row approval-row"
        aria-expanded={open() ? "true" : "false"}
        aria-controls={panelId}
        onClick={() => setOpen((value) => !value)}
      >
        <ShieldIcon />
        <span class="approval-summary">
          <span class="approval-line">
            <span class="approval-who">{approvalWho(props.approval)}</span>
            <span class="approval-what">{what()}</span>
          </span>
          <span class="approval-why">{approvalWhy(props.approval)}</span>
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
        <Show when={props.approval.subject.text}>
          {(said) => (
            <ApprovalText
              text={said()}
              truncated={props.approval.subject.text_truncated === true}
            />
          )}
        </Show>
        <p class="muted approval-expires">
          {text.expires(props.approval.expires_at)}
        </p>
        <div class="approval-actions">
          <button
            type="button"
            class="primary"
            disabled={busy()}
            onClick={() => void decide("approve")}
          >
            {text.approve}
          </button>
          <Show when={consent()}>
            {(given) => (
              <button
                type="button"
                disabled={busy()}
                aria-describedby={hintId}
                onClick={() => void allowInProject(given())}
              >
                {text.allowInProject}
              </button>
            )}
          </Show>
          <button
            type="button"
            class="quiet"
            disabled={busy()}
            onClick={() => void decide("deny")}
          >
            {text.deny}
          </button>
        </div>
        <Show when={consent()}>
          <p id={hintId} class="muted approval-hint">
            {text.allowHint(accountLabel())}
          </p>
        </Show>
        <Show when={error()}>
          {(failure) => {
            const shown = failure();
            return typeof shown === "string" ? (
              <div class="core-error" role="alert">
                <p>{shown}</p>
              </div>
            ) : (
              <ErrorMessage
                error={shown.cause}
                // control.md 6.2: `conflict` is an approval no longer pending.
                texts={(code) => (code === "conflict" ? text.gone : undefined)}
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
 * row leaves the list, and focus goes to the row now in its place, or to the
 * heading of the block the list is in once none is left.
 */
export function ApprovalRows(props: {
  approvals: readonly Common_ControlApproval[];
  actions: ControlActions;
  initial?: number;
}) {
  let list: HTMLUListElement | undefined;
  let heading: HTMLElement | null | undefined;
  const count = createMemo(() => props.approvals.length);
  // Found once the list is on the page, while it still is.
  onSettled(() => {
    heading = list?.closest("section")?.querySelector<HTMLElement>("h2, h3");
  });
  const focusFrom = (index: number) =>
    onSettled(() => {
      const rows = list?.isConnected
        ? list.querySelectorAll<HTMLButtonElement>(".approval-row")
        : undefined;
      const next = rows?.[Math.min(index, rows.length - 1)];
      if (next) {
        next.focus();
        return;
      }
      if (!heading) return;
      heading.tabIndex = -1;
      heading.focus();
    });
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
                onDecided={() => focusFrom(index())}
              />
            )}
          </For>
        </ul>
      )}
    </ListPreview>
  );
}
