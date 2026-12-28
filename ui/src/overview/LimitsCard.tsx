import {
  For,
  Show,
  createEffect,
  createMemo,
  createSignal,
  createUniqueId,
  onCleanup,
  untrack,
  useContext,
} from "solid-js";
import { usePlanRead } from "../accounts/AccountPlanStatus";
import {
  emptyProjectPlanText,
  planAccountIds,
  projectPlanHasNoAccounts,
} from "../accounts/empty-project-plan";
import { ProjectsSourceContext } from "../data/projects-source";
import type { Common_Terminal } from "../ipc/wire.generated";
import { ArrowRight } from "../shell/icons";
import { followInApp } from "../shell/section-list";
import { strings } from "../strings";
import { usageHref } from "../usage/address";
import { LIMITS_MS, needsSignIn, readsOnOpen } from "../usage/refresh";
import {
  UsageSourceContext,
  type LimitsAccount,
  type LimitsWatch,
} from "../usage/usage-source";
import { goesOnLine } from "./limit-move";
import { runningAccounts, worstFirst } from "./limit-rings";
import type { ModelsPlacement } from "./layout";
import {
  idlePreview,
  previewSpendRoom,
  watchModelsPlacement,
} from "./models-placement";
import { ProjectLimitRow, projectLimitWindows } from "./ProjectLimitRow";
import { Card, ListPreview, NoData, ShowAll } from "./parts";
import { namesByAccount, workingAgents } from "./working-agents";

const text = strings.overview.limits;
const usage = strings.usage;

const movesShown = 2;

export function LimitsCard(props: {
  projectId: string;
  /** The block is on screen: only then it asks and reads. */
  open: boolean;
  /** «Лимиты проекта» unless named otherwise, as under the roster. */
  title?: string;
  /**
   * All tabs of the project, for the sessions started by hand and the agents
   * that went on with another account.
   */
  terminals?: readonly Common_Terminal[];
  onModelsPlacement?: (projectId: string, place: ModelsPlacement) => void;
}) {
  const source = useContext(UsageSourceContext);
  const watch = source.watchLimits(() =>
    props.open ? { projectId: props.projectId, reads: "project" } : null,
  );
  const [all, setAll] = createSignal(false);
  const visit = createMemo(() => {
    const projectId = props.projectId;
    const open = props.open;
    // Stamp the cached answer before combining it with this visit's terminals.
    return {
      projectId,
      open,
      cached: open ? untrack(watch.result) : undefined,
    };
  });
  createEffect(visit, ({ open }) => {
    if (open) setAll(false);
  });
  const listId = createUniqueId();
  const core = useContext(ProjectsSourceContext).core;
  const actions = () => core?.accounts();
  const terminals = () =>
    props.terminals ?? core?.terminals(props.projectId) ?? [];
  const agents = () => ({ projectId: props.projectId, terminals: terminals() });
  const running = createMemo(() =>
    runningAccounts(watch.result()?.accounts ?? [], agents()),
  );
  const plan = usePlanRead({
    actions: () => actions() ?? null,
    projectId: () => (props.open ? props.projectId : undefined),
    version: () => core?.terminalClient(),
  });
  // A tab switch or a lost connection can clear the reader's scope. Keep the
  // last plan for this card while the same project is waiting for a new answer.
  const lastPlan = createMemo<
    | {
        projectId: string;
        result: NonNullable<ReturnType<typeof plan.result>>;
        empty: boolean;
      }
    | undefined
  >((previous) => {
    const projectId = props.projectId;
    const result = plan.result();
    if (result) {
      return {
        projectId,
        result,
        empty: projectPlanHasNoAccounts(result, actions()?.list() ?? []),
      };
    }
    if (
      previous?.projectId === projectId &&
      (!props.open || !core?.terminalClient() || plan.mode() === "loading")
    )
      return previous;
    return undefined;
  });
  const projectPlan = () => lastPlan()?.result;
  const [longPlanRead, setLongPlanRead] = createSignal(false);
  createEffect(
    () => [props.projectId, plan.mode()] as const,
    ([, mode]) => {
      setLongPlanRead(false);
      if (mode !== "loading") return;
      const timer = setTimeout(() => setLongPlanRead(true), LIMITS_MS);
      onCleanup(() => clearTimeout(timer));
    },
  );
  const pendingPlan = () => !projectPlan() && plan.mode() === "loading";
  const failedPlan = () => !projectPlan() && plan.mode() === "unknown";
  const emptyPlan = () => lastPlan()?.empty ?? false;
  const planAccounts = createMemo(() => {
    const current = projectPlan();
    if (current?.mode !== "managed") return null;
    return new Set(
      current.plan ? planAccountIds(current.plan, actions()?.list() ?? []) : [],
    );
  });
  const isPreferred = (account: LimitsAccount) =>
    account.place === "allowed" ||
    account.projects.some(
      ({ project_id, relations }) =>
        project_id === props.projectId && relations.includes("allowed"),
    );
  const preferred = createMemo(() =>
    (watch.result()?.accounts ?? []).some(isPreferred),
  );
  const defaultAccount = () => {
    if (!watch.result() || watch.problem() || preferred()) return false;
    const current = projectPlan();
    if (current) return current.mode === "legacy";
    const accountActions = actions();
    return Boolean(accountActions && !accountActions.planAvailable());
  };

  const workingNames = createMemo(() =>
    namesByAccount(
      workingAgents({
        terminals: terminals(),
        roles: core?.liveRoles?.(props.projectId) ?? [],
        running: running(),
      }),
    ),
  );
  const ordered = createMemo<{
    projectId: string;
    rows: LimitsAccount[];
    visit: ReturnType<typeof visit>;
    settled: boolean;
  } | null>((previous) => {
    const projectId = props.projectId;
    if (!props.open || (core && !core.terminalClient()))
      return previous?.projectId === projectId ? previous : null;
    const result = watch.result();
    if (!result) return null;
    const managed = planAccounts();
    const candidates = result.accounts.filter((account) => {
      if (account.home === "missing" || account.home === "not_a_directory")
        return false;
      if (running().has(account.account_id)) return true;
      if (pendingPlan() || failedPlan()) return false;
      if (managed) return managed.has(account.account_id);
      if (preferred())
        return (
          isPreferred(account) ||
          account.projects.some(
            ({ project_id, relations }) =>
              project_id === props.projectId && relations.includes("saved"),
          )
        );
      return true;
    });
    const working = running();
    const groups = (rows: LimitsAccount[]) => [
      ...rows.filter((row) => working.has(row.account_id)),
      ...rows.filter(
        (row) => !working.has(row.account_id) && !needsSignIn(row),
      ),
      ...rows.filter((row) => !working.has(row.account_id) && needsSignIn(row)),
    ];
    const opening = visit();
    if (
      previous?.projectId !== projectId ||
      previous.visit !== opening ||
      !previous.settled ||
      previous.rows.length === 0
    ) {
      return {
        projectId,
        rows: groups(worstFirst(candidates)),
        visit: opening,
        settled: result !== opening.cached,
      };
    }
    const remaining = new Map(candidates.map((row) => [row.account_id, row]));
    const rows = previous.rows.flatMap(({ account_id }) => {
      const row = remaining.get(account_id);
      remaining.delete(account_id);
      return row ? [row] : [];
    });
    return {
      ...previous,
      rows: groups([...rows, ...worstFirst([...remaining.values()])]),
    };
  });
  const accounts = () => ordered()?.rows ?? [];
  // The watch reads the project's own accounts on open (usage.md 2.6). One that
  // only a session started by hand brings here is read by the card, once.
  const asked = new Set<string>();
  createEffect(
    () =>
      props.open
        ? accounts().filter(
            (account) =>
              account.place === "other" &&
              running().has(account.account_id) &&
              readsOnOpen(account),
          )
        : null,
    (unread) => {
      if (!unread) {
        asked.clear();
        return;
      }
      for (const { account_id } of unread) {
        if (asked.has(account_id)) continue;
        asked.add(account_id);
        watch.read(account_id);
      }
    },
  );
  const activeCount = createMemo(
    () =>
      accounts().filter(({ account_id }) => running().has(account_id)).length,
  );
  const groupHistory = createMemo(() => {
    const idle = accounts().slice(activeCount());
    return (
      idle.length > 1 &&
      idle.every(
        (account) =>
          !account.projects.some(
            ({ project_id, relations }) =>
              project_id === props.projectId && relations.includes("used"),
          ),
      )
    );
  });
  const visibleCount = () =>
    activeCount() || Math.min(idlePreview, accounts().length);
  const expanded = () => all() && accounts().length > visibleCount();
  watch.showAccounts?.(() =>
    (expanded() ? accounts() : accounts().slice(0, visibleCount())).map(
      ({ account_id }) => account_id,
    ),
  );
  const quotaWindows = createMemo(() =>
    accounts().map((account) => projectLimitWindows(account).length),
  );
  const hasWindows = () =>
    quotaWindows()
      .slice(0, visibleCount())
      .some((windows) => windows > 0);
  // A full status-only preview stays short. A preview with two working quota
  // rows and an idle group has extra headings and controls, even when folded.
  const previewLayout = createMemo<
    | {
        projectId: string;
        short: boolean;
        allWorking: boolean;
      }
    | undefined
  >((previous) => {
    const projectId = props.projectId;
    const last = previous?.projectId === projectId ? previous : undefined;
    const result = watch.result();
    if (
      !result ||
      watch.problem() ||
      pendingPlan() ||
      failedPlan() ||
      (last && result === visit().cached)
    )
      return last;
    const count = visibleCount();
    const active = activeCount();
    const total = accounts().length;
    const twoWorking = active === 2 && total > count;
    return {
      projectId,
      allWorking: count > 0 && count === active,
      short:
        (count < idlePreview && !(twoWorking && hasWindows())) ||
        (count === idlePreview && !hasWindows()),
    };
  });
  const inventory = props.onModelsPlacement
    ? watchModelsPlacement(
        () => props.projectId,
        () => {
          if (!props.open || pendingPlan()) return undefined;
          if (watch.problem() || failedPlan()) return "failed";
          const result = watch.result();
          if (!result) return undefined;
          const count = visibleCount();
          const opening = visit();
          return {
            count,
            fitsModels:
              count > idlePreview || (count === idlePreview && hasWindows()),
            cached: result === opening.cached,
            opening,
            inventory: {
              count,
              active: activeCount(),
              windows: quotaWindows(),
            },
          };
        },
        (projectId, place) => props.onModelsPlacement?.(projectId, place),
        expanded,
      )
    : undefined;
  const spendRoom = () => {
    const kept = inventory?.();
    if (!kept) return undefined;
    // The toggle applies to the kept inventory even while another reply waits.
    return previewSpendRoom(kept, expanded());
  };
  const settingsHref = () =>
    `/?project=${encodeURIComponent(props.projectId)}&tab=settings#project-account-plan`;
  const href = () => usageHref("limits", { scope: props.projectId });
  // The reading comes anew when a window resets, so the row leaves with its limit.
  const movedOn = createMemo(() => {
    const result = watch.result();
    if (!result) return [];
    const label = (id: string) =>
      result.accounts.find((account) => account.account_id === id)?.label;
    return terminals().flatMap((terminal) => {
      const line = goesOnLine(terminal, label, Date.parse(result.as_of));
      return line ? [{ id: terminal.id, line }] : [];
    });
  });
  return (
    <Card
      area="limits"
      title={props.title ?? text.title}
      shortPreview={!expanded() && previewLayout()?.short}
      foldedWorkingPreview={
        !expanded() && !previewLayout()?.short && previewLayout()?.allWorking
      }
      spendRoom={spendRoom()}
      head={
        <a
          class="icon-button"
          href={href()}
          aria-label={usage.card.allLimits}
          title={usage.card.allLimits}
          onClick={(event) => followInApp(event, href())}
        >
          <ArrowRight />
        </a>
      }
    >
      <Show when={actions() || projectPlan()}>
        <div class="ov-limit-actions">
          <Show when={pendingPlan() && longPlanRead()}>
            <p class="muted" role="status">
              {text.readingPlan}
            </p>
          </Show>
          <Show when={failedPlan()}>
            <p class="muted" role="status">
              {text.planReadFailed}
            </p>
          </Show>
          <Show when={emptyPlan()}>
            <p class="muted">{emptyProjectPlanText()}</p>
          </Show>
          <Show when={defaultAccount()}>
            <p class="muted">{text.newAgentDefault}</p>
          </Show>
          <a
            href={settingsHref()}
            onClick={(event) => followInApp(event, settingsHref())}
          >
            {text.projectAccounts}
          </a>
        </div>
      </Show>
      <Show
        when={!watch.problem()}
        fallback={<NoData text={problemText(watch)} />}
      >
        <Show
          when={watch.result()}
          fallback={
            <p class="muted ov-empty" role="status">
              {usage.loading}
            </p>
          }
        >
          <Show
            when={accounts().length > 0}
            fallback={
              <Show when={!pendingPlan() && !failedPlan() && !emptyPlan()}>
                <NoData title={text.none} text={text.noneText} />
              </Show>
            }
          >
            <ul class="ov-limit-list" id={listId}>
              <Show when={activeCount() > 0}>
                <li class="muted ov-limit-group">{text.workingNow}</li>
              </Show>
              <For each={accounts()} keyed={(account) => account.account_id}>
                {(account, index) => (
                  <>
                    <Show
                      when={
                        index() === activeCount() &&
                        (expanded() || !activeCount())
                      }
                    >
                      <Show when={activeCount() > 0}>
                        <li class="muted ov-limit-group">
                          {text.otherAccounts}
                        </li>
                      </Show>
                      <Show when={groupHistory()}>
                        <li class="muted ov-limit-group-note">
                          {text.noGroupUsage}
                        </li>
                      </Show>
                    </Show>
                    <ProjectLimitRow
                      account={account()}
                      limits={account()}
                      projectId={props.projectId}
                      working={workingNames().get(account().account_id)}
                      outsidePlan={Boolean(
                        planAccounts() &&
                        !planAccounts()?.has(account().account_id),
                      )}
                      hidden={!expanded() && index() >= visibleCount()}
                      defaultAccount={defaultAccount() && account().is_default}
                      groupHistory={index() >= activeCount() && groupHistory()}
                      reading={watch.reading(account().account_id)}
                      readFailed={watch.readFailed(account().account_id)}
                      visibleRefresh={watch.result()?.visible_refresh}
                    />
                  </>
                )}
              </For>
            </ul>
            <Show when={movedOn().length > 0}>
              <ListPreview count={movedOn().length} initial={movesShown}>
                {(limit, id) => (
                  <ul class="ov-limit-moves" id={id}>
                    <For
                      each={movedOn().slice(0, limit())}
                      keyed={(row) => row.id}
                    >
                      {(row) => <li>{row().line}</li>}
                    </For>
                  </ul>
                )}
              </ListPreview>
            </Show>
            <Show when={accounts().length > visibleCount()}>
              <div class="ov-limit-actions">
                <ShowAll
                  count={accounts().length}
                  controls={listId}
                  expanded={expanded()}
                  onToggle={() => setAll((value) => !value)}
                />
              </div>
            </Show>
          </Show>
        </Show>
      </Show>
    </Card>
  );
}

function problemText(watch: LimitsWatch): string {
  const problem = watch.problem();
  return problem ? usage.problems[problem] : "";
}
