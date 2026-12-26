import {
  For,
  Show,
  createEffect,
  createMemo,
  createSignal,
  createUniqueId,
  onCleanup,
  onSettled,
  untrack,
} from "solid-js";
import type { AccountActions, CoreActions } from "../data/projects-source";
import { ErrorMessage, createAction, createAnswerView } from "../core/parts";
import { sameStamp } from "../data/kept";
import { ClientName } from "../clients/ClientMark";
import { CoreError } from "../ipc/client";
import type {
  Common_AccountPlan as Plan,
  Common_AccountPlanLimits as Limits,
  Common_account_plan_result as Saved,
} from "../ipc/wire.generated";
import { Dropdown } from "../shell/Dropdown";
import { ChevronDown, TrashIcon } from "../shell/icons";
import { MoreMenu } from "../shell/MoreMenu";
import { strings } from "../strings";
import {
  emptyProjectPlanText,
  planHasNoAccounts,
  projectPlanHasNoAccounts,
} from "./empty-project-plan";
import { createPacer, LIMITS_MS } from "../usage/refresh";
import {
  AccountPlanStatus,
  PLAN_RETRY_MS,
  planReadRefusal,
  PlanGate,
  planReason,
  roleTitle,
  usePlanPreview,
} from "./AccountPlanStatus";
import {
  limitLeavesOut,
  notCounted,
  notStopped,
  rowNote,
  unmeasured,
  unmeasuredName,
  zeroLimitNote,
} from "./unmeasured";

const text = strings.accounts.plan;
const empty: Plan = { auto_move: false, allowed: [], overflow: [] };
type Pool = "allowed" | "overflow";

export function PercentField(props: {
  label: string;
  value: number | null;
  change: (value: number | null) => void;
  disabled?: boolean;
}) {
  const id = createUniqueId();
  return (
    <div class="account-plan-threshold">
      <label for={id}>{props.label}</label>
      <div class="account-plan-percent">
        <div class="account-plan-value">
          <input
            id={id}
            type="number"
            min="0"
            max="100"
            step="1"
            required
            disabled={props.disabled || props.value === null}
            value={props.value ?? ""}
            onInput={(event) => {
              if (event.currentTarget.validity.valid)
                props.change(event.currentTarget.valueAsNumber);
            }}
          />
          <span aria-hidden="true">%</span>
        </div>
        <label class="account-plan-unlimited">
          <input
            type="checkbox"
            disabled={props.disabled}
            checked={props.value === null}
            onChange={(event) =>
              props.change(event.currentTarget.checked ? null : 30)
            }
          />
          {text.unlimited}
        </label>
      </div>
    </div>
  );
}

export function AccountPlanEditor(props: {
  core: CoreActions;
  actions: AccountActions;
  projectId?: string;
  legacy?: () => import("@solidjs/web").JSX.Element;
}) {
  const title = createUniqueId();
  const emptySaveHint = createUniqueId();
  const primaryAccountChoice = createUniqueId();
  onSettled(() => {
    if (props.projectId && location.hash === "#project-account-plan")
      document.getElementById("project-account-plan")?.scrollIntoView();
  });
  const action = createAction(props.core);
  const answer = createAnswerView(action.error, action.running);
  const [saved, setSaved] = createSignal<Saved>();
  const [draft, setDraft] = createSignal<{
    revision: number;
    plan: Plan | null;
  }>();
  const [loadError, setLoadError] = createSignal<CoreError>();
  const [retrying, setRetrying] = createSignal(false);
  const [readAfterConflict, setReadAfterConflict] = createSignal(false);
  const [role, setRole] = createSignal("");
  const [drag, setDrag] = createSignal<{ pool: Pool; id: string }>();
  const account = (id: string) =>
    props.actions.list().find((row) => row.id === id);
  const accountName = (id: string) => account(id)?.label ?? text.removed;
  const plan = () => (draft() ? draft()?.plan : saved()?.plan) ?? empty;
  const emptyDraft = () => {
    const edited = draft()?.plan;
    return edited != null && planHasNoAccounts(edited, props.actions.list());
  };
  const clients = () =>
    new Set(
      [...plan().allowed, ...plan().overflow]
        .map((row) => row.client)
        .filter(Boolean),
    );
  const projectId = () => props.projectId;
  const roles = () => saved()?.roles ?? [];
  const roleId = () =>
    roles().find((item) => item.id === role())?.id ?? roles()[0]?.id;
  const previewPlan = createMemo(() => {
    const edited = draft()?.plan;
    const current = saved();
    // Opening a managed plan for editing leaves its preview inputs intact.
    return current?.mode === "managed" && edited === current.plan
      ? undefined
      : (edited ?? undefined);
  });
  const preview = usePlanPreview({
    actions: () => props.actions,
    projectId,
    roleId,
    plan: previewPlan,
    version: () => [
      saved(),
      props.actions.list(),
      ...(props.core.liveRoles?.(projectId() ?? "") ?? []),
      props.core.terminalClient(),
    ],
  });
  const limits = () =>
    preview.result()?.limits ??
    (draft() && preview.error() ? [] : (saved()?.limits ?? []));
  const status = (id: string) => limits().find((row) => row.account_id === id);
  const conflict = () =>
    (draft() && saved()?.revision !== draft()?.revision) ||
    (action.error() instanceof CoreError &&
      (action.error() as CoreError).code === "conflict");

  let active = true;
  let retry: ReturnType<typeof setTimeout> | undefined;
  const inputs = createMemo(
    () => {
      const project = projectId();
      return [
        props.actions,
        project,
        props.core.terminalClient(),
        project ? props.actions.projectRevision(project) : undefined,
        project ? props.actions.list() : undefined,
      ] as const;
    },
    { equals: sameStamp },
  );
  const pacer = createPacer(LIMITS_MS, async () => {
    if (retry !== undefined) return;
    const [actions, project, client] = untrack(inputs);
    if (!client) return;
    const wanted = () =>
      active &&
      sameStamp(untrack(inputs).slice(0, 3), [actions, project, client]);
    try {
      const value = await actions.getPlan(project);
      if (!wanted()) return;
      setSaved((current) =>
        current && current.revision > value.revision ? current : value,
      );
      setLoadError(undefined);
      setRetrying(false);
      setReadAfterConflict(false);
    } catch (error) {
      if (!wanted()) return;
      const refusal = error instanceof CoreError ? error : undefined;
      const retryable = refusal?.payload.retryable !== false;
      setRetrying(retryable);
      setLoadError(retryable && untrack(saved) ? undefined : refusal);
      if (retryable) {
        retry = setTimeout(() => {
          retry = undefined;
          pacer.poke();
        }, PLAN_RETRY_MS);
      }
    }
  });
  function reload() {
    clearTimeout(retry);
    retry = undefined;
    pacer.poke();
  }
  createEffect(inputs, ([actions, project, client], previous) => {
    if (
      !previous ||
      !sameStamp(previous.slice(0, 3), [actions, project, client])
    ) {
      if (previous && !sameStamp(previous.slice(0, 2), [actions, project])) {
        setSaved(undefined);
        setDraft(undefined);
        setReadAfterConflict(false);
      }
      setLoadError(undefined);
      setRetrying(false);
      reload();
    } else {
      pacer.poke();
    }
  });
  onCleanup(() => {
    active = false;
    clearTimeout(retry);
    pacer.stop();
  });

  function change(update: (plan: Plan) => Plan) {
    setDraft(
      (current) =>
        current && { ...current, plan: update(current.plan ?? empty) },
    );
  }

  function move(pool: Pool, id: string, target: number) {
    change((current) => {
      const rows = [...current[pool]];
      const index = rows.findIndex((row) => row.account_id === id);
      if (index < 0 || target < 0 || target >= rows.length || index === target)
        return current;
      const [row] = rows.splice(index, 1);
      if (row) rows.splice(target, 0, row);
      return { ...current, [pool]: rows };
    });
  }

  function patchPrimary(
    id: string,
    key: "limit_share_percent" | "five_hour_share_percent",
    value: number | null,
  ) {
    change((current) => ({
      ...current,
      allowed: current.allowed.map((row) =>
        row.account_id === id ? { ...row, [key]: value } : row,
      ),
    }));
  }

  function maximum(id: string, value: Plan["overflow"][number]["maximum"]) {
    change((current) => ({
      ...current,
      overflow: current.overflow.map((row) =>
        row.account_id === id ? { ...row, maximum: value } : row,
      ),
    }));
  }

  function add(pool: Pool, id: string) {
    const row = account(id);
    if (!row || !available().some((item) => item.value === id)) return;
    change((current) =>
      pool === "allowed"
        ? {
            ...current,
            allowed: [
              ...current.allowed,
              {
                account_id: id,
                client: row.client,
                spend_cap: null,
                limit_share_percent: null,
                five_hour_share_percent: null,
              },
            ],
          }
        : {
            ...current,
            overflow: [
              ...current.overflow,
              {
                account_id: id,
                client: row.client,
                maximum: null,
              },
            ],
          },
    );
  }

  const available = () => {
    const used = new Set(
      [...plan().allowed, ...plan().overflow].map((row) => row.account_id),
    );
    return props.actions
      .list()
      .filter((row) => !used.has(row.id))
      .map((row) => ({
        value: row.id,
        label: `${row.label} · ${strings.accounts.clients[row.client]}`,
      }));
  };
  const windowOptions = (id: string, selected?: string) => {
    const windows =
      account(id)?.limits?.windows.map((window) => window.name) ?? [];
    const names = [
      ...new Set([
        ...(windows.length ? windows : ["seven_day"]),
        ...(selected ? [selected] : []),
      ]),
    ];
    return names.map((value) => ({
      value,
      label:
        value === "seven_day"
          ? text.weekWindow
          : value === "five_hour"
            ? text.shortWindow
            : value,
    }));
  };

  function startEdit() {
    const value = saved();
    if (!value || readAfterConflict()) return;
    action.clear();
    setDraft({ revision: value.revision, plan: value.plan ?? empty });
  }

  function startAddingAccount() {
    startEdit();
    queueMicrotask(() => {
      const choice = document.getElementById(primaryAccountChoice);
      if (!choice) return;
      // Explicit scrolling follows the shell's measured sticky-header padding.
      choice.scrollIntoView({ block: "nearest", inline: "nearest" });
      choice.focus({ preventScroll: true });
      choice.click();
    });
  }

  function cancel() {
    const refresh = conflict();
    setDraft(undefined);
    setDrag(undefined);
    action.clear();
    if (refresh) {
      setReadAfterConflict(true);
      reload();
    }
  }

  function save(event: SubmitEvent) {
    event.preventDefault();
    const current = draft();
    if (
      !current ||
      emptyDraft() ||
      conflict() ||
      action.running() ||
      loadError()
    )
      return;
    void action.run(async () => {
      const result = await props.actions.savePlan({
        ...(projectId() ? { project_id: projectId() } : {}),
        revision: current.revision,
        plan: current.plan,
      });
      setSaved(result);
      setDraft(undefined);
    });
  }

  function rowStatus(id: string, projected: Limits | undefined) {
    const result = preview.result();
    const active = result?.active?.account_id === id;
    const next = result?.next?.account_id === id;
    const reason = result?.skipped.find((row) => row.account_id === id)?.reason;
    const selected = result?.active ?? result?.next;
    const client = account(id)?.client;
    if (projected?.unavailable) return planReason(projected.unavailable);
    if (reason && reason !== "account_model_unavailable")
      return planReason(reason, client);
    if (active || next || !selected || !client || selected.client === client)
      return undefined;
    const prior = plan().allowed.findIndex((row) => row.account_id === id);
    const choice = plan().allowed.findIndex(
      (row) => row.account_id === selected.account_id,
    );
    if (prior >= 0 && (choice < 0 || prior < choice))
      return text.skipped(strings.accounts.clients[selected.client]);
    return reason ? planReason(reason, client) : undefined;
  }

  /** The clients of the accounts that the draft takes out of the plan and adehq cannot stop. */
  const removedRunning = () => {
    const before = saved()?.plan;
    const after = draft()?.plan;
    if (!before || !after) return [];
    const kept = new Set(
      [...after.allowed, ...after.overflow].map((row) => row.account_id),
    );
    const names = [...before.allowed, ...before.overflow]
      .filter((row) => !kept.has(row.account_id))
      .flatMap((row) => {
        const client = account(row.account_id)?.client ?? row.client;
        return client && notStopped(client) ? [unmeasuredName(client)] : [];
      });
    return [...new Set(names)];
  };

  function List(list: { pool: Pool; label: string }) {
    const [candidate, setCandidate] = createSignal("");
    const ids = () => plan()[list.pool].map((row) => row.account_id);
    return (
      <section class="account-plan-list" aria-label={list.label}>
        <h5>{list.label}</h5>
        <Show when={list.pool === "overflow"}>
          <p class="muted">{text.overflowHint}</p>
        </Show>
        <Show when={ids().length === 0}>
          <p class="muted">{text.empty}</p>
        </Show>
        <ol>
          <For each={ids()}>
            {(id, index) => {
              const primary = () =>
                plan().allowed.find((row) => row.account_id === id);
              const overflow = () =>
                plan().overflow.find((row) => row.account_id === id);
              const client = () =>
                account(id)?.client ?? primary()?.client ?? overflow()?.client;
              const hasFiveHourWindow = () =>
                account(id)?.limits?.windows.some(
                  (window) =>
                    window.window_minutes === 300 ||
                    (window.window_minutes === null &&
                      window.name === "five_hour"),
                );
              const held = () => {
                const kind = client();
                return kind
                  ? {
                      client: kind,
                      kind: account(id)?.kind ?? ("subscription" as const),
                    }
                  : undefined;
              };
              const zeroNote = () => {
                const row = primary();
                const one = held();
                return one &&
                  (row?.limit_share_percent === 0 ||
                    row?.five_hour_share_percent === 0)
                  ? zeroLimitNote([one])
                  : null;
              };
              const projected = () => status(id);
              const reason = () => rowStatus(id, projected());
              const editing = () => !!draft() && !action.running();
              const remove = () =>
                change((current) => ({
                  ...current,
                  [list.pool]: current[list.pool].filter(
                    (row) => row.account_id !== id,
                  ),
                }));
              return (
                <li
                  class="account-plan-row"
                  data-account-id={id}
                  onDragOver={(event) => {
                    if (editing() && drag()?.pool === list.pool)
                      event.preventDefault();
                  }}
                  onDrop={(event) => {
                    const from = drag();
                    if (!editing() || from?.pool !== list.pool) return;
                    event.preventDefault();
                    move(list.pool, from.id, index());
                    setDrag(undefined);
                  }}
                >
                  <div class="account-plan-row-head">
                    <Show when={editing()}>
                      <span
                        class="account-plan-grip"
                        draggable="true"
                        aria-label={text.drag}
                        title={text.drag}
                        onDragStart={(event) => {
                          event.dataTransfer?.setData("text/plain", id);
                          setDrag({ pool: list.pool, id });
                        }}
                        onDragEnd={() => setDrag(undefined)}
                      >
                        ⠿
                      </span>
                    </Show>
                    <strong>
                      <Show when={client()} fallback={accountName(id)}>
                        {(kind) => (
                          <ClientName client={kind()}>
                            {accountName(id)}
                          </ClientName>
                        )}
                      </Show>
                    </strong>
                    <Show when={preview.result()?.active?.account_id === id}>
                      <span class="ov-badge">{text.current}</span>
                    </Show>
                    <Show when={preview.result()?.next?.account_id === id}>
                      <span class="ov-badge">{text.next}</span>
                    </Show>
                    <Show when={editing()}>
                      <div class="account-plan-actions">
                        <button
                          type="button"
                          class="icon-button quiet"
                          data-move="-1"
                          aria-label={text.up}
                          title={text.up}
                          disabled={index() === 0}
                          onClick={() => move(list.pool, id, index() - 1)}
                        >
                          <ChevronDown />
                        </button>
                        <button
                          type="button"
                          class="icon-button quiet"
                          aria-label={text.down}
                          title={text.down}
                          disabled={index() === ids().length - 1}
                          onClick={() => move(list.pool, id, index() + 1)}
                        >
                          <ChevronDown />
                        </button>
                        <button
                          type="button"
                          class="icon-button quiet"
                          aria-label={text.remove}
                          title={text.remove}
                          onClick={remove}
                        >
                          <TrashIcon />
                        </button>
                      </div>
                      <MoreMenu
                        class="account-plan-menu"
                        label={`${text.actions} · ${accountName(id)}`}
                      >
                        <button
                          type="button"
                          disabled={index() === 0}
                          onClick={() => move(list.pool, id, index() - 1)}
                        >
                          {text.up}
                        </button>
                        <button
                          type="button"
                          disabled={index() === ids().length - 1}
                          onClick={() => move(list.pool, id, index() + 1)}
                        >
                          {text.down}
                        </button>
                        <button type="button" onClick={remove}>
                          {text.remove}
                        </button>
                      </MoreMenu>
                    </Show>
                  </div>
                  <Show when={reason()}>
                    {(why) => <p class="muted">{why()}</p>}
                  </Show>
                  <Show
                    when={rowNote(held(), [
                      primary()?.limit_share_percent,
                      primary()?.five_hour_share_percent,
                    ])}
                  >
                    {(note) => <p class="muted">{note()}</p>}
                  </Show>
                  <Show when={zeroNote()}>
                    {(note) => <p class="muted">{note()}</p>}
                  </Show>
                  <Show when={primary()}>
                    {(row) => (
                      <>
                        <Show
                          when={draft()}
                          fallback={
                            <p>
                              {text.weekly} ·{" "}
                              {formatPercent(row().limit_share_percent)}
                            </p>
                          }
                        >
                          <PercentField
                            label={text.weekly}
                            value={row().limit_share_percent}
                            disabled={action.running()}
                            change={(value) =>
                              patchPrimary(id, "limit_share_percent", value)
                            }
                          />
                        </Show>
                        <For
                          each={projected()?.gates.filter(
                            (gate) =>
                              gate.kind === "project_share" &&
                              !notCounted(gate),
                          )}
                        >
                          {(gate) => <PlanGate value={gate} />}
                        </For>
                        <Show
                          when={
                            hasFiveHourWindow() ||
                            row().five_hour_share_percent !== null
                          }
                        >
                          <details>
                            <summary>{text.advanced}</summary>
                            <Show
                              when={draft() && hasFiveHourWindow()}
                              fallback={
                                <p>
                                  {text.short} ·{" "}
                                  {formatPercent(row().five_hour_share_percent)}
                                </p>
                              }
                            >
                              <PercentField
                                label={text.short}
                                value={row().five_hour_share_percent}
                                disabled={action.running()}
                                change={(value) =>
                                  patchPrimary(
                                    id,
                                    "five_hour_share_percent",
                                    value,
                                  )
                                }
                              />
                            </Show>
                            <For
                              each={projected()?.gates.filter(
                                (gate) =>
                                  gate.kind === "five_hour_share" &&
                                  !notCounted(gate),
                              )}
                            >
                              {(gate) => <PlanGate value={gate} />}
                            </For>
                          </details>
                        </Show>
                      </>
                    )}
                  </Show>
                  <Show when={overflow()}>
                    {(row) => (
                      <>
                        <Show
                          when={draft()}
                          fallback={
                            <p>
                              {text.maximum} ·{" "}
                              {formatPercent(
                                row().maximum?.max_percent ?? null,
                              )}
                              {row().maximum &&
                                ` · ${windowOptions(id, row().maximum?.window).find((option) => option.value === row().maximum?.window)?.label}`}
                            </p>
                          }
                        >
                          <PercentField
                            label={text.maximum}
                            value={row().maximum?.max_percent ?? null}
                            disabled={action.running()}
                            change={(value) =>
                              maximum(
                                id,
                                value === null
                                  ? null
                                  : {
                                      max_percent: value,
                                      window:
                                        row().maximum?.window ??
                                        (
                                          windowOptions(id).find(
                                            (option) =>
                                              option.value === "seven_day",
                                          ) ?? windowOptions(id)[0]
                                        )?.value ??
                                        "seven_day",
                                    },
                              )
                            }
                          />
                          <Show when={row().maximum}>
                            {(value) => (
                              <Dropdown
                                label={text.window}
                                value={value().window}
                                disabled={action.running()}
                                options={windowOptions(id, value().window)}
                                onChange={(window) =>
                                  maximum(id, { ...value(), window })
                                }
                              />
                            )}
                          </Show>
                        </Show>
                        <For
                          each={projected()?.gates.filter(
                            (gate) =>
                              gate.kind === "overflow_maximum" &&
                              !notCounted(gate),
                          )}
                        >
                          {(gate) => <PlanGate value={gate} />}
                        </For>
                        <Show
                          when={
                            limitLeavesOut([row().maximum?.max_percent]) &&
                            unmeasured(held()) &&
                            held()
                          }
                        >
                          {(one) => (
                            <p class="muted">
                              {strings.accounts.unmeasured.maximum(
                                unmeasuredName(one().client),
                              )}
                            </p>
                          )}
                        </Show>
                      </>
                    )}
                  </Show>
                </li>
              );
            }}
          </For>
        </ol>
        <Show when={draft() && ids().length < 64 && available().length > 0}>
          <div class="account-plan-add">
            <Dropdown
              id={list.pool === "allowed" ? primaryAccountChoice : undefined}
              label={text.account}
              value={candidate()}
              disabled={action.running()}
              options={[
                { value: "", label: text.choose, disabled: true },
                ...available(),
              ]}
              onChange={setCandidate}
            />
            <button
              type="button"
              class="quiet"
              disabled={!candidate() || action.running()}
              onClick={() => {
                add(list.pool, candidate());
                setCandidate("");
              }}
            >
              {list.pool === "allowed" ? text.add : text.addOverflow}
            </button>
          </div>
        </Show>
      </section>
    );
  }

  return (
    <>
      <section
        class="account-plan settings-section"
        id={projectId() ? "project-account-plan" : undefined}
        aria-labelledby={title}
      >
        <h4 id={title}>{projectId() ? text.title : text.template}</h4>
        <Show when={!projectId()}>
          <p class="muted">{text.templateHint}</p>
        </Show>
        <Show when={loadError()}>
          {(error) => (
            <div>
              <ErrorMessage error={error()} plain texts={planReadRefusal} />
              <button type="button" class="quiet" onClick={reload}>
                {text.reload}
              </button>
            </div>
          )}
        </Show>
        <Show
          when={
            retrying() &&
            (saved() || loadError()) &&
            props.core.connection().state === "live"
          }
        >
          <p class="muted" role="status">
            {text.retrying}
          </p>
        </Show>
        <Show
          when={saved()}
          fallback={
            <Show when={!loadError()}>
              <p role="status">
                {props.core.connection().state === "live"
                  ? retrying()
                    ? text.retrying
                    : text.loading
                  : strings.handover.disconnected}
              </p>
            </Show>
          }
        >
          {(value) => (
            <form class="account-plan-form" onSubmit={save}>
              <Show when={value().mode === "legacy"}>
                <p class="muted">{text.legacy}</p>
              </Show>
              <Show
                when={
                  projectId() &&
                  !draft() &&
                  projectPlanHasNoAccounts(value(), props.actions.list())
                }
              >
                <div class="accounts-warning">
                  <p>{emptyProjectPlanText()}</p>
                  <button
                    type="button"
                    class="quiet"
                    disabled={readAfterConflict()}
                    onClick={startAddingAccount}
                  >
                    {text.addFromEmpty}
                  </button>
                </div>
              </Show>
              <Show
                when={
                  (value().mode === "managed" || !!value().plan || !!draft()) &&
                  (!draft() || draft()?.plan !== null) &&
                  (value().mode !== "legacy" || !!draft())
                }
                fallback={
                  <Show when={value().mode === "template"}>
                    <p>{text.unset}</p>
                  </Show>
                }
              >
                <label class="account-plan-switch">
                  <input
                    type="checkbox"
                    checked={plan().auto_move}
                    disabled={!draft() || action.running()}
                    onChange={(event) => {
                      const auto_move = event.currentTarget.checked;
                      change((current) => ({ ...current, auto_move }));
                    }}
                  />
                  {text.automatic}
                </label>
                <Show when={clients().size > 1}>
                  <p class="muted">{text.handover}</p>
                  <Show when={clients().has("claude_code")}>
                    <p class="muted">{text.staysWithClient}</p>
                  </Show>
                </Show>
                <List pool="allowed" label={text.primary} />
                <List pool="overflow" label={text.overflow} />
                <For each={removedRunning()}>
                  {(name) => (
                    <p class="muted" role="status">
                      {strings.accounts.unmeasured.removed(name)}
                    </p>
                  )}
                </For>
                <Show when={projectId()}>
                  <details class="account-plan-preview">
                    <summary>{text.advanced}</summary>
                    <p class="muted">{text.ranking}</p>
                    <Show
                      when={roles().length}
                      fallback={<p>{text.noRoles}</p>}
                    >
                      <Dropdown
                        label={text.preview}
                        value={roleId() ?? ""}
                        options={roles().map((item) => ({
                          value: item.id,
                          label: roleTitle(item.title),
                        }))}
                        onChange={setRole}
                      />
                      <AccountPlanStatus
                        preview={preview}
                        name={accountName}
                        role={roleTitle(
                          roles().find((item) => item.id === roleId())?.title ??
                            "",
                        )}
                      />
                    </Show>
                  </details>
                </Show>
              </Show>
              <div class="account-plan-footer">
                <Show
                  when={draft()}
                  fallback={
                    <button
                      type="button"
                      class="quiet"
                      disabled={readAfterConflict()}
                      onClick={startEdit}
                    >
                      {value().mode === "legacy" ? text.adopt : text.edit}
                    </button>
                  }
                >
                  <button
                    type="submit"
                    class="ov-button"
                    aria-describedby={emptyDraft() ? emptySaveHint : undefined}
                    disabled={
                      emptyDraft() ||
                      action.running() ||
                      !!conflict() ||
                      !!loadError()
                    }
                  >
                    {text.save}
                  </button>
                  <button
                    type="button"
                    class="quiet"
                    disabled={action.running()}
                    onClick={cancel}
                  >
                    {text.cancel}
                  </button>
                  <Show when={!projectId() && value().plan && draft()?.plan}>
                    <button
                      type="button"
                      class="quiet"
                      disabled={action.running()}
                      onClick={() =>
                        setDraft(
                          (current) => current && { ...current, plan: null },
                        )
                      }
                    >
                      {text.clear}
                    </button>
                  </Show>
                </Show>
              </div>
              <Show when={emptyDraft()}>
                <p id={emptySaveHint} class="muted">
                  {text.emptySave}
                </p>
              </Show>
              <Show when={conflict()}>
                <p class="press-answer" role="alert" ref={answer.place}>
                  {text.conflict}
                </p>
                <button type="button" class="quiet" onClick={cancel}>
                  {text.reload}
                </button>
              </Show>
              <Show when={!conflict() && action.error()}>
                {(error) => (
                  <ErrorMessage error={error()} plain place={answer.place} />
                )}
              </Show>
            </form>
          )}
        </Show>
      </section>
      <Show when={saved()?.mode === "legacy" && !draft()}>
        {props.legacy?.()}
      </Show>
    </>
  );
}

function formatPercent(value: number | null) {
  return value === null ? text.unlimited : strings.percentOf(value);
}
