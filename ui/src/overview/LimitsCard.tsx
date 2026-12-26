import {
  For,
  Show,
  createEffect,
  createMemo,
  createSignal,
  createUniqueId,
  untrack,
  useContext,
} from "solid-js";
import { useControlActions } from "../core/ApprovalRows";
import { rosterTitle } from "../core/RoleControl";
import { ProjectsSourceContext, runsByHand } from "../data/projects-source";
import type {
  Common_account_plan_result,
  Common_Terminal,
} from "../ipc/wire.generated";
import { ArrowRight } from "../shell/icons";
import { followInApp } from "../shell/section-list";
import { strings } from "../strings";
import { usageHref } from "../usage/address";
import { needsSignIn, readsOnOpen } from "../usage/refresh";
import {
  UsageSourceContext,
  type LimitsAccount,
  type LimitsWatch,
} from "../usage/usage-source";
import { goesOnLine } from "./limit-move";
import { runningAccounts, worstFirst } from "./limit-rings";
import { ProjectLimitRow } from "./ProjectLimitRow";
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
  const [plan, setPlan] = createSignal<{
    projectId: string;
    result: Common_account_plan_result;
  }>();
  createEffect(
    () => {
      const projectId = props.projectId;
      const accounts = actions();
      return {
        projectId,
        accounts: props.open && accounts?.planAvailable() ? accounts : null,
        from: accounts?.pageReads.from(),
        revision: accounts?.projectRevision(projectId),
      };
    },
    ({ accounts, projectId }) => {
      if (!accounts) return;
      let active = true;
      void accounts.pageReads.getPlan(projectId).then(
        (result) => {
          if (active) setPlan({ projectId, result });
        },
        () => {},
      );
      return () => {
        active = false;
      };
    },
  );
  const projectPlan = () => {
    const saved = plan();
    return saved?.projectId === props.projectId ? saved.result : undefined;
  };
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
  const defaultAccount = () =>
    !preferred() &&
    (projectPlan()?.mode === "legacy" || !actions()?.planAvailable());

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
    if (!props.open) return null;
    const result = watch.result();
    if (!result) return null;
    const projectId = props.projectId;
    const managed = planAccounts();
    const candidates = result.accounts.filter((account) => {
      if (account.home === "missing" || account.home === "not_a_directory")
        return false;
      if (running().has(account.account_id)) return true;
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
      rows: groups([...rows, ...remaining.values()]),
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
  const visibleCount = () =>
    activeCount() || Math.min(idlePreview, accounts().length);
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
      <Show when={actions()}>
        <div class="ov-limit-actions">
          <Show when={defaultAccount()}>
            <p class="muted">{text.defaultAccount}</p>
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
            fallback={<NoData title={text.none} text={text.noneText} />}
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
                      <li class="muted ov-limit-group">{text.otherAccounts}</li>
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
