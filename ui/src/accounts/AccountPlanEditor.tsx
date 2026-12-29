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
  useContext,
} from "solid-js";
import { ErrorMessage, createAction, createAnswerView } from "../core/parts";
import { sameStamp } from "../data/kept";
import type { AccountActions, CoreActions } from "../data/projects-source";
import { cutShort } from "../data/start-reason";
import { CoreError } from "../ipc/client";
import type {
  Common_AccountPlanLimits as Limits,
  Common_AccountProjectSettings as OldSettings,
  Common_account_plan_result as Saved,
  Pick_hold as Hold,
} from "../ipc/wire.generated";
import { runningAccounts } from "../overview/limit-rings";
import { namesByAccount, workingAgents } from "../overview/working-agents";
import { strings } from "../strings";
import { createPacer, LIMITS_MS } from "../usage/refresh";
import { UsageSourceContext } from "../usage/usage-source";
import {
  accountsOf,
  automaticCount,
  changed,
  choiceOf,
  chosenIds,
  endedLimits,
  leaving,
  moved,
  outsideBefore,
  planOf,
  rowOrder,
  samePlan,
  toggled,
  chargesLine,
  withAll,
  type AccountChoice,
} from "./account-choice";
import { AccountChoiceRow } from "./AccountChoiceRow";
import {
  PLAN_RETRY_MS,
  SLOW_CHECK_MS,
  planReadRefusal,
  usePlanPreview,
} from "./AccountPlanStatus";
import {
  emptyProjectPlanText,
  projectPlanHasNoAccounts,
} from "./empty-project-plan";
import { ExtraChargesDialog } from "./ExtraCharges";
import { lastNoWithoutCurrentAnswer, moveChargeCheck } from "./extra-charges";
import { unmeasured, unmeasuredName } from "./unmeasured";

const text = strings.accounts.plan;
const words = strings.accounts.choice;
/** More rows than this fold behind «Показать все» where the list is only to read. */
const foldFrom = 4;
const idleShown = 3;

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

function planSaveConflict(error: unknown): boolean {
  return (
    error instanceof CoreError &&
    (error.code === "conflict" ||
      error.payload.details.reason === "project_threshold_settings")
  );
}

interface Draft {
  revision: number;
  choice: AccountChoice;
  /** It differs from what was saved when it was last edited. */
  changed: boolean;
}

/** «На каких аккаунтах работает проект», and the same choice for new projects. */
export function AccountPlanEditor(props: {
  core: CoreActions;
  actions: AccountActions;
  /** Absent for new projects. */
  projectId?: string;
}) {
  const title = createUniqueId();
  const modeName = createUniqueId();
  const listId = createUniqueId();
  const nobodyId = createUniqueId();
  let section: HTMLElement | undefined;
  onSettled(() => {
    if (props.projectId && location.hash === "#project-account-plan")
      document.getElementById("project-account-plan")?.scrollIntoView();
  });
  const action = createAction(props.core);
  const answer = createAnswerView(action.error, action.running);
  const [saved, setSaved] = createSignal<Saved>();
  /** The settings of before this choice, for a project that has none; null: this core has none. */
  const [old, setOld] = createSignal<OldSettings | null>();
  const [holds, setHolds] = createSignal<readonly Hold[]>([]);
  const [draft, setDraft] = createSignal<Draft>();
  const [note, setNote] = createSignal<string>();
  const [loadError, setLoadError] = createSignal<CoreError>();
  const [retrying, setRetrying] = createSignal(false);
  const [readAfterConflict, setReadAfterConflict] = createSignal(false);
  const [limitOpen, setLimitOpen] = createSignal<string>();
  const [all, setAll] = createSignal(false);
  const [declinedCopyAccounts, setDeclinedCopyAccounts] =
    createSignal<string>();
  const [asking, setAsking] = createSignal<{ accountId?: string }>();
  let chargesOpener: HTMLButtonElement | undefined;
  const [drag, setDrag] = createSignal<string>();

  const projectId = () => props.projectId;
  const accounts = () => props.actions.list();
  const policyAvailable = () => props.actions.limitPolicy?.available() ?? false;
  const accountById = (id: string) => accounts().find((row) => row.id === id);
  const read = () => (projectId() ? text : text.forNew);
  /** A refusal without words of its own says nothing beside the line that the read repeats. */
  const shownError = () => {
    const error = loadError();
    if (!error || !retrying()) return error;
    const { code, details } = error.payload;
    return planReadRefusal(code, details, read()) === read().readRefused
      ? undefined
      : error;
  };
  const legacy = () => saved()?.mode === "legacy";
  /** The accounts that the project had chosen before there was this choice, in their order. */
  const oldList = createMemo(
    () =>
      (legacy() ? (old()?.allowed ?? []) : [])
        .map((row) => row.account_id)
        .filter((id) => accountById(id)),
    { equals: sameStamp },
  );
  const base = createMemo(() => {
    // For a project without a choice the core answers with its old list as a plan.
    const plan = legacy() ? null : (saved()?.plan ?? null);
    const choice = choiceOf(plan, accounts(), oldList());
    // A core that does not know «all» has only the list.
    return choice.all && !props.actions.planAllAvailable()
      ? { ...choice, all: false }
      : choice;
  });
  const dirty = () => !!draft()?.changed;
  const choice = () => {
    const edited = draft();
    if (!edited || (!edited.changed && edited.revision !== saved()?.revision))
      return base();
    return policyAvailable() && projectId()
      ? { ...edited.choice, autoMove: saved()?.plan?.auto_move ?? false }
      : edited.choice;
  };
  /** Before any choice was made: the page says how it is now. */
  const now = () => legacy() && !dirty();
  const choosing = () => !now() && !choice().all;
  const oldLimit = () => old()?.limit_share_percent ?? null;
  /** The old limit stood on what is measured. */
  const limitFor = (id: string) => {
    const account = accountById(id);
    return legacy() && account?.kind === "subscription" && !unmeasured(account)
      ? oldLimit()
      : null;
  };

  /** The answer to a save was lost, and the plan read anew is the one that was sent. */
  const arrived = () => {
    const edited = draft();
    const value = saved();
    return (
      !!edited?.changed &&
      !!value &&
      value.mode !== "legacy" &&
      value.revision !== edited.revision &&
      samePlan(choice(), base(), accounts())
    );
  };
  const conflict = () =>
    !arrived() &&
    ((dirty() && saved()?.revision !== draft()?.revision) ||
      planSaveConflict(action.error()));
  const nobody = () =>
    dirty() && !choice().all && chosenIds(choice(), accounts()).length === 0;
  const locked = () =>
    action.running() || readAfterConflict() || !!loadError() || !!conflict();
  const copyAccounts = createMemo(() => {
    const scope = saved()?.claude_copy_accounts;
    if (!scope || !projectId()) return [];
    if (!dirty()) return scope.eligible;
    const available = accounts().filter(
      ({ client, kind }) => client === "claude_code" && kind === "subscription",
    );
    const chosen = new Set(chosenIds(choice(), accounts()));
    return available
      .map(({ id }) => id)
      .filter((id) => choice().all || chosen.has(id))
      .sort();
  });
  const copyLabels = () =>
    copyAccounts().flatMap((id) => {
      const account = accountById(id);
      return account ? [account.label] : [];
    });
  const copyScope = () => JSON.stringify([projectId(), copyAccounts()]);
  const copyApproved = () =>
    copyAccounts().every((id) =>
      saved()?.claude_copy_accounts?.approved.includes(id),
    );
  const canWithdrawCopy = () =>
    Boolean(saved()?.claude_copy_accounts?.approved.length);
  const copyPossible = () => {
    const scope = saved()?.claude_copy_accounts;
    return Boolean(
      scope?.ask ||
      (scope &&
        dirty() &&
        copyAccounts().length > 1 &&
        copyAccounts().some((id) => !scope.eligible.includes(id))),
    );
  };
  const askAboutCopy = () =>
    (dirty() ? choice().autoMove : saved()?.plan?.auto_move) &&
    copyPossible() &&
    copyAccounts().length > 0 &&
    copyLabels().length === copyAccounts().length &&
    !copyApproved() &&
    copyScope() !== declinedCopyAccounts();

  const usage = useContext(UsageSourceContext);
  const watch = usage.watchLimits(() => {
    const project = projectId();
    return project ? { projectId: project, reads: "all" } : null;
  });
  const readings = () => watch.result()?.accounts ?? [];
  const limitsOf = (id: string) =>
    readings().find(({ account_id }) => account_id === id);
  const terminals = () => {
    const project = projectId();
    return project ? props.core.terminals(project) : [];
  };
  const agents = createMemo(() => {
    const project = projectId();
    const result = watch.result();
    if (!project) return [];
    return workingAgents({
      terminals: terminals(),
      roles: props.core.liveRoles?.(project) ?? [],
      ...(result
        ? {
            running: runningAccounts(readings(), {
              projectId: project,
              terminals: terminals(),
            }),
          }
        : {}),
    });
  });
  const working = createMemo(() => namesByAccount(agents()));
  const heldUntil = (id: string) =>
    holds().find(
      (hold) =>
        hold.account_id === id &&
        !hold.lifted &&
        Date.parse(hold.until) > Date.now(),
    )?.until;

  const sent = createMemo(
    () => (dirty() && !nobody() ? planOf(choice(), accounts()) : undefined),
    { equals: (a, b) => JSON.stringify(a) === JSON.stringify(b) },
  );
  const moveRole = () =>
    saved() && !legacy() && choice().autoMove
      ? agents().find(({ roleId }) => roleId)?.roleId
      : undefined;
  const preview = usePlanPreview({
    actions: () => (sent() || moveRole() ? props.actions : null),
    projectId,
    roleId: () => moveRole() ?? saved()?.roles[0]?.id,
    plan: sent,
    version: () => [
      saved(),
      accounts(),
      ...(props.core.liveRoles?.(projectId() ?? "") ?? []),
      props.core.terminalClient(),
    ],
  });
  const automatic = usePlanPreview({
    actions: () => (saved() && !now() && !nobody() ? props.actions : null),
    projectId,
    roleId: () => undefined,
    automaticAccounts: true,
    plan: sent,
    version: () => [
      saved(),
      accounts(),
      readings(),
      props.actions.shownConnection(),
      props.actions.catalogueVersions?.(),
    ],
  });
  const automaticAccounts = () => automatic.result()?.automatic_accounts;
  const status = (id: string) =>
    (dirty() ? preview.result()?.limits : saved()?.limits)?.find(
      (row) => row.account_id === id,
    );
  /** The core is asked about the draft and has not answered. A refusal is an answer too. */
  const awaited = () =>
    !!sent() && !!saved()?.roles[0] && !preview.result() && !preview.error();
  // The account's own ceiling and sign-in do not change with the draft: they stand while the answer
  // about the same accounts is awaited, so the lines under them keep their places.
  const lastLimits = createMemo<
    | { accounts: ReturnType<typeof accounts>; rows: readonly Limits[] }
    | undefined
  >((previous) => {
    const now = accounts();
    const rows = dirty() ? preview.result()?.limits : saved()?.limits;
    if (rows) return { accounts: now, rows };
    return awaited() && previous?.accounts === now ? previous : undefined;
  });
  const known = (id: string) =>
    lastLimits()?.rows.find((row) => row.account_id === id);
  // The lines of an older answer go with the edit, and the rows keep their height until the new one.
  const rowElements = () =>
    section?.querySelectorAll<HTMLElement>("li[data-account]") ?? [];
  const holdRows = () => {
    const heights = [...rowElements()].map(
      (element) => [element, element.getBoundingClientRect().height] as const,
    );
    for (const [element, height] of heights)
      element.style.minBlockSize = height > 0 ? `${height}px` : "";
  };
  createEffect(
    () => [draft(), awaited()] as const,
    ([, waits]) => {
      if (waits) return;
      for (const element of rowElements()) element.style.minBlockSize = "";
    },
  );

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
    // The row is only without its line where the holds cannot be read.
    if (project)
      client.request("pick.hold.list", {}).then(
        (reply) => {
          if (wanted()) setHolds(reply.holds ?? []);
        },
        () => undefined,
      );
    try {
      const value = await actions.getPlan(project);
      const settings =
        value.mode === "legacy" && project
          ? await actions.getProject(project).then(
              (reply) => reply.settings,
              (error: unknown) => {
                if (
                  error instanceof CoreError &&
                  error.payload.retryable === false
                )
                  return null;
                throw error;
              },
            )
          : null;
      if (!wanted()) return;
      setOld(settings);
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
        setOld(undefined);
        setHolds([]);
        drop();
        setNote(undefined);
        setAll(false);
        setReadAfterConflict(false);
      }
      setLoadError(undefined);
      setRetrying(false);
      reload();
    } else {
      pacer.poke();
    }
  });
  // A reset changes the rings by the clock alone, with no event: the lines under them, which the
  // core answers with the plan, are read again with them. Else a row says that a limit is used up
  // beside a ring that has room.
  createEffect(
    () => watch.result()?.as_of,
    (readAt, before) => {
      if (before && readAt && before !== readAt) pacer.poke();
    },
  );
  onCleanup(() => {
    active = false;
    clearTimeout(retry);
    pacer.stop();
  });

  // Who keeps an account outside the choice is known to the core alone.
  const [named, setNamed] = createSignal<Readonly<Record<string, boolean>>>({});
  const before = createMemo(
    () =>
      new Set(
        accountsOf(
          legacy() ? { ...base(), all: true } : base(),
          accounts(),
        ).map(({ id }) => id),
      ),
  );
  const unsure = createMemo(
    () =>
      dirty() ? outsideBefore(choice(), before(), accounts(), agents()) : [],
    { equals: sameStamp },
  );
  const asked = new Set<string>();
  createEffect(unsure, (roles) => {
    const project = untrack(projectId);
    if (roles.length === 0) {
      asked.clear();
      setNamed({});
      return;
    }
    if (!project) return;
    for (const role_id of roles) {
      if (asked.has(role_id)) continue;
      asked.add(role_id);
      const know = (kept: boolean) => {
        if (active && asked.has(role_id))
          setNamed((known) => ({ ...known, [role_id]: kept }));
      };
      untrack(() => props.actions)
        .previewPlan({ project_id: project, role_id })
        .then(
          (reply) => know(reply.active?.chosen_by === "person"),
          () => know(false),
        );
    }
  });
  /** Until the core has answered for each of them, who leaves is not said in part. */
  const allNamed = () =>
    unsure().every((roleId) => named()[roleId] !== undefined);
  /** Said only when the answer is late: most come at once, and a line that flashes tells nothing. */
  const [slowCheck, setSlowCheck] = createSignal(false);
  createEffect(
    () => (!!sent() && preview.loading() && !preview.result()) || !allNamed(),
    (waits) => {
      setSlowCheck(false);
      if (!waits) return;
      const timer = setTimeout(() => setSlowCheck(true), SLOW_CHECK_MS);
      return () => clearTimeout(timer);
    },
  );
  const leaves = createMemo(() =>
    leaving(
      choice(),
      before(),
      accounts(),
      dirty() && allNamed() ? agents() : [],
      (roleId) => named()[roleId] ?? false,
      (accountId) => !!heldUntil(accountId),
    ),
  );
  /** «На всех» has no limits of its own, so those of now end with the save. */
  const lostLimits = () => {
    if (!dirty() || !choice().all) return null;
    const lost = legacy()
      ? oldLimit()
      : base().all
        ? null
        : endedLimits(base());
    if (lost === null) return null;
    return lost === "several" ? words.limitsEnd : words.limitEnds(lost);
  };

  function edit(update: (choice: AccountChoice) => AccountChoice) {
    const value = saved();
    if (!value || locked()) return;
    action.clear();
    setNote(undefined);
    const held = draft();
    const next = update(choice());
    holdRows();
    setDraft({
      revision: held?.changed ? held.revision : value.revision,
      choice: next,
      changed: value.mode === "legacy" || !samePlan(next, base(), accounts()),
    });
  }
  function drop() {
    setDraft(undefined);
    setLimitOpen(undefined);
    setDrag(undefined);
    action.clear();
  }
  const setMode = (to: boolean) => {
    const listed = oldList();
    const first = [
      ...listed,
      ...accounts()
        .map(({ id }) => id)
        .filter((id) => working().has(id) && !listed.includes(id)),
    ];
    setLimitOpen(undefined);
    edit((held) =>
      withAll(held, to, accounts(), first, (id) => ({
        week: limitFor(id),
        spendCap:
          old()?.allowed.find((row) => row.account_id === id)?.spend_cap ??
          null,
      })),
    );
  };
  /** The button that was pressed is gone, so the focus goes to what it opened. */
  const start = (to: boolean) => {
    setMode(to);
    queueMicrotask(() =>
      section
        ?.querySelector<HTMLElement>(
          "input[type=radio]:checked, .account-choice-tick input",
        )
        ?.focus({ preventScroll: true }),
    );
  };
  function cancel() {
    const refresh = conflict();
    drop();
    if (refresh) {
      setReadAfterConflict(true);
      reload();
    }
  }
  const savedNote = (value: Saved) =>
    value.plan?.accounts === "all" && projectId()
      ? words.savedAll
      : words.saved;
  createEffect(
    () => arrived() && !action.running(),
    (done) => {
      const value = untrack(saved);
      if (!done || !value) return;
      drop();
      setNote(savedNote(value));
    },
  );

  function save(event: SubmitEvent) {
    event.preventDefault();
    saveChoice();
  }

  function saveChoice(approval?: string[]) {
    const edited = draft();
    const current = saved();
    if (
      !current ||
      (!edited?.changed && approval === undefined) ||
      nobody() ||
      locked()
    )
      return;
    const project = projectId();
    const scope = copyScope();
    void action.run(async () => {
      const result = await props.actions.savePlan({
        ...(project ? { project_id: project } : {}),
        revision: edited?.changed ? edited.revision : current.revision,
        plan: edited?.changed ? planOf(edited.choice, accounts()) : null,
        ...(approval === undefined ? {} : { claude_copy_accounts: approval }),
      });
      if (projectId() !== project) return;
      if (approval !== undefined) {
        setDeclinedCopyAccounts(approval.length === 0 ? scope : undefined);
      }
      setSaved(result);
      setDraft(undefined);
      setLimitOpen(undefined);
      setNote(savedNote(result));
    });
  }

  /** «All» has the core's own order; the order of the ticks waits for the other answer. */
  const order = createMemo(
    () => rowOrder(choice().all && !now() ? [] : choice().order, accounts()),
    { equals: sameStamp },
  );
  const isSubscription = (id: string) =>
    accountById(id)?.kind === "subscription";
  const rows = createMemo(
    () => (choosing() ? order() : order().filter(isSubscription)),
    { equals: sameStamp },
  );
  const keys = createMemo(
    () => (choosing() ? [] : order().filter((id) => !isSubscription(id))),
    { equals: sameStamp },
  );
  const needed = (id: string) => {
    const state = accountById(id)?.sign_in.state;
    return (
      working().has(id) ||
      (now() && oldList().includes(id)) ||
      !!heldUntil(id) ||
      state === "signed_out" ||
      state === "expired"
    );
  };
  const folds = () => !choosing() && rows().length > foldFrom;
  /** Those that work or need the person stand first; the rest keep their order. */
  const listed = createMemo(
    () => {
      if (!folds()) return rows();
      return [...rows().filter(needed), ...rows().filter((id) => !needed(id))];
    },
    { equals: sameStamp },
  );
  const shownCount = () => rows().filter(needed).length || idleShown;
  /** The ticked neighbour of the same part, up or down. */
  const neighbour = (id: string, step: -1 | 1) => {
    const row = choice().chosen[id];
    if (!row) return undefined;
    const same = chosenIds(choice(), accounts()).filter(
      (one) => choice().chosen[one]!.spare === row.spare,
    );
    return same[same.indexOf(id) + step];
  };
  const move = (id: string, target: string | undefined) =>
    target && target !== id
      ? () => edit((held) => moved(held, id, target, accounts()))
      : undefined;
  const rowOf = (target: EventTarget | null) =>
    target instanceof Element
      ? (target.closest<HTMLElement>("li[data-account]")?.dataset.account ??
        undefined)
      : undefined;
  /** Where the dragged row may land. */
  const landing = (event: DragEvent) => {
    const from = drag();
    const to = rowOf(event.target);
    const chosen = choice().chosen;
    return from &&
      to &&
      !locked() &&
      chosen[to] &&
      chosen[to].spare === chosen[from]?.spare
      ? { from, to }
      : undefined;
  };

  const paused = () =>
    automaticAccounts()?.some(({ reason }) => reason === "project_paused");
  const few = () => {
    const rows = automaticAccounts();
    return rows && !paused()
      ? chargesLine(accounts(), rows, strings.accounts)
      : null;
  };
  const checkCharges = () =>
    automaticAccounts()?.some(({ charge_note }) => charge_note === "unchecked");
  const moveCheck = () =>
    choice().autoMove && !paused()
      ? moveChargeCheck(preview.result(), accounts())
      : undefined;
  const moveHint = () => {
    if (!choice().autoMove) return words.moveOff;
    if (paused()) return null;
    const rows = automaticAccounts();
    if (!rows) return null;
    const open = automaticCount(rows);
    if (open === null) return null;
    if (open > 1) return words.moveHint;
    if (rows.some(({ reason }) => reason === "limits_unknown")) return null;
    const hasDatedNo = rows.some(({ account_id }) => {
      const account = accountById(account_id);
      return account && lastNoWithoutCurrentAnswer(account);
    });
    return hasDatedNo ? words.nowhereWithDatedAnswer : words.nowhere;
  };
  /** Agents of an old list with two accounts move already, before there is a choice to save. */
  const movesNow = () =>
    legacy()
      ? oldList().length > 1 && !!old()?.auto_move
      : !!saved()?.plan?.auto_move;
  const staysWithClient = () => {
    const clients = new Set(
      accountsOf(choice(), accounts()).map(({ client }) => client),
    );
    return clients.size > 1 && clients.has("claude_code");
  };
  const failed = () =>
    conflict() || cutShort(action.error()) ? null : action.error();

  function Row(row: { id: string; hidden: boolean }) {
    watch.showAccounts?.(() =>
      row.hidden || !limitsOf(row.id) ? [] : [row.id],
    );
    return (
      <Show when={accountById(row.id)}>
        {(account) => (
          <AccountChoiceRow
            account={account()}
            projectId={projectId()}
            limits={limitsOf(row.id)}
            noReading={
              account().kind !== "subscription" ||
              unmeasured(account()) ||
              (!limitsOf(row.id) &&
                (!projectId() || !!watch.problem() || !!watch.result()))
            }
            reading={watch.reading(row.id)}
            readFailed={watch.readFailed(row.id)}
            visibleRefresh={watch.result()?.visible_refresh}
            working={working().get(row.id)}
            hidden={row.hidden}
            choosing={choosing()}
            chosen={choosing() ? choice().chosen[row.id] : undefined}
            now={now()}
            heldUntil={heldUntil(row.id)}
            status={status(row.id)}
            known={known(row.id)}
            automatic={automaticAccounts()?.find(
              ({ account_id }) => account_id === row.id,
            )}
            disabled={locked()}
            limitOpen={limitOpen() === row.id}
            onToggle={() => {
              if (limitOpen() === row.id) setLimitOpen(undefined);
              edit((held) => toggled(held, row.id, limitFor(row.id)));
            }}
            onChange={(part) => edit((held) => changed(held, row.id, part))}
            onLimit={(open) => setLimitOpen(open ? row.id : undefined)}
            up={move(row.id, neighbour(row.id, -1))}
            down={move(row.id, neighbour(row.id, 1))}
          />
        )}
      </Show>
    );
  }

  return (
    <section
      class="account-plan settings-section"
      id={projectId() ? "project-account-plan" : undefined}
      aria-labelledby={title}
      tabindex={-1}
      ref={(element) => (section = element)}
    >
      <h4 id={title}>{projectId() ? words.title : words.template}</h4>
      <Show when={shownError()}>
        {(error) => (
          <div>
            <ErrorMessage
              error={error()}
              plain
              texts={(code, details) => planReadRefusal(code, details, read())}
            />
            <button type="button" class="quiet" onClick={reload}>
              {text.reload}
            </button>
          </div>
        )}
      </Show>
      <Show
        when={
          retrying() &&
          (saved() || shownError()) &&
          props.core.connection().state === "live"
        }
      >
        <p class="muted" role="status">
          {read().retrying}
        </p>
      </Show>
      <Show
        when={saved()}
        fallback={
          <Show when={!shownError()}>
            <p role="status">
              {props.core.connection().state === "live"
                ? retrying()
                  ? read().retrying
                  : read().loading
                : strings.handover.disconnected}
            </p>
          </Show>
        }
      >
        {(value) => (
          <form class="account-plan-form" onSubmit={save}>
            <p class="muted">
              {projectId()
                ? now()
                  ? words.nowLead
                  : words.lead
                : words.templateLead}
            </p>
            <Show
              when={
                projectId() &&
                !dirty() &&
                !policyAvailable() &&
                projectPlanHasNoAccounts(value(), accounts())
              }
            >
              <p class="accounts-warning">{emptyProjectPlanText()}</p>
            </Show>
            <Show when={askAboutCopy() || canWithdrawCopy()}>
              <div class="account-choice-now">
                <Show
                  when={askAboutCopy()}
                  fallback={<p>{words.claudeCopyAllowed}</p>}
                >
                  <p>{words.claudeCopyAsk(copyLabels())}</p>
                </Show>
                <div class="account-choice-buttons">
                  <Show when={askAboutCopy()}>
                    <button
                      type="button"
                      class="ov-button primary"
                      disabled={locked() || nobody()}
                      onClick={() => saveChoice(copyAccounts())}
                    >
                      {words.claudeCopyAllow}
                    </button>
                  </Show>
                  <button
                    type="button"
                    class="ov-button quiet"
                    disabled={locked() || nobody()}
                    onClick={() => saveChoice([])}
                  >
                    {words.claudeCopyDecline}
                  </button>
                </div>
              </div>
            </Show>
            <Show
              when={!now()}
              fallback={
                <div class="account-choice-now">
                  <p>
                    {oldList().length > 0
                      ? words.nowListed(
                          oldList().map((id) => accountById(id)!.label),
                          movesNow(),
                        )
                      : words.now}
                  </p>
                  <Show when={oldLimit() !== null}>
                    <p>{words.nowLimit(oldLimit()!)}</p>
                  </Show>
                  <div class="account-choice-buttons">
                    <Show when={props.actions.planAllAvailable()}>
                      <button
                        type="button"
                        class="ov-button primary"
                        disabled={locked()}
                        onClick={() => start(true)}
                      >
                        {words.toAll}
                      </button>
                    </Show>
                    <button
                      type="button"
                      class="ov-button quiet"
                      disabled={locked()}
                      onClick={() => start(false)}
                    >
                      {words.toChosen}
                    </button>
                  </div>
                  <Show when={props.actions.planAllAvailable()}>
                    <p class="muted">{words.toAllNote}</p>
                  </Show>
                </div>
              }
            >
              <Show
                when={props.actions.planAllAvailable()}
                fallback={<p class="muted">{words.chosenHint}</p>}
              >
                <div
                  class="account-choice-modes"
                  role="radiogroup"
                  aria-labelledby={title}
                >
                  <For each={[true, false]}>
                    {(one) => (
                      <label class="account-choice-mode">
                        <input
                          type="radio"
                          name={modeName}
                          checked={choice().all === one}
                          disabled={locked()}
                          onChange={() => setMode(one)}
                        />
                        <span>
                          <span>{one ? words.all : words.chosen}</span>
                          <span class="muted">
                            {one ? words.allHint : words.chosenHint}
                          </span>
                          <Show when={one && projectId()}>
                            <span class="muted">{words.allAppliesNow}</span>
                          </Show>
                        </span>
                      </label>
                    )}
                  </For>
                </div>
              </Show>
              <Show when={projectId() && !policyAvailable()}>
                <label class="settings-switch">
                  <span class="settings-switch-text">
                    <span>{words.move}</span>
                    <Show when={dirty() && choice().autoMove && !movesNow()}>
                      <span class="muted">{words.moveUnsaved}</span>
                    </Show>
                    <Show when={moveCheck()?.line ?? moveHint()}>
                      {(hint) => <span class="muted">{hint()}</span>}
                    </Show>
                    <Show when={choice().autoMove && staysWithClient()}>
                      <span class="muted">{text.staysWithClient}</span>
                    </Show>
                  </span>
                  <input
                    type="checkbox"
                    role="switch"
                    checked={choice().autoMove}
                    disabled={locked()}
                    onChange={({ currentTarget }) => {
                      const autoMove = currentTarget.checked;
                      edit((held) => ({ ...held, autoMove }));
                    }}
                  />
                </label>
              </Show>
              <Show when={projectId() && policyAvailable() && !moveCheck()}>
                <Show when={moveHint()}>
                  {(hint) => <p class="muted">{hint()}</p>}
                </Show>
                <Show when={choice().autoMove && staysWithClient()}>
                  <p class="muted">{text.staysWithClient}</p>
                </Show>
              </Show>
              <Show when={few() || checkCharges() || moveCheck()}>
                <div
                  class={
                    checkCharges() || moveCheck()
                      ? "account-choice-few account-choice-check"
                      : "account-choice-few"
                  }
                >
                  <Show when={few()}>{(line) => <p>{line()}</p>}</Show>
                  <Show
                    when={
                      Boolean(projectId()) && policyAvailable() && moveCheck()
                    }
                  >
                    {(check) => <p>{check().line}</p>}
                  </Show>
                  <Show when={checkCharges() || moveCheck()}>
                    <Show when={!few() && !moveCheck()}>
                      <span class="account-choice-check-title">
                        {strings.accounts.extraCharges.title}
                      </span>
                    </Show>
                    <button
                      type="button"
                      class="ov-button"
                      aria-haspopup="dialog"
                      onClick={({ currentTarget }) => {
                        chargesOpener = currentTarget;
                        const check = moveCheck();
                        setAsking(check ? { accountId: check.accountId } : {});
                      }}
                    >
                      {strings.accounts.extraCharges.check}
                    </button>
                  </Show>
                </div>
              </Show>
            </Show>
            <Show when={projectId() || !choice().all}>
              <Show when={listed().length > 0}>
                <ul
                  class="ov-limit-list account-choice-list"
                  id={listId}
                  onDragStart={(event) => {
                    const id = rowOf(event.target);
                    if (!id || !choice().chosen[id] || locked()) return;
                    event.dataTransfer?.setData("text/plain", id);
                    setDrag(id);
                  }}
                  onDragOver={(event) => {
                    if (landing(event)) event.preventDefault();
                  }}
                  onDrop={(event) => {
                    const place = landing(event);
                    if (!place) return;
                    event.preventDefault();
                    setDrag(undefined);
                    move(place.from, place.to)?.();
                  }}
                  onDragEnd={() => setDrag(undefined)}
                >
                  <For each={listed()}>
                    {(id, index) => (
                      <Row
                        id={id}
                        hidden={folds() && !all() && index() >= shownCount()}
                      />
                    )}
                  </For>
                </ul>
              </Show>
              <Show when={folds()}>
                <button
                  type="button"
                  class="ov-button quiet ov-show-all"
                  aria-expanded={all() ? "true" : "false"}
                  aria-controls={listId}
                  onClick={() => setAll((shown) => !shown)}
                >
                  {all() ? words.showLess : words.showAll(rows().length)}
                </button>
              </Show>
              <Show when={!now()}>
                <p class="muted">{words.pick}</p>
              </Show>
              <Show when={keys().length > 0}>
                <h5>{words.keys}</h5>
                <ul class="ov-limit-list account-choice-list">
                  <For each={keys()}>
                    {(id) => <Row id={id} hidden={false} />}
                  </For>
                </ul>
              </Show>
            </Show>
            <Show when={dirty() || conflict() || action.error()}>
              <div class="account-choice-bar">
                <Show when={!conflict() && leaves().names.length > 0}>
                  <div class="account-choice-warning" role="status">
                    <strong>
                      {leaves().goOn
                        ? choice().all
                          ? words.movesAll(leaves().names)
                          : words.moves(leaves().names)
                        : words.stops(leaves().names)}
                    </strong>
                    <p>
                      {choice().all
                        ? words.keyLeft(leaves().accounts)
                        : words.unticked(leaves().accounts)}
                    </p>
                  </div>
                </Show>
                <Show when={!conflict()}>
                  <For each={leaves().unstopped}>
                    {(client) => (
                      <p role="status">
                        {words.unstopped(unmeasuredName(client))}
                      </p>
                    )}
                  </For>
                  <Show when={lostLimits()}>
                    {(line) => (
                      <p class="account-choice-warning" role="status">
                        {line()}
                      </p>
                    )}
                  </Show>
                  <Show when={slowCheck()}>
                    <p class="muted" role="status">
                      {text.checking}
                    </p>
                  </Show>
                  <Show when={preview.error()}>
                    {(error) => (
                      <ErrorMessage
                        error={error()}
                        plain
                        texts={planReadRefusal}
                      />
                    )}
                  </Show>
                </Show>
                <Show when={conflict()}>
                  <div
                    class="account-choice-warning press-answer"
                    role="alert"
                    ref={answer.place}
                  >
                    <p>{words.conflict}</p>
                    <button
                      type="button"
                      class="ov-button quiet"
                      onClick={cancel}
                    >
                      {words.showNew}
                    </button>
                  </div>
                </Show>
                <Show when={!conflict() && action.error()}>
                  {(error) => (
                    <ErrorMessage
                      error={error()}
                      plain
                      place={answer.place}
                      {...(failed() ? { note: words.failed } : {})}
                    />
                  )}
                </Show>
                <Show when={nobody()}>
                  <p id={nobodyId} class="muted">
                    {words.nobody}
                  </p>
                </Show>
                <Show when={dirty() && !conflict()}>
                  <div class="account-choice-buttons">
                    <button
                      type="submit"
                      class="ov-button primary"
                      aria-describedby={nobody() ? nobodyId : undefined}
                      disabled={nobody() || locked()}
                    >
                      {action.running()
                        ? words.saving
                        : failed()
                          ? words.again
                          : words.save}
                    </button>
                    <button
                      type="button"
                      class="ov-button quiet"
                      disabled={action.running()}
                      onClick={cancel}
                    >
                      {words.cancel}
                    </button>
                  </div>
                </Show>
              </div>
            </Show>
            <Show when={note()}>
              {(line) => (
                <p
                  role="status"
                  tabindex={-1}
                  ref={(element) =>
                    queueMicrotask(() => {
                      // «Сохранить» is gone with its bar, and the focus with it.
                      if (document.activeElement === document.body)
                        element.focus({ preventScroll: true });
                    })
                  }
                >
                  {line()}
                </p>
              )}
            </Show>
          </form>
        )}
      </Show>
      <Show when={asking()}>
        {(question) => (
          <ExtraChargesDialog
            actions={props.actions}
            accountId={question().accountId}
            unverifiedAntigravity={automaticAccounts()?.some(
              (row) =>
                (!question().accountId ||
                  row.account_id === question().accountId) &&
                row.charge_note === "payer_unseen" &&
                accounts().some(
                  (account) =>
                    account.id === row.account_id &&
                    account.client === "antigravity",
                ),
            )}
            onClose={() => {
              setAsking(undefined);
              onSettled(() =>
                (chargesOpener?.isConnected ? chargesOpener : section)?.focus({
                  preventScroll: true,
                }),
              );
            }}
          />
        )}
      </Show>
    </section>
  );
}
