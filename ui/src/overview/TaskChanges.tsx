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
import type { Common_TaskSummary } from "../ipc/wire.generated";
import { Dropdown } from "../shell/Dropdown";
import {
  access,
  compare,
  complete,
  fitsMail,
  issueOf,
  sendComment,
  stillAnchored,
  type Anchor,
  type Comparison,
  type Issue,
} from "./task-changes";
import { changesClient, watchChanges } from "./task-changes-client";
import { changesText as t } from "./task-changes-text";
import { ChangesView } from "./task-changes-view";

export { ChangesView } from "./task-changes-view";

export function TaskChanges(props: { project: string }) {
  const core = useCore();
  if (!core) return null;
  const project = props.project;
  const title = createUniqueId();
  const [node, setNode] = createSignal<HTMLElement>();
  const [active, setActive] = createSignal(false);
  const [tasks, setTasks] = createSignal<Common_TaskSummary[]>([]);
  const [next, setNext] = createSignal<string | null>(null);
  const [selected, select] = createSignal("");
  const [view, show] = createSignal<Comparison>();
  const [loading, setLoading] = createSignal(false);
  const [issue, setIssue] = createSignal<Issue>();
  const [anchor, setAnchor] = createSignal<Anchor>();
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
  const locked = () => result() === "unknown" || result() === "failed";
  const mismatch = createMemo(() => {
    const draft = anchor();
    const comparison = view();
    return draft && comparison && !stillAnchored(draft, comparison);
  });
  let generation = 0;
  let writing = false;
  let opener: HTMLElement | undefined;
  let field: HTMLTextAreaElement | undefined;

  // Project tabs stay mounted when hidden. Only load on entry or refresh.
  createEffect(node, (root) => {
    if (!root) return;
    const observer = new ResizeObserver(() => setActive(isRendered(root)));
    observer.observe(root);
    onCleanup(() => observer.disconnect());
  });

  function invalidate(reason?: Issue) {
    generation++;
    show(undefined);
    setLoading(false);
    setIssue(reason);
  }

  createEffect(
    () => (active() ? connection() : undefined),
    (raw) => {
      invalidate();
      setTasks([]);
      setNext(null);
      if (!raw || blocked()) return;
      onCleanup(watchChanges(raw, project, selected, invalidate));
      void load(selected());
    },
  );
  onCleanup(() => generation++);

  function current(token: number) {
    const root = node();
    return token === generation && !!root && isRendered(root);
  }

  async function load(id: string, before?: string) {
    const api = client();
    if (!api || blocked()) return;
    const token = ++generation;
    const valid = () => current(token) && client() === api;
    select(id);
    show(undefined);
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
      if (valid()) show(comparison);
    } catch (error) {
      if (valid()) setIssue(issueOf(error));
    } finally {
      if (valid()) setLoading(false);
    }
  }

  function start(location: Anchor, button: HTMLElement) {
    if (anchor() || writing) return;
    opener = button;
    setAnchor(location);
    setBody("");
    setResult(undefined);
    onSettled(() => field?.focus());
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
      const outcome = await sendComment(
        api,
        draft,
        body(),
        () => current(token) && client() === api,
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
  const problem = () => blocked() ?? issue();
  const role = (id: string) =>
    core.liveRoles?.(project)?.find((item) => item.id === id)?.title ?? id;

  return (
    <section class="task-changes" ref={setNode} aria-labelledby={title}>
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
          onChange={(id) => void load(id)}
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
        {(key) => <p role="alert">{t()[key]}</p>}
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
            <p class="tc-scroll" tabindex="0">
              {t().to} <bdi>{role(draft.role_id)}</bdi> · {t()[draft.side]}{" "}
              <code translate="no">
                {draft.path}:{draft.line} · {draft.base.slice(0, 10)} →{" "}
                {draft.head.slice(0, 10)}
              </code>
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
        {(comparison) => (
          <>
            <Show when={!canSend() || !comparison.target}>
              <p class="muted">{canSend() ? t().noAgent : t().readOnly}</p>
            </Show>
            <ChangesView
              comparison={comparison}
              onComment={canSend() && comparison.target ? start : undefined}
              composing={!!anchor()}
            />
          </>
        )}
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
    <section class="task-changes" ref={(element) => (root = element)}>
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
