import {
  Show,
  createEffect,
  createMemo,
  createSignal,
  createUniqueId,
  onCleanup,
  onSettled,
} from "solid-js";
import { useCore } from "../core/parts";
import { isRendered } from "../format";
import type {
  Common_AdapterRole,
  Common_TaskSummary,
  Common_task_updated_data,
} from "../ipc/wire.generated";
import { Dropdown } from "../shell/Dropdown";
import { opensInPlace } from "../shell/Sections";
import { readsCommits } from "./folder-changes";
import {
  WentOnError,
  access,
  compare,
  complete,
  fitsMail,
  issueOf,
  sameTask,
  sendComment,
  stillAnchored,
  type Anchor,
  type Comparison,
  type Issue,
} from "./task-changes";
import { shownRoleTitle } from "../team/role-titles";
import { createPacer } from "../usage/refresh";
import { changesClient, watchChanges } from "./task-changes-client";
import { changesText as t } from "./task-changes-text";
import { ChangesView } from "./task-changes-view";
import { createShown } from "./shown";

export { ChangesView } from "./task-changes-view";

function roleTitle(
  roster: readonly Common_AdapterRole[] | undefined,
  project: string,
  id: string,
) {
  const roles = roster?.filter(
    (role) => role.project_id === project && role.removed_at === null,
  );
  const matches = roles?.filter((role) => role.id === id);
  const role = matches?.[0];
  if (matches?.length !== 1 || !role) return;
  const title = shownRoleTitle(role);
  if (!title.trim()) return;
  const name = (value: string) =>
    value.trim().normalize().replace(/\s+/g, " ").toLowerCase();
  if (
    roles?.filter((role) => name(shownRoleTitle(role)) === name(title))
      .length === 1
  )
    return title;
}

export function TaskChanges(props: {
  project: string;
  /** The folder whose new commits stand on the same tab. */
  folder?: string;
  /** The person chose this task in the list. */
  onTask?: (task: Common_TaskSummary) => void;
}) {
  const core = useCore();
  if (!core) return null;
  const project = props.project;
  const title = createUniqueId();
  const revisionId = createUniqueId();
  const [node, setNode] = createSignal<HTMLElement>();
  // Only load on entry or refresh.
  const active = createShown(node);
  const [tasks, setTasks] = createSignal<Common_TaskSummary[]>([]);
  const [next, setNext] = createSignal<string | null>(null);
  const [selected, select] = createSignal("");
  const [view, show] = createSignal<Comparison>();
  const [loading, setLoading] = createSignal(false);
  const [issue, setIssue] = createSignal<Issue | "wentOn">();
  const [anchor, setAnchor] = createSignal<Anchor>();
  const [draftTitle, setDraftTitle] = createSignal("");
  const [fallbackRoster, setFallbackRoster] =
    createSignal<readonly Common_AdapterRole[]>();
  const [body, setBody] = createSignal("");
  const [busy, setBusy] = createSignal(false);
  const [result, setResult] = createSignal<Issue | "accepted" | "queued">();
  const connection = () => core.terminalClient();
  const client = createMemo(() => {
    const raw = connection();
    return raw && changesClient(raw);
  });
  const blocked = () => access(client(), project);
  const canSend = () => client()?.allowed(project, "mail.send") ?? false;
  const liveRoster = () => core.liveRoles?.(project) ?? null;
  const recipientTitle = (roleId: string) =>
    roleTitle(liveRoster() ?? fallbackRoster(), project, roleId);
  const locked = () => result() === "unknown" || result() === "failed";
  const mismatch = createMemo(() => {
    const draft = anchor();
    const comparison = view();
    return (
      !!draft &&
      !!comparison &&
      (!stillAnchored(draft, comparison) ||
        recipientTitle(draft.role_id) !== draftTitle())
    );
  });
  let generation = 0;
  let writing = false;
  let opener: HTMLElement | undefined;
  let field: HTMLTextAreaElement | undefined;
  let refresh: (() => void) | undefined;
  let visit: AbortController | undefined;
  const listRoles = (background = false) =>
    core.listRoles(project, { background, signal: visit?.signal });

  function invalidate(reason?: Issue) {
    generation++;
    show(undefined);
    setFallbackRoster(undefined);
    setLoading(false);
    setIssue(reason);
  }

  const chosen = () => tasks().find((task) => task.id === selected());

  /** The core told something about the chosen task, or the connection ended. */
  function follow(
    reason: "stale" | "offline",
    update?: Common_task_updated_data,
  ) {
    const wentOn = issue() === "wentOn";
    const commit = update?.event?.kind === "head_changed";
    const seen = chosen();
    // The status and the CI of a task change often and are no part of what is
    // shown or read here. The words for an agent at work outlast its commits.
    if (update && seen && sameTask(seen, update.task) && (wentOn || !commit))
      return;
    // The hand-in that the words promise is read by itself, and a read starts
    // again. It does not go round: the core tells of each new commit once, also
    // when it first sees it for this very read.
    if (update && (wentOn || loading())) {
      // Invalidate the displayed proof now, even if the read still has an
      // answer on the way. Only the newest refresh needs a follow-up.
      generation++;
      refresh?.();
      return;
    }
    invalidate(reason);
  }

  createEffect(liveRoster, (roles) => {
    if (roles) setFallbackRoster(undefined);
  });

  createEffect(
    () => (active() ? connection() : undefined),
    (raw) => {
      invalidate();
      setTasks([]);
      setNext(null);
      if (!raw || blocked()) return;
      const opened = new AbortController();
      visit = opened;
      let requested = -1;
      const reads = createPacer(0, async () => {
        if (requested === generation) await load(selected(), undefined, true);
      });
      refresh = () => {
        requested = generation;
        void reads.poke();
      };
      const stop = watchChanges(raw, project, selected, follow);
      void load(selected());
      return () => {
        refresh = undefined;
        visit = undefined;
        opened.abort();
        reads.stop();
        stop();
      };
    },
  );
  onCleanup(() => generation++);

  function current(token: number) {
    const root = node();
    return token === generation && !!root && isRendered(root);
  }

  async function load(id: string, before?: string, background = false) {
    const raw = connection();
    if (!raw || blocked()) return;
    const api = changesClient(raw, background, visit?.signal);
    const token = ++generation;
    const valid = () => current(token) && connection() === raw;
    select(id);
    show(undefined);
    setFallbackRoster(undefined);
    setIssue(undefined);
    setLoading(true);
    if (!anchor()) setResult(undefined);
    try {
      if (!id || !tasks().length) {
        const page = await api.list({
          project_id: project,
          state: "all",
          limit: 100,
          ...(before ? { before } : {}),
        });
        if (!valid()) return;
        const rows = before ? [...tasks(), ...page.tasks] : page.tasks;
        if (
          rows.some((task) => task.project_id !== project) ||
          new Set(rows.map((task) => task.id)).size !== rows.length ||
          (before && page.next === before)
        ) {
          setIssue("stale");
          return;
        }
        setTasks(rows);
        setNext(page.next);
      }
      if (!id) return;
      const { task } = await api.get(id);
      if (!valid()) return;
      if (task.id !== id || task.project_id !== project) {
        setIssue("stale");
        return;
      }
      setTasks((rows) =>
        rows.some((row) => row.id === id)
          ? rows.map((row) => (row.id === id ? task : row))
          : [task, ...rows],
      );
      const comparison = await compare(api, project, task, valid);
      if (
        valid() &&
        comparison.target &&
        canSend() &&
        !liveRoster() &&
        api.allowed(project, "role.list")
      ) {
        const roles = await listRoles(background).catch(() => undefined);
        if (valid() && !liveRoster()) setFallbackRoster(roles);
      }
      if (valid()) show(comparison);
    } catch (error) {
      if (valid())
        setIssue(error instanceof WentOnError ? "wentOn" : issueOf(error));
    } finally {
      if (valid()) setLoading(false);
    }
  }

  function start(location: Anchor, button: HTMLElement) {
    const name = recipientTitle(location.role_id);
    if (anchor() || writing || !canSend() || !name) return;
    opener = button;
    setDraftTitle(name);
    setAnchor(location);
    setBody("");
    setResult(undefined);
    onSettled(() => {
      field?.focus({ preventScroll: true });
      field?.form?.scrollIntoView({ block: "center", inline: "nearest" });
    });
  }

  function finish() {
    setAnchor(undefined);
    setBody("");
    onSettled(() => {
      if (opener && isRendered(opener)) opener.focus();
      else node()?.querySelector<HTMLElement>(".dropdown-button")?.focus();
    });
  }

  async function send() {
    const api = client();
    const draft = anchor();
    const token = generation;
    if (
      writing ||
      locked() ||
      !api ||
      !draft ||
      !view() ||
      mismatch() ||
      blocked() ||
      !canSend() ||
      !body().trim() ||
      !fitsMail(draft, body())
    )
      return;
    writing = true;
    setBusy(true);
    setResult(undefined);
    try {
      const valid = () => current(token) && client() === api;
      if (!liveRoster() && api.allowed(project, "role.list")) {
        // With no live topic, confirm the title from the permitted list
        // again before revalidating the anchored task and revision.
        const roles = await listRoles().catch((error: unknown) => {
          if (valid()) setFallbackRoster(undefined);
          throw error;
        });
        if (valid() && !liveRoster()) setFallbackRoster(roles);
      }
      if (!valid() || mismatch()) {
        if (valid()) setResult("stale");
        return;
      }
      const outcome = await sendComment(
        api,
        draft,
        body(),
        () => valid() && !mismatch(),
      );
      setResult(outcome);
      finish();
    } catch (error) {
      const problem = issueOf(error);
      if (problem === "stale") invalidate(problem);
      setResult(problem);
    } finally {
      writing = false;
      setBusy(false);
    }
  }

  const options = createMemo(() => [
    { value: "", label: t().choose },
    ...tasks().map((task) => ({
      value: task.id,
      label: `${task.key} · ${task.title}`,
      hint: task.branch ?? t().noRevision,
    })),
  ]);
  const problem = () => {
    const reason = blocked() ?? issue();
    // The words name the group «Новые коммиты», so they need it to be there,
    // and about the folder of this task.
    const beside =
      readsCommits(connection(), project) &&
      !!props.folder &&
      props.folder === chosen()?.worktree_id;
    return reason === "wentOn" && !beside ? "stale" : reason;
  };

  return (
    <section class="task-changes tc" ref={setNode} aria-labelledby={title}>
      <div class="tc-controls">
        <h4 id={title}>{t().title}</h4>
        <Show when={!blocked()}>
          <button
            type="button"
            disabled={busy()}
            onClick={() => void load(selected())}
          >
            {t().refresh}
          </button>
        </Show>
      </div>
      <Show when={!blocked() && tasks().length > 0}>
        <Dropdown
          label={t().choose}
          options={options()}
          value={selected()}
          disabled={!!anchor()}
          onChange={(id) => {
            const task = tasks().find((task) => task.id === id);
            if (task) props.onTask?.(task);
            void load(id);
          }}
        />
      </Show>
      <Show when={next() && !selected() && !blocked()}>
        <button
          type="button"
          disabled={loading()}
          onClick={() => void load("", next() ?? undefined)}
        >
          {t().more}
        </button>
      </Show>
      <Show when={loading()}>
        <p role="status">{t().loading}</p>
      </Show>
      <Show when={problem()} keyed>
        {(key) => (
          <p role={key === "wentOn" ? "status" : "alert"}>{t()[key]}</p>
        )}
      </Show>
      <Show when={!loading() && !problem() && !tasks().length && !next()}>
        <p class="muted">{t().empty}</p>
      </Show>
      <Show when={anchor()} keyed>
        {(draft) => (
          <form
            class="tc-comment"
            onSubmit={(event) => {
              event.preventDefault();
              void send();
            }}
          >
            <p class="tc-comment-anchor">
              <span class="tc-comment-recipient tc-scroll" tabindex="0">
                {t().to} <bdi translate="no">{draftTitle()}</bdi>
              </span>
              <span class="tc-comment-location tc-scroll" tabindex="0">
                {t()[draft.side]}{" "}
                <code translate="no">
                  <bdi>
                    {draft.path}:{draft.line}
                  </bdi>
                </code>
              </span>
            </p>
            <p class="tc-comment-revision tc-scroll">
              <Show
                when={view() && !mismatch()}
                fallback={
                  <code translate="no" title={`${draft.base} → ${draft.head}`}>
                    {draft.base.slice(0, 10)} → {draft.head.slice(0, 10)}
                  </code>
                }
              >
                <a
                  href={`#${revisionId}`}
                  title={`${draft.base} → ${draft.head}`}
                  onClick={(event) => {
                    if (!opensInPlace(event)) return;
                    event.preventDefault();
                    const target = document.getElementById(revisionId);
                    if (!target || !isRendered(target)) return;
                    target.scrollIntoView({
                      block: "center",
                      inline: "nearest",
                    });
                    target.focus({ preventScroll: true });
                  }}
                >
                  <code translate="no">
                    {draft.base.slice(0, 10)} → {draft.head.slice(0, 10)}
                  </code>
                </a>
              </Show>
            </p>
            <label>
              {t().comment}
              <textarea
                ref={(element) => (field = element)}
                rows="3"
                value={body()}
                readonly={busy() || locked()}
                onInput={(event) => setBody(event.currentTarget.value)}
                onKeyDown={(event) => {
                  if (
                    event.key === "Enter" &&
                    !event.isComposing &&
                    (event.ctrlKey || event.metaKey)
                  ) {
                    event.preventDefault();
                    void send();
                  }
                }}
              />
            </label>
            <Show when={!fitsMail(draft, body())}>
              <p role="alert">{t().limit}</p>
            </Show>
            <Show when={mismatch()}>
              <p role="alert">{t().mismatch}</p>
            </Show>
            <div class="tc-controls">
              <button
                type="submit"
                class="primary"
                disabled={
                  busy() ||
                  locked() ||
                  !view() ||
                  !canSend() ||
                  !!mismatch() ||
                  !body().trim() ||
                  !fitsMail(draft, body())
                }
              >
                {busy() ? t().busy : t().send}
              </button>
              <button
                type="button"
                disabled={busy()}
                onClick={() => {
                  setResult(undefined);
                  finish();
                }}
              >
                {t().discard}
              </button>
            </div>
          </form>
        )}
      </Show>
      <Show when={result()} keyed>
        {(key) => <p role="status">{t()[key]}</p>}
      </Show>
      <Show when={view()} keyed>
        {(comparison) => {
          const named = () =>
            comparison.target && recipientTitle(comparison.target.role_id);
          return (
            <>
              <Show when={!canSend() || !named()}>
                <p class="muted">{canSend() ? t().noAgent : t().readOnly}</p>
              </Show>
              <ChangesView
                comparison={comparison}
                revisionId={revisionId}
                onComment={canSend() && named() ? start : undefined}
                composing={!!anchor()}
              />
            </>
          );
        }}
      </Show>
    </section>
  );
}

export type InspectionSubject = {
  projectId: string;
  taskId: string;
  base: string;
  head: string;
};

export function TaskInspection(
  props: InspectionSubject & {
    onInspected: (subject: InspectionSubject | null) => void;
  },
) {
  const core = useCore();
  const subject = createMemo(() => ({
    projectId: props.projectId,
    taskId: props.taskId,
    base: props.base,
    head: props.head,
  }));
  const connection = () => core?.terminalClient();
  const [issue, setIssue] = createSignal<Issue>();
  const [loading, setLoading] = createSignal(false);
  const [view, show] = createSignal<{
    comparison: Comparison;
    expected: InspectionSubject;
    valid: () => boolean;
  }>();
  const [inspected, confirm] = createSignal(false);
  let generation = 0;
  let root: HTMLElement | undefined;

  function invalidate(reason?: Issue) {
    generation++;
    setLoading(false);
    show(undefined);
    setIssue(reason);
    confirm(false);
    props.onInspected(null);
  }

  createEffect(
    () => ({ raw: connection(), expected: subject() }),
    ({ raw, expected }) => {
      invalidate(access(raw && changesClient(raw), expected.projectId));
      if (raw)
        onCleanup(
          watchChanges(
            raw,
            expected.projectId,
            () => expected.taskId,
            invalidate,
          ),
        );
    },
  );
  onCleanup(() => invalidate());

  async function inspect() {
    const raw = connection();
    const expected = subject();
    if (!raw) return invalidate("offline");
    invalidate();
    const token = generation;
    const valid = () =>
      token === generation && connection() === raw && subject() === expected;
    const api = changesClient(raw);
    const { projectId, taskId, base, head } = expected;
    const blocked = access(api, projectId);
    if (blocked) return invalidate(blocked);
    setLoading(true);
    try {
      const { task } = await api.get(taskId);
      if (!valid()) return;
      if (
        task.id !== taskId ||
        task.project_id !== projectId ||
        task.head !== head
      )
        return invalidate("stale");
      const comparison = await compare(api, projectId, task, valid, {
        project_id: projectId,
        task_id: taskId,
        base,
        head,
      });
      if (valid()) show({ comparison, expected, valid });
    } catch (error) {
      if (valid()) invalidate(issueOf(error));
    } finally {
      if (valid()) setLoading(false);
    }
  }

  return (
    <section class="task-changes tc" ref={(element) => (root = element)}>
      <button type="button" disabled={loading()} onClick={() => void inspect()}>
        {loading() ? t().loading : view() ? t().refresh : t().open}
      </button>
      <Show when={issue()} keyed>
        {(key) => <p role="alert">{t()[key]}</p>}
      </Show>
      <Show when={view()} keyed>
        {({ comparison, expected, valid }) => (
          <ChangesView
            comparison={comparison}
            inspected={inspected()}
            acknowledge={() => {
              if (
                !root ||
                !isRendered(root) ||
                !valid() ||
                !complete(comparison.diff)
              )
                return invalidate("stale");
              confirm(true);
              props.onInspected(expected);
            }}
          />
        )}
      </Show>
    </section>
  );
}
