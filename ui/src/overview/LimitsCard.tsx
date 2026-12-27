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
  projectPlanHasNoAccounts,
} from "../accounts/empty-project-plan";
import { useControlActions } from "../core/ApprovalRows";
import { rosterTitle } from "../core/RoleControl";
import { ProjectsSourceContext, runsByHand } from "../data/projects-source";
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
import { ProjectLimitRow, projectLimitWindows } from "./ProjectLimitRow";
import { Card, ListPreview, NoData, ShowAll } from "./parts";

const text = strings.overview.limits;
const usage = strings.usage;

const movesShown = 2;
const idlePreview = 3;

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
  const [visit, setVisit] = createSignal<{
    cached: ReturnType<LimitsWatch["result"]>;
  }>({ cached: undefined });
  createEffect(
    () => [props.projectId, props.open] as const,
    ([, open]) => {
      if (open) {
        setVisit({ cached: untrack(watch.result) });
        setAll(false);
      }
    },
  );
  const listId = createUniqueId();
  const core = useContext(ProjectsSourceContext).core;
  const control = useControlActions();
  const actions = () => core?.accounts();
  const terminals = () =>
    props.terminals ?? core?.terminals(props.projectId) ?? [];
  const agents = () => ({ projectId: props.projectId, terminals: terminals() });
  const running = createMemo(() =>
    runningAccounts(watch.result()?.accounts ?? [], agents()),
  );
  const plan = usePlanRead({
    reader: "LimitsCard",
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
    return current?.mode === "managed"
      ? new Set(
          [
            ...(current.plan?.allowed ?? []),
            ...(current.plan?.overflow ?? []),
          ].map(({ account_id }) => account_id),
        )
      : null;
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

  const workingNames = createMemo(() => {
    const roles = new Map(
      (core?.liveRoles?.(props.projectId) ?? []).map((role) => [role.id, role]),
    );
    const rows = terminals().flatMap((terminal) => {
      const agent = terminal.agent;
      const roleId = agent?.role_id;
      const binding =
        agent &&
        terminal.accounts?.find(({ client }) => client === agent.client);
      if (
        roleId &&
        binding &&
        running().has(binding.account_id) &&
        (terminal.state === "starting" || terminal.state === "running")
      ) {
        const role = roles.get(roleId);
        return [
          {
            id: roleId,
            accountId: binding.account_id,
            created: role?.created_at,
            name: rosterTitle(
              terminal.title,
              control()?.role(roleId) ?? role?.control,
            ),
          },
        ];
      }
      const hand = terminal.hand_session?.account_id;
      return hand && runsByHand(terminal)
        ? [
            {
              id: terminal.id,
              accountId: hand,
              created: terminal.created_at,
              name: terminal.title,
            },
          ]
        : [];
    });
    rows.sort(
      (left, right) =>
        (left.created ?? "\uffff").localeCompare(right.created ?? "\uffff") ||
        left.id.localeCompare(right.id),
    );
    const names = new Map<string, string[]>();
    for (const { accountId, name } of rows) {
      const list = names.get(accountId);
      if (list) list.push(name);
      else names.set(accountId, [name]);
    }
    return names;
  });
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
  // A folded preview can fill the neighboring track when it has room for
  // another row or when all rows in a full preview show statuses. Keep the
  // last decision for this project through an unanswered read.
  const shortPreview = createMemo<{ projectId: string; short: boolean }>(
    (previous) => {
      const projectId = props.projectId;
      if (!watch.result() || watch.problem() || pendingPlan() || failedPlan())
        return previous?.projectId === projectId
          ? previous
          : { projectId, short: false };
      const count = visibleCount();
      return {
        projectId,
        short:
          count < idlePreview ||
          (count === idlePreview &&
            !accounts()
              .slice(0, count)
              .some((account) => projectLimitWindows(account).length > 0)),
      };
    },
  );
  if (props.onModelsPlacement) {
    // Decide once for a settled folded row count. Opening the list or replacing
    // a reading within that list keeps Models in the same place.
    const models = createMemo<
      | {
          projectId: string;
          count: number | null;
          place: ModelsPlacement;
        }
      | undefined
    >((previous) => {
      const projectId = props.projectId;
      const last = previous?.projectId === projectId ? previous : undefined;
      if (!props.open || pendingPlan()) return last;
      if (watch.problem() || failedPlan())
        return last ?? { projectId, count: null, place: "below" };
      if (!watch.result()) return last;
      const count = visibleCount();
      if (last?.count === count) return last;
      return {
        projectId,
        count,
        place:
          last?.count === null || shortPreview().short ? "below" : "beside",
      };
    });
    createEffect(
      () => [props.projectId, models()?.place ?? "below"] as const,
      ([projectId, place]) => props.onModelsPlacement?.(projectId, place),
    );
  }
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
      shortPreview={!all() && shortPreview().short}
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
                        index() === activeCount() && (all() || !activeCount())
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
                      hidden={!all() && index() >= visibleCount()}
                      defaultAccount={defaultAccount() && account().is_default}
                      groupHistory={index() >= activeCount() && groupHistory()}
                      reading={watch.reading(account().account_id)}
                      readFailed={watch.readFailed(account().account_id)}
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
                  expanded={all()}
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
