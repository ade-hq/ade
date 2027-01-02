import {
  For,
  Show,
  createEffect,
  createSignal,
  createUniqueId,
  onCleanup,
  useContext,
} from "solid-js";
import { CoreError } from "../ipc/client";
import type {
  Common_Error,
  Common_TaskMergeReceipt,
} from "../ipc/wire.generated";
import { strings } from "../strings";
import { TaskPlacesContext } from "./PartyLink";
import { MergeItems } from "./TaskParts";
import { waitingForPlan, waitingLetter } from "./waiting-letter";
import {
  dispatchError,
  dispatchUnread,
  errorText,
  taskActionCopy as copy,
} from "./task-actions-copy";
import {
  approvalArgs,
  displayedComparison,
  TaskActionBlocked,
  unresolved,
  type ActionOutcome,
  type DispatchOptions,
  type DispatchPurpose,
  type MergeInspection,
  type TaskActionOperation,
  type TaskInspectionSlot,
  type TaskInspectionSubject,
  type TaskJournalActions,
} from "./task-actions";
import type { Task } from "./team-source";
import type { TeamSession } from "./session";
import { itemOf } from "./task-wire";
import "./task-actions.css";

interface Props {
  actions: TaskJournalActions;
  task: Task;
}

function mergeLabel(catalog: object, key: string): string {
  const value: unknown = Object.hasOwn(catalog, key)
    ? Reflect.get(catalog, key)
    : undefined;
  return typeof value === "string" ? value : key;
}

function mergeReason(reason: string, target?: string | null): string {
  const detail = strings.team.task;
  return target && (reason === "behind" || reason === "target_unknown")
    ? detail.targetReason[reason](target)
    : mergeLabel(detail.mergeReason, reason);
}

function firstMergeBlocker(read: MergeInspection) {
  const items = [
    ...read.check.items.map((item) => ({ item, task: null })),
    ...read.check.members.flatMap((member) =>
      member.items.map((item) => ({
        item,
        task: read.taskKeys[member.task_id] ?? member.task_id,
      })),
    ),
  ];
  return (
    items.find(({ item }) => item.state === "fail") ??
    items.find(({ item }) => item.state === "pending")
  );
}

function ApprovalBlockers(props: {
  outcome: ActionOutcome<unknown> | undefined;
}) {
  const items = () => {
    const value = props.outcome;
    if (value?.kind !== "refused" || value.error.code !== "merge_refused")
      return [];
    const items = value.error.details.items;
    if (!Array.isArray(items)) return [];
    return items.filter(
      (
        item: unknown,
      ): item is { name: string; task_id: string | null; reason: string } =>
        typeof item === "object" &&
        item !== null &&
        "name" in item &&
        typeof item.name === "string" &&
        "task_id" in item &&
        (item.task_id === null || typeof item.task_id === "string") &&
        "reason" in item &&
        typeof item.reason === "string",
    );
  };
  return (
    <Show when={items().length}>
      <ul aria-label={copy().blocked}>
        <For each={items()}>
          {(item) => (
            <li>
              {mergeLabel(strings.team.task.mergeItem, item.name)}
              {" · "}
              {mergeReason(item.reason)}
              <Show when={item.task_id} keyed>
                {(id) => (
                  <>
                    {" "}
                    <code translate="no">{id}</code>
                  </>
                )}
              </Show>
            </li>
          )}
        </For>
      </ul>
    </Show>
  );
}

function unavailable(
  state: ReturnType<TaskJournalActions["availability"]>,
  op: TaskActionOperation,
): string | undefined {
  if (state === "ready") return;
  if (state === "disconnected") return copy().disconnected;
  if (op === "task.dispatch")
    return state === "phoneDenied"
      ? copy().phoneDispatchDenied
      : copy().dispatchDenied;
  return state === "phoneDenied" ? copy().phoneMergeDenied : copy().mergeDenied;
}

function actionError(
  error: unknown,
  next: string,
  describe?: (error: Common_Error) => string,
): string {
  if (error instanceof TaskActionBlocked) {
    return copy()[error.reason];
  }
  return error instanceof CoreError
    ? (describe?.(error.payload) ?? `${errorText(error.payload)} ${next}`)
    : copy().unavailable;
}

function Outcome<T>(props: {
  value: ActionOutcome<T> | undefined;
  retry: string;
  describe?: (error: Common_Error) => string;
  lookup: () => void;
  looking: boolean;
}) {
  const message = () => {
    const value = props.value;
    switch (value?.kind) {
      case "sending":
        return copy().sending;
      case "unknown":
        return copy().unknown;
      case "notAdmitted":
        return copy().notAdmitted;
      case "refused":
        return (
          props.describe?.(value.error) ??
          `${errorText(value.error)} ${props.retry}`
        );
      default:
        return undefined;
    }
  };
  return (
    <Show when={message()}>
      <p role="status">{message()}</p>
      <Show when={props.value?.kind === "unknown"}>
        <Receipt id={props.value?.opId ?? ""} />
        <button type="button" disabled={props.looking} onClick={props.lookup}>
          {copy().lookup}
        </button>
      </Show>
    </Show>
  );
}

function Receipt(props: { id: string }) {
  return (
    <p>
      {copy().receipt} <code translate="no">{props.id}</code>
    </p>
  );
}

export function TaskDispatch(props: Props & { autoMove?: boolean }) {
  const places = useContext(TaskPlacesContext);
  const [purpose, setPurpose] = createSignal<DispatchPurpose>("work");
  const [role, setRole] = createSignal("");
  const [options, setOptions] = createSignal<DispatchOptions>();
  const [busy, setBusy] = createSignal(false);
  const [error, setError] = createSignal<unknown>();
  let visible = true;
  onCleanup(() => {
    visible = false;
  });

  const id = () => props.task.recordId ?? "";
  const action = "task.dispatch";
  const blocked = () =>
    unavailable(props.actions.availability(id(), action), action);
  const outcome = () => props.actions.dispatchOutcome(id());
  const accepted = () => {
    const current = outcome();
    return current?.kind === "accepted" && current.result.task?.id === id()
      ? current
      : undefined;
  };
  const openAgent = () => {
    const holder = accepted()?.result.task.holder?.holder;
    return holder?.kind === "role"
      ? places.terminal(holder.role_id)
      : undefined;
  };
  const queue = () => {
    const current = accepted()?.result.queued_dispatch;
    const known = props.task.queuedDispatches ?? [];
    if (current && current.task_id === id())
      return known.find((item) => item.op_id === current.op_id) ?? current;
    return known.find((item) => item.state === "queued");
  };
  const optionsNow = () =>
    options()?.stamp === props.actions.stamp(id(), action)
      ? options()
      : undefined;
  const pending = () =>
    busy() || unresolved(outcome()) || queue()?.state === "queued";
  const canSend = () =>
    !blocked() &&
    !pending() &&
    !!role() &&
    optionsNow()?.choices.some(({ id }) => id === role());
  const purposeId = createUniqueId();
  const roleId = createUniqueId();

  async function act(run: () => Promise<void>) {
    setBusy(true);
    setError(undefined);
    try {
      await run();
    } catch (error) {
      if (visible) setError(error);
    } finally {
      setBusy(false);
    }
  }

  return (
    <details class="task-journal-action">
      <summary>{copy().dispatch}</summary>
      <Show
        when={blocked()}
        fallback={
          <>
            <div class="task-journal-action-controls">
              <label for={purposeId}>
                {copy().purpose}
                <select
                  id={purposeId}
                  value={purpose()}
                  disabled={pending()}
                  onChange={(event) => {
                    const value = event.currentTarget.value;
                    if (
                      value !== "lead" &&
                      value !== "work" &&
                      value !== "review"
                    )
                      return;
                    setPurpose(value);
                    setOptions(undefined);
                    setRole("");
                    setError(undefined);
                  }}
                >
                  <For each={["work", "review", "lead"] as const}>
                    {(item) => (
                      <option value={item}>{copy().purposes[item]}</option>
                    )}
                  </For>
                </select>
              </label>
              <button
                type="button"
                disabled={pending()}
                onClick={() => {
                  if (blocked() || pending()) return;
                  setOptions(undefined);
                  setRole("");
                  void act(async () => {
                    setOptions(
                      await props.actions.dispatchOptions(id(), purpose()),
                    );
                  });
                }}
              >
                {copy().loadAgents}
              </button>
            </div>
            <Show when={optionsNow()} keyed>
              {(current) => (
                <Show
                  when={current.choices.length}
                  fallback={<p role="status">{copy().noAgents}</p>}
                >
                  <div class="task-journal-action-controls">
                    <label for={roleId}>
                      {copy().role}
                      <select
                        id={roleId}
                        value={role()}
                        disabled={pending()}
                        onChange={(event) => setRole(event.currentTarget.value)}
                      >
                        <option value="">{copy().chooseRole}</option>
                        <For each={current.choices}>
                          {(choice) => (
                            <option value={choice.id}>
                              {choice.title}
                              {choice.returning ? ` (${copy().returning})` : ""}
                            </option>
                          )}
                        </For>
                      </select>
                    </label>
                    <button
                      type="button"
                      disabled={!canSend()}
                      onClick={() => {
                        if (!canSend()) return;
                        const selected = role();
                        setOptions(undefined);
                        setRole("");
                        void act(() =>
                          props.actions.dispatch(
                            id(),
                            purpose(),
                            current,
                            selected,
                            () => visible,
                          ),
                        );
                      }}
                    >
                      {copy().send}
                    </button>
                  </div>
                </Show>
              )}
            </Show>
            <Show when={options() && !optionsNow()}>
              <p role="status">{copy().changed}</p>
            </Show>
            <Outcome
              value={outcome()}
              retry={copy().retryDispatch}
              describe={dispatchError}
              looking={busy()}
              lookup={() =>
                void act(() => props.actions.reconcile(id(), action))
              }
            />
            <Show
              when={queue()}
              keyed
              fallback={
                <Show when={accepted()?.result.assignment_id} keyed>
                  {(assignment) => (
                    <div role="status">
                      <p>
                        {copy().assignment}{" "}
                        <code translate="no">{assignment}</code>
                      </p>
                      <Show when={accepted()?.result.unread_dispatch} keyed>
                        {(unread) => (
                          <p>
                            {dispatchUnread(unread)}
                            <Show when={openAgent()}>
                              {" "}
                              <button
                                type="button"
                                class="team-link"
                                onClick={() => openAgent()?.()}
                              >
                                {copy().openAgentTab}
                              </button>
                            </Show>
                          </p>
                        )}
                      </Show>
                      <Receipt
                        id={
                          accepted()?.result.receipt_id ??
                          accepted()?.opId ??
                          ""
                        }
                      />
                    </div>
                  )}
                </Show>
              }
            >
              {(item) => (
                <div role="status">
                  <p>
                    {item.state === "queued"
                      ? copy().queued
                      : item.state === "refused"
                        ? copy().refused
                        : copy()[item.state]}
                  </p>
                  <Show
                    when={
                      waitingLetter(item, props.autoMove)
                        ? undefined
                        : item.reason
                    }
                    keyed
                  >
                    {(reason) => <p>{copy()[reason]}</p>}
                  </Show>
                  <Show
                    when={
                      waitingForPlan(item) && props.autoMove === undefined
                        ? undefined
                        : item.error
                    }
                    keyed
                  >
                    {(error) => (
                      <p>
                        {waitingLetter(item, props.autoMove) ??
                          dispatchError(error)}
                      </p>
                    )}
                  </Show>
                  <Show when={item.assignment_id} keyed>
                    {(assignment) => <code translate="no">{assignment}</code>}
                  </Show>
                  <Receipt id={item.op_id} />
                </div>
              )}
            </Show>
          </>
        }
      >
        {(message) => <p role="status">{message()}</p>}
      </Show>
      <Show when={busy() && !unresolved(outcome())}>
        <p role="status">{copy().checking}</p>
      </Show>
      <Show when={error()}>
        {(error) => (
          <p role="status">
            {actionError(error(), copy().retryDispatch, dispatchError)}
          </p>
        )}
      </Show>
    </details>
  );
}

function ApprovalReceipt(props: { receipt: Common_TaskMergeReceipt }) {
  return (
    <div role="status">
      <p>{copy().approved}</p>
      <Receipt id={props.receipt.id} />
      <p>
        {copy().targetHead}{" "}
        <code translate="no">{props.receipt.target_before}</code>
      </p>
      <p>
        {copy().integrationHead}{" "}
        <code translate="no">{props.receipt.integration_head}</code>
      </p>
      <Show when={props.receipt.approved_at}>
        {(at) => (
          <p>
            {copy().approvedAt}{" "}
            <time datetime={at()}>{new Date(at()).toLocaleString()}</time>
          </p>
        )}
      </Show>
    </div>
  );
}

export function TaskMergeApproval(
  props: Props & { TaskInspection?: TaskInspectionSlot; session?: TeamSession },
) {
  const blockerId = createUniqueId();
  const [busy, setBusy] = createSignal(false);
  const [error, setError] = createSignal<unknown>();
  const [inspection, setInspection] = createSignal<MergeInspection>();
  const [displayed, setDisplayed] = createSignal<
    Record<string, TaskInspectionSubject | undefined>
  >({});
  let visible = true;
  onCleanup(() => {
    visible = false;
  });
  const id = () => props.task.recordId ?? "";
  const action = "merge.approve";
  const blocked = () =>
    unavailable(props.actions.availability(id(), action), action);
  const outcome = () => props.actions.mergeOutcome(id());
  const accepted = () => {
    const current = outcome();
    const receipt =
      current?.kind === "accepted" ? current.result.receipt : undefined;
    return receipt?.state === "approved" &&
      receipt.members.some((member) => member.task_id === id())
      ? receipt
      : undefined;
  };
  const liveInspection = () => {
    const read = inspection();
    return read && read.stamp === props.actions.stamp(id(), action)
      ? read
      : undefined;
  };
  createEffect(liveInspection, (read) => {
    if (!read) {
      setDisplayed({});
    }
  });

  async function act(run: () => Promise<void>) {
    setBusy(true);
    setError(undefined);
    try {
      await run();
    } catch (error) {
      if (visible) setError(error);
    } finally {
      setBusy(false);
    }
  }

  return (
    <section class="task-journal-action" aria-label={copy().merge}>
      <Show
        when={blocked()}
        fallback={
          <>
            <button
              type="button"
              disabled={busy() || outcome()?.kind === "sending"}
              onClick={() => {
                if (blocked() || busy()) return;
                setInspection(undefined);
                setDisplayed({});
                void act(async () => {
                  setInspection(await props.actions.checkMerge(id()));
                });
              }}
            >
              {copy().check}
            </button>
            <Show when={accepted()} keyed>
              {(receipt) => <ApprovalReceipt receipt={receipt} />}
            </Show>
            <Show when={inspection() && !liveInspection()}>
              <p role="status">{copy().changed}</p>
            </Show>
            <Show when={liveInspection()} keyed>
              {(read) => {
                const blocker = firstMergeBlocker(read);
                const receipt = () =>
                  read.receipt && read.receipt.id !== accepted()?.id
                    ? read.receipt
                    : null;
                const proof = () =>
                  props.TaskInspection && read.comparison
                    ? displayedComparison(read.comparison, displayed())
                    : null;
                const canApprove = () =>
                  !busy() &&
                  !unresolved(outcome()) &&
                  !!approvalArgs(read, proof());
                return (
                  <>
                    <p>
                      {copy().targetHead}{" "}
                      <code translate="no">
                        {read.check.target_head ?? copy().unknownRevision}
                      </code>
                    </p>
                    <p>
                      {copy().integrationHead}{" "}
                      <code translate="no">
                        {read.check.integration_head ?? copy().unknownRevision}
                      </code>
                    </p>
                    <Show when={!read.check.ready}>
                      <p role="status">{copy().blocked}</p>
                    </Show>
                    <MergeItems
                      label={copy().merge}
                      items={read.check.items}
                      target={read.check.target}
                    />
                    <Show when={receipt()} keyed>
                      {(value) => <ApprovalReceipt receipt={value} />}
                    </Show>
                    <Show
                      when={
                        !read.receipt &&
                        (!read.comparison || !props.TaskInspection)
                      }
                    >
                      <p>{copy().inspectUnavailable}</p>
                    </Show>
                    <For each={read.check.members}>
                      {(member) => {
                        const label =
                          read.taskKeys[member.task_id] ?? member.task_id;
                        const subject = member.subject;
                        return (
                          <section
                            class="task-journal-member"
                            aria-label={label}
                          >
                            <h4 translate="no">{label}</h4>
                            <Show
                              when={subject.kind === "commit" && subject}
                              keyed
                            >
                              {(commit) => (
                                <>
                                  <p>
                                    {copy().base}{" "}
                                    <code translate="no">{commit.base}</code>
                                  </p>
                                  <p>
                                    {copy().head}{" "}
                                    <code translate="no">{commit.head}</code>
                                  </p>
                                  <Show
                                    when={
                                      !read.receipt &&
                                      read.comparison &&
                                      props.TaskInspection
                                    }
                                    keyed
                                  >
                                    {(Inspection) => (
                                      <Inspection
                                        projectId={read.check.project_id}
                                        taskId={member.task_id}
                                        base={commit.base}
                                        head={commit.head}
                                        onInspected={(subject) => {
                                          if (
                                            !visible ||
                                            liveInspection() !== read
                                          )
                                            return;
                                          setDisplayed((current) => ({
                                            ...current,
                                            [member.task_id]:
                                              subject ?? undefined,
                                          }));
                                        }}
                                      />
                                    )}
                                  </Show>
                                </>
                              )}
                            </Show>
                            <MergeItems
                              label={label}
                              items={member.items.map(itemOf)}
                              session={props.session}
                              taskId={label}
                              actionable
                            />
                          </section>
                        );
                      }}
                    </For>
                    <Show when={!read.receipt}>
                      <Show
                        when={
                          props.TaskInspection && read.comparison && !proof()
                        }
                      >
                        <p>{copy().needsInspection}</p>
                      </Show>
                      <button
                        type="button"
                        disabled={!canApprove()}
                        aria-describedby={blocker ? blockerId : undefined}
                        onClick={() => {
                          const evidence = proof();
                          if (!evidence || !canApprove()) return;
                          const acknowledgement = displayed();
                          void act(() =>
                            props.actions.approve(
                              id(),
                              read,
                              evidence,
                              () =>
                                visible &&
                                liveInspection() === read &&
                                displayed() === acknowledgement,
                            ),
                          ).finally(() => {
                            setInspection(undefined);
                            setDisplayed({});
                          });
                        }}
                      >
                        {copy().approve}
                      </button>
                      <Show when={blocker} keyed>
                        {({ item, task }) => (
                          <p
                            id={blockerId}
                            class="task-journal-approval-reason"
                            role="status"
                          >
                            <Show when={task} keyed>
                              {(key) => (
                                <>
                                  <code translate="no">{key}</code>
                                  {" · "}
                                </>
                              )}
                            </Show>
                            {item.reason
                              ? mergeReason(item.reason, read.check.target)
                              : `${strings.team.task.mergeItem[item.name]} · ${strings.team.task.itemState[item.state]}`}
                          </p>
                        )}
                      </Show>
                    </Show>
                  </>
                );
              }}
            </Show>
            <Outcome
              value={outcome()}
              retry={copy().retryMerge}
              looking={busy()}
              lookup={() =>
                void act(() => props.actions.reconcile(id(), action))
              }
            />
            <ApprovalBlockers outcome={outcome()} />
          </>
        }
      >
        {(message) => <p role="status">{message()}</p>}
      </Show>
      <Show when={busy() && !unresolved(outcome())}>
        <p role="status">{copy().checking}</p>
      </Show>
      <Show when={error()}>
        {(error) => (
          <p role="status">{actionError(error(), copy().retryMerge)}</p>
        )}
      </Show>
    </section>
  );
}
