import { Show, createSignal } from "solid-js";
import { heldStartText } from "../core/errors";
import { ErrorMessage } from "../core/parts";
import { CoreError, prepareOperation } from "../ipc/client";
import { ShieldIcon } from "../shell/icons";
import { requireFreshEnter } from "../shell/press";
import { strings } from "../strings";
import { RowText, type WaitingOpeners } from "./WaitingRows";
import type { CodexStart } from "./codex-starts";
import type { Waiting } from "./waiting";

const text = strings.waiting.codexStarts;

export function CodexStartRow(props: {
  start: CodexStart;
  project: string;
  waiting: Waiting;
  open: WaitingOpeners;
  onCancel: () => void;
}) {
  const start = () => props.start;
  const waiting = () => props.waiting;
  const task = () =>
    waiting().codexTaskName(start().project_id, start().task_id);
  const account = () => {
    const id = start().account_id;
    return id && waiting().codexAccountName(id);
  };
  const role = () =>
    waiting().codexRoleName(start().project_id, start().role_id);
  const marked = () => waiting().isMarked(start().id);
  return (
    <li
      class="waiting-item"
      data-waiting={start().id}
      data-open=""
      data-from-notice={marked() ? "" : undefined}
    >
      <div class="ov-row waiting-row">
        <ShieldIcon />
        <RowText
          title={start().state === "waiting" ? text.title(role()) : role()}
          where={[props.project, task(), account()]}
          whole
          marked={marked()}
        />
      </div>
      <CodexStartActions
        start={start()}
        waiting={waiting()}
        open={props.open}
        openRole={() => props.open.role(start().project_id, start().role_id)}
        onCancel={props.onCancel}
      />
    </li>
  );
}

export function CodexStartActions(props: {
  start: CodexStart;
  waiting: Waiting;
  open?: WaitingOpeners;
  openRole?: () => void;
  setupTerminal?: boolean;
  onCancel: () => void;
}) {
  const [working, setWorking] = createSignal(false);
  const [failure, setFailure] = createSignal<unknown>();
  const start = () => props.start;
  const silent = () =>
    start().blocker?.details.reason === "codex_hook_proof_unavailable";
  const declined = () => start().state === "declined";
  const reordering = () => start().state === "reorder";
  const paymentChanged = () =>
    start().blocker?.details.reason === "codex_hook_payment_changed";
  const actionable = () => start().state === "waiting" && !start().blocker;
  const canOpen = () => actionable() || silent();
  const taskKey = () =>
    props.waiting.taskKey(start().project_id, start().task_id);
  const otherBlocker = () => {
    const blocker = start().blocker;
    const reason = blocker?.details.reason;
    if (
      silent() ||
      reason === "codex_hook_start_reorder" ||
      reason === "codex_hook_prompt_lost"
    )
      return undefined;
    return blocker;
  };
  const note = () => {
    if (reordering()) return paymentChanged() ? undefined : text.reorder;
    if (declined()) return text.declined;
    if (silent()) return text.silent;
    if (start().state === "checking") return text.checking;
    if (start().state === "starting")
      return strings.terminal.role.state.starting;
    if (otherBlocker()) return undefined;
    const title = props.waiting.codexTaskName(
      start().project_id,
      start().task_id,
    );
    if (props.setupTerminal)
      return text.setupTask(
        title ??
          props.waiting.codexRoleName(start().project_id, start().role_id),
      );
    return text.waiting(title ? text.taskTitle(title) : text.task);
  };
  const blocked = () => working() || !props.waiting.client();

  async function press(action: "setup" | "decline" | "proceed" | "cancel") {
    const client = props.waiting.client();
    if (!client || working()) return;
    const { start_id, project_id } = start();
    setWorking(true);
    setFailure(undefined);
    try {
      if (action === "setup") {
        const { terminal } = await prepareOperation("agent.codex_task_setup", {
          start_id,
        }).attempt(client);
        props.open?.terminal(
          terminal.project_id ?? project_id,
          terminal.id,
          true,
        );
      } else {
        await client.request("agent.codex_task_start_action", {
          start_id,
          action,
        });
        if (action === "cancel") props.onCancel();
      }
    } catch (error) {
      setFailure(error);
    } finally {
      await props.waiting.refreshCodexStarts();
      setWorking(false);
    }
  }

  return (
    <div
      class="waiting-panel codex-start"
      onPointerDown={(event) => props.waiting.beginCodexStartPress(event)}
      ref={requireFreshEnter}
    >
      <Show when={note()}>{(said) => <p>{said()}</p>}</Show>
      <Show when={otherBlocker()}>
        {(cause) => (
          <ErrorMessage
            error={new CoreError(cause())}
            plain
            texts={reordering() ? undefined : heldStartText}
          />
        )}
      </Show>
      <Show when={reordering() && paymentChanged()}>
        <p>{text.reorderPayment}</p>
      </Show>
      <Show when={silent() && !reordering()}>
        <p>{text.proceedNote}</p>
      </Show>
      <div class="waiting-left-out-actions">
        <Show when={props.open && canOpen() && !reordering()}>
          <button
            type="button"
            class="ov-button primary"
            disabled={blocked()}
            onClick={() => void press("setup")}
          >
            {strings.overview.waiting.openTerminal}
          </button>
        </Show>
        <Show when={actionable()}>
          <button
            type="button"
            class="ov-button quiet"
            disabled={blocked()}
            onClick={() => void press("decline")}
          >
            {text.decline}
          </button>
        </Show>
        <Show when={!reordering() && (declined() || silent())}>
          <button
            type="button"
            class="ov-button quiet"
            disabled={blocked()}
            onClick={() => void press("proceed")}
          >
            {text.proceed}
          </button>
        </Show>
        <Show when={reordering() && paymentChanged() && props.openRole}>
          <button
            type="button"
            class="ov-button quiet"
            onClick={props.openRole}
          >
            {strings.actions.mailView.openAgent}
          </button>
        </Show>
        <Show
          when={
            props.open && !paymentChanged() && (reordering() || otherBlocker())
          }
        >
          <button
            type="button"
            class="ov-button quiet"
            onClick={() => {
              const key = taskKey();
              if (key) props.open?.task(start().project_id, key);
              else props.open?.project(start().project_id);
            }}
          >
            {taskKey()
              ? strings.waiting.openTask
              : strings.waiting.now.openProject}
          </button>
        </Show>
        <button
          type="button"
          class="ov-button quiet"
          disabled={blocked()}
          onClick={() => void press("cancel")}
        >
          {strings.terminal.role.cancel}
        </button>
      </div>
      <Show when={failure()}>
        {(error) => <ErrorMessage error={error()} plain />}
      </Show>
    </div>
  );
}
