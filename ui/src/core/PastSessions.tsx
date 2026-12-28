import {
  For,
  Show,
  createEffect,
  createMemo,
  createSignal,
  createUniqueId,
  onSettled,
  untrack,
  type Signal,
} from "solid-js";
import type { JSX } from "@solidjs/web";
import type { Result } from "../ipc/wire";
import type {
  Common_AccountClient,
  Terminals_PastSession,
} from "../ipc/wire.generated";
import { createPointerPress, createPress, type Hold } from "../shell/press";
import { strings } from "../strings";
import { agents, type AgentProgram } from "../terminal/agents";
import type { Start } from "../accounts/StartAccounts";
import { accountCostHint, launchChargeTerms } from "./launch-account";
import { LaunchCostLine } from "./LaunchCostLine";
import { plainHome } from "./moves";
import { ErrorMessage, createAnswerView } from "./parts";
import type { ProjectTerminalActions } from "./ProjectTerminals";
import { sessionOf, type SessionChoice } from "./start-draft";

type History = NonNullable<Result<"terminal.list">["past_sessions"]>;
const text = strings.terminal.past;

/** Scope a read to one opening of the form. A late answer for a different
 * client, project or connection must never select a session for this start.
 * One that comes during a press is taken after it: the press starts what the
 * form shows. */
export function createPastSessions(
  controls: ProjectTerminalActions,
  client: () => Common_AccountClient | undefined,
  hold: Hold,
  /** The person asked for a new session, so an answer that comes later selects none. */
  asksFresh?: () => boolean,
  /** The person's own choice: it holds when the list is read again. */
  [own, setOwn]: Signal<
    SessionChoice | undefined
  > = createSignal<SessionChoice>(),
) {
  const [revision, refresh] = createSignal(0);
  const scope = createMemo(() => {
    const selected = client();
    const core = controls.client();
    if (!selected || !core) return;
    return {
      selected,
      core,
      project: controls.projectId(),
      revision: revision(),
    };
  });
  const [answer, setAnswer] = createSignal<{
    request: ReturnType<typeof scope>;
    history?: History;
    failed?: boolean;
  }>();
  const [chosen, choose] = createSignal<Terminals_PastSession>();
  const [fresh, setFresh] = createSignal(false);
  const [carry, setCarry] = createSignal(false);
  createEffect(scope, (request) => {
    if (!request) return;
    const { selected, core, project } = request;
    let current = true;
    const read = async () => {
      const { features } = core.welcome;
      if (
        !features.includes("agents") ||
        !features.includes("accounts") ||
        (selected !== "claude_code" &&
          selected !== "codex" &&
          selected !== "qwen_code")
      )
        return;
      const result = await core.request("terminal.list", {
        project_id: project,
        past_sessions: { client: selected },
      });
      return result.past_sessions;
    };
    void read().then(
      (history) => {
        if (!current) return;
        const before = untrack(own);
        const now = sessionOf(
          history?.sessions ?? [],
          before?.client === selected ? before : undefined,
          asksFresh?.(),
        );
        choose(now.chosen);
        setFresh(now.fresh);
        setCarry(now.carry);
        setAnswer({ request, history });
      },
      () => {
        if (current) setAnswer({ request, failed: true });
      },
    );
    return () => {
      current = false;
    };
  });
  const shown = hold(() => ({
    result: answer()?.request === scope() ? answer() : undefined,
    chosen: chosen(),
    fresh: fresh(),
    carry: carry(),
    own: own(),
  }));
  const result = () => shown().result;
  const history = () => result()?.history;
  const selected = () =>
    history() && !shown().fresh ? shown().chosen : undefined;
  /** The person's choice while the last answer does not have it: nothing starts in its place. */
  const lost = () => {
    const mine = shown().own;
    return result() && mine && !mine.fresh && mine.client === client()
      ? selected()
        ? undefined
        : mine.row
      : undefined;
  };
  const plan = () => {
    const id = history()?.plan_account_id;
    return id !== selected()?.account_id ? id : undefined;
  };
  const target = () => {
    const row = selected();
    return row?.client === "claude_code" && row.can_move_to_plan
      ? (plan() ?? undefined)
      : undefined;
  };
  const account = (id: string | null) =>
    controls
      .accounts()
      ?.list()
      .find((item) => item.id === id);
  const keep = (fresh: boolean, row = chosen(), carry = false) => {
    const of = client();
    if (of) setOwn({ client: of, fresh, row, carry });
  };
  return {
    refresh: () => refresh((value) => value + 1),
    ready: () => Boolean(result()),
    loading: () => Boolean(scope() && !result()),
    failed: () => result()?.failed,
    rows: () => history()?.sessions,
    selected,
    lost,
    available: () => Boolean(history() && shown().chosen),
    setFresh(value: boolean) {
      setFresh(value);
      setCarry(false);
      keep(value);
    },
    select(row: Terminals_PastSession) {
      choose(row);
      setCarry(false);
      keep(false, row);
    },
    label: (id: string | null) => {
      const selected = client();
      return id === null
        ? text.defaultHome(selected && strings.accounts.clients[selected])
        : (account(id)?.label ?? strings.accounts.start.unknownAccount);
    },
    plain: (id: string | null) => {
      const item = account(id);
      return id === null || (item !== undefined && plainHome(item));
    },
    plan,
    target,
    setCarry(value: boolean) {
      setCarry(value);
      keep(false, chosen(), value);
    },
    destination: () => (shown().carry ? target() : undefined),
    resume() {
      const row = selected();
      if (!row) return;
      const { client, session_id, account_id } = row;
      return { client, session_id, account_id };
    },
  };
}

type Picker = ReturnType<typeof createPastSessions>;

function PastSessionList(props: { children: JSX.Element }) {
  const [moreBelow, setMoreBelow] = createSignal(false);
  let list!: HTMLDivElement;
  let rows!: HTMLDivElement;
  const measure = () => {
    // scrollTop can be fractional while scrollHeight and clientHeight are rounded.
    setMoreBelow(list.scrollHeight - list.clientHeight - list.scrollTop > 1);
  };

  onSettled(() => {
    const observer = new ResizeObserver(measure);
    observer.observe(list);
    observer.observe(rows);
    measure();
    return () => observer.disconnect();
  });

  return (
    <div
      ref={(element) => (list = element)}
      class={
        moreBelow()
          ? "past-session-list past-session-list-fade"
          : "past-session-list"
      }
      role="group"
      aria-label={text.recent}
      onScroll={measure}
    >
      <div class="past-session-rows" ref={(element) => (rows = element)}>
        {props.children}
      </div>
    </div>
  );
}

export function PastSessions(props: {
  picker: Picker;
  disabled: boolean;
  inDialog?: boolean;
}) {
  const picker = props.picker;
  const formatter = createMemo(
    () =>
      new Intl.DateTimeFormat(strings.locale, {
        dateStyle: "short",
        timeStyle: "short",
      }),
  );
  return (
    <>
      <Show when={picker.loading() || picker.failed()}>
        <p class="muted" role="status">
          {picker.failed() ? text.failed : text.loading}
        </p>
      </Show>
      <Show when={picker.rows()?.length || picker.lost()}>
        <div class="past-sessions">
          <div class="segmented" role="group" aria-label={text.session}>
            <button
              type="button"
              aria-pressed={
                picker.selected() || picker.lost() ? "true" : "false"
              }
              disabled={props.disabled || !picker.available()}
              onClick={() => picker.setFresh(false)}
            >
              {props.inDialog ? text.previous : text.resume}
            </button>
            <button
              type="button"
              aria-pressed={
                !picker.selected() && !picker.lost() ? "true" : "false"
              }
              disabled={props.disabled}
              onClick={() => picker.setFresh(true)}
            >
              {text.fresh}
            </button>
          </div>
          <Show when={picker.selected() || !picker.available()}>
            <PastSessionList>
              <Show when={picker.lost()}>
                {(row) => (
                  <button type="button" disabled aria-pressed="true">
                    <span class="past-session-title" title={row().title}>
                      {row().title || text.untitled}
                    </span>
                    <span class="past-session-detail">
                      {/* A list that was not read says nothing of it. */}
                      <Show when={!picker.failed()}>
                        <strong>{strings.terminal.role.blocked.missed}</strong>
                      </Show>
                      <span>{picker.label(row().account_id)}</span>
                    </span>
                  </button>
                )}
              </Show>
              <For each={picker.rows()}>
                {(row) => (
                  <button
                    type="button"
                    disabled={props.disabled || row.live}
                    aria-pressed={picker.selected() === row ? "true" : "false"}
                    onClick={() => picker.select(row)}
                  >
                    <span class="past-session-title" title={row.title}>
                      {row.title || text.untitled}
                    </span>
                    <span class="past-session-detail">
                      <Show when={row.live}>
                        <strong>{text.live}</strong>
                      </Show>
                      <span>{picker.label(row.account_id)}</span>
                      <time datetime={row.last_activity}>
                        {formatter().format(new Date(row.last_activity))}
                      </time>
                    </span>
                  </button>
                )}
              </For>
            </PastSessionList>
          </Show>
          <Show when={picker.selected()} keyed>
            {(row) => (
              <>
                <Show when={row.client === "claude_code" && picker.plan()}>
                  {(plan) => (
                    <p>
                      {text.different(
                        picker.label(row.account_id),
                        picker.label(plan()),
                      )}
                    </p>
                  )}
                </Show>
                <Show when={picker.target()}>
                  {(target) => (
                    <div
                      class="past-session-accounts"
                      role="group"
                      aria-label={strings.terminal.single.account}
                    >
                      <button
                        type="button"
                        aria-pressed={!picker.destination() ? "true" : "false"}
                        disabled={props.disabled}
                        onClick={() => picker.setCarry(false)}
                      >
                        {text.stay(picker.label(row.account_id))}
                      </button>
                      <button
                        type="button"
                        aria-pressed={picker.destination() ? "true" : "false"}
                        disabled={props.disabled}
                        onClick={() => picker.setCarry(true)}
                      >
                        {text.copy(picker.label(target()))}
                      </button>
                    </div>
                  )}
                </Show>
                <Show
                  when={
                    row.client !== "claude_code" &&
                    !row.can_move_to_plan &&
                    (picker.plain(row.account_id) || picker.plan())
                  }
                >
                  <p>{text.only(picker.label(row.account_id))}</p>
                </Show>
                <p class="muted">{text.outside}</p>
              </>
            )}
          </Show>
        </div>
      </Show>
    </>
  );
}

/** A chevron launch remains one click when there is no session to offer. */
export function TerminalSessionDialog(props: {
  controls: ProjectTerminalActions;
  program: AgentProgram;
  single: boolean;
  freshLabel: string;
  defaultStart?: Start;
  programBlock?: string;
  operationError: () => JSX.Element;
  close: () => void;
}) {
  const heading = createUniqueId();
  const costId = createUniqueId();
  const client = () => agents[props.program].client;
  const press = createPress();
  const picker = createPastSessions(props.controls, client, press.hold);
  const [refused, setRefused] = createSignal(false);
  const answer = createAnswerView(
    () => refused() && props.controls.action.error(),
    () => props.controls.action.running(),
    { error: () => props.controls.action.error() },
  );
  let dialog: HTMLDialogElement | undefined;

  const gate = createMemo(() => {
    const id = picker.destination() ?? picker.selected()?.account_id;
    const actions = props.controls.accounts();
    if (!id || !actions || props.programBlock) return;
    return {
      actions,
      id,
      revision: actions.projectRevision(props.controls.projectId()),
      accounts: actions.list(),
    };
  });
  const [checked, setChecked] = createSignal<{
    request: ReturnType<typeof gate>;
    error?: unknown;
  }>();
  createEffect(gate, (request) => {
    if (!request) return;
    let current = true;
    void request.actions
      .resolve({
        project_id: props.controls.projectId(),
        client: client(),
        account_id: request.id,
      })
      .then(
        () => {
          if (current) setChecked({ request });
        },
        (error: unknown) => {
          if (current) setChecked({ request, error });
        },
      );
    return () => {
      current = false;
    };
  });
  const gateError = () =>
    gate() && checked()?.request === gate() ? checked()?.error : undefined;
  const shownError = press.hold(gateError);
  const blocked = () =>
    !picker.ready() ||
    Boolean(picker.lost()) ||
    props.controls.busy() ||
    Boolean(
      props.programBlock ||
      gateError() ||
      (gate() && gate() !== checked()?.request),
    );
  const defaultAccount = createMemo(
    (previous?: {
      actions: ReturnType<typeof props.controls.accounts>;
      project: string;
      id?: string;
    }) => {
      const actions = props.controls.accounts();
      const project = props.controls.projectId();
      const answer = props.defaultStart;
      // The open dialogue already offered this binding. A registry update
      // refreshes the launch order, but the last offer stays pinned until a
      // new answer comes. Its charges always come from the live registry.
      const id =
        answer?.kind === "account"
          ? answer.accountId
          : !answer &&
              previous?.actions === actions &&
              previous.project === project
            ? previous.id
            : undefined;
      return { actions, project, id };
    },
  );
  const startAccountId = () => {
    const resume = picker.resume();
    return resume
      ? (picker.destination() ?? resume.account_id ?? undefined)
      : defaultAccount().id;
  };
  const shownAccountId = press.hold(startAccountId);
  const costAccount = press.hold(() => {
    // A saved Codex session needs the core's answer about its payer.
    if (picker.resume()?.client === "codex") return undefined;
    const id = shownAccountId();
    return props.controls
      .accounts()
      ?.list()
      .find((row) => row.id === id);
  });
  const terms = () => {
    const resume = picker.resume();
    const destination = picker.destination();
    return [
      props.controls.projectId(),
      props.program,
      resume,
      destination,
      shownAccountId(),
      launchChargeTerms(props.controls.accounts(), shownAccountId()),
      blocked(),
    ];
  };
  const startPress = createPointerPress(terms, () => press.live(terms));
  const showDialog = () =>
    onSettled(() => {
      if (dialog?.isConnected && !dialog.open) dialog.showModal();
    });
  const submit = async () => {
    if (blocked()) return;
    const resume = picker.resume();
    const started = await props.controls.launch(
      props.program,
      resume,
      resume ? picker.destination() : shownAccountId(),
    );
    if (!dialog?.isConnected) return;
    if (started) props.close();
    else {
      setRefused(true);
      if (resume) picker.refresh();
      showDialog();
    }
  };
  // Only the first lookup can trigger a fresh launch. A refused resume
  // followed by an empty refresh must never start a different conversation.
  let first = true;
  createEffect(picker.ready, (ready) => {
    if (!ready) return;
    const immediate =
      first && !picker.failed() && !picker.rows()?.length && !blocked();
    first = false;
    if (immediate) {
      // No picker opened. Keep the normal terminal error and installation
      // link accessible if the fresh launch fails.
      void props.controls.launch(props.program);
      props.close();
    } else showDialog();
  });
  return (
    <dialog
      class="core-dialog terminal-session-dialog"
      aria-labelledby={heading}
      ref={(el) => (dialog = el)}
      onCancel={props.close}
    >
      <form
        class="core-form"
        onPointerDown={press.begin}
        onSubmit={(event) => {
          event.preventDefault();
          void submit();
        }}
      >
        <h2 id={heading}>{strings.accounts.clients[client()]}</h2>
        <PastSessions
          picker={picker}
          disabled={props.controls.busy()}
          inDialog
        />
        <Show when={props.single && picker.selected()}>
          <p>{text.projectAgent}</p>
        </Show>
        <Show when={props.programBlock}>
          {(message) => <p role="alert">{message()}</p>}
        </Show>
        <Show when={shownError()}>
          {(error) => <ErrorMessage error={error()} />}
        </Show>
        <div class="core-form-actions">
          <button
            type="submit"
            class="primary"
            disabled={blocked()}
            aria-describedby={
              accountCostHint(costAccount(), "narrow-card") ? costId : undefined
            }
            {...startPress.submit}
          >
            {picker.selected() || picker.lost()
              ? text.submit
              : props.freshLabel}
          </button>
          <button type="button" class="quiet" onClick={props.close}>
            {strings.terminal.role.cancel}
          </button>
        </div>
        <LaunchCostLine account={costAccount()} id={costId} />
        <Show when={refused() && !shownError()}>
          <div class="press-answer" ref={answer.place}>
            {props.operationError()}
          </div>
        </Show>
      </form>
    </dialog>
  );
}
