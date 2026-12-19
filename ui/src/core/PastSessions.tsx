import {
  For,
  Show,
  createEffect,
  createMemo,
  createSignal,
  createUniqueId,
  onSettled,
} from "solid-js";
import type { Result } from "../ipc/wire";
import type {
  Common_AccountClient,
  Terminals_PastSession,
} from "../ipc/wire.generated";
import { strings } from "../strings";
import type { ProjectTerminalActions } from "./ProjectTerminals";

type History = NonNullable<Result<"terminal.list">["past_sessions"]>;
const text = strings.terminal.past;

/** Scope a read to one opening of the form. A late answer for a different
 * client, project or connection must never select a session for this start. */
export function createPastSessions(
  controls: ProjectTerminalActions,
  client: () => Common_AccountClient | undefined,
  onEmpty?: () => void,
) {
  const scope = createMemo(() => {
    const selected = client();
    const core = controls.client();
    if (!selected || !core) return;
    return { selected, core, project: controls.projectId() };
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
        const newest = history?.sessions.find((row) => !row.live);
        choose(newest);
        setFresh(!newest);
        setCarry(false);
        setAnswer({ request, history });
        if (!history?.sessions.length) onEmpty?.();
      },
      () => {
        if (current) setAnswer({ request, failed: true });
      },
    );
    return () => {
      current = false;
    };
  });
  const result = () => (answer()?.request === scope() ? answer() : undefined);
  const history = () => result()?.history;
  const selected = () => (history() && !fresh() ? chosen() : undefined);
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
  return {
    loading: () => Boolean(scope() && !result()),
    failed: () => result()?.failed,
    rows: () => history()?.sessions,
    selected,
    available: () => Boolean(history() && chosen()),
    setFresh(value: boolean) {
      setFresh(value);
      setCarry(false);
    },
    select(row: Terminals_PastSession) {
      choose(row);
      setCarry(false);
    },
    label: (id: string | null) =>
      id === null
        ? text.defaultHome
        : (account(id)?.label ?? strings.accounts.start.unknownAccount),
    plain: (id: string | null) =>
      id === null || account(id)?.home.origin === "adopted",
    plan,
    target,
    setCarry,
    destination: () => (carry() ? target() : undefined),
    resume() {
      const row = selected();
      if (!row) return;
      const { client, session_id, account_id } = row;
      return { client, session_id, account_id };
    },
  };
}

type Picker = ReturnType<typeof createPastSessions>;

export function PastSessions(props: { picker: Picker; disabled: boolean }) {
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
      <Show when={picker.rows()?.length}>
        <div class="past-sessions">
          <div class="segmented" role="group" aria-label={text.session}>
            <button
              type="button"
              aria-pressed={picker.selected() ? "true" : "false"}
              disabled={props.disabled || !picker.available()}
              onClick={() => picker.setFresh(false)}
            >
              {text.resume}
            </button>
            <button
              type="button"
              aria-pressed={!picker.selected() ? "true" : "false"}
              disabled={props.disabled}
              onClick={() => picker.setFresh(true)}
            >
              {text.fresh}
            </button>
          </div>
          <Show when={picker.selected() || !picker.available()}>
            <div
              class="past-session-list"
              role="group"
              aria-label={text.recent}
            >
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
            </div>
          </Show>
          <Show when={picker.selected()} keyed>
            {(row) => (
              <>
                <Show when={picker.plan()}>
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
  client: Common_AccountClient;
  single: boolean;
  freshLabel: string;
  close: () => void;
  start: (picker: Picker) => void;
}) {
  const heading = createUniqueId();
  const picker = createPastSessions(
    props.controls,
    () => props.client,
    () => props.start(picker),
  );
  let dialog: HTMLDialogElement | undefined;
  createEffect(
    () => Boolean(picker.rows()?.length || picker.failed()),
    (show) => {
      if (show)
        onSettled(() => {
          if (dialog?.isConnected && !dialog.open) dialog.showModal();
        });
    },
  );
  return (
    <dialog
      class="core-dialog"
      aria-labelledby={heading}
      ref={(el) => (dialog = el)}
      onCancel={props.close}
    >
      <form
        class="core-form"
        onSubmit={(event) => {
          event.preventDefault();
          if (!picker.loading() && !props.controls.busy()) props.start(picker);
        }}
      >
        <h2 id={heading}>{strings.accounts.clients[props.client]}</h2>
        <PastSessions picker={picker} disabled={props.controls.busy()} />
        <Show when={props.single && picker.selected()}>
          <p>{text.projectAgent}</p>
        </Show>
        <div class="core-form-actions">
          <button
            type="submit"
            class="primary"
            disabled={props.controls.busy() || picker.loading()}
          >
            {picker.selected() ? text.submit : props.freshLabel}
          </button>
          <button type="button" class="quiet" onClick={props.close}>
            {strings.terminal.role.cancel}
          </button>
        </div>
      </form>
    </dialog>
  );
}
