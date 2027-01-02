import { For, Show, createSignal, createUniqueId, onCleanup } from "solid-js";
import { appName } from "../i18n/app-name";
import type { CoreClient } from "../ipc/client";
import type { Common_TaskMail, Common_TaskNotice } from "../ipc/wire.generated";
import { strings } from "../strings";
import { partyOf } from "../team/task-wire";
import { createPacer } from "../usage/refresh";
import "./agent-letters.css";

const text = strings.terminal.letters;
const pageSize = 30;
type Read = "refresh" | "older";

function noticeLine(notice: Common_TaskNotice | null, key: string | undefined) {
  if (!notice) return text.notice.generic;
  if (notice.event === "verdict") {
    if (notice.result === "approve") return text.notice.reviewApproved(key);
    if (notice.result === "changes") return text.notice.reviewChanges(key);
    return text.notice.review(key);
  }
  if (notice.event === "dispatch_settled") {
    switch (notice.result) {
      case "admitted":
        return text.notice.dispatchAdmitted(key);
      case "refused":
        return text.notice.dispatchRefused(key);
      case "withdrawn":
        return text.notice.dispatchWithdrawn(key);
      case "superseded":
        return text.notice.dispatchSuperseded(key);
      default:
        return text.notice.dispatch(key);
    }
  }
  return text.notice.events[notice.event] ?? text.notice.generic;
}

function Letter(props: {
  letter: Common_TaskMail;
  partyName: (id: string) => string | undefined;
  taskKey?: string;
  openTask?: (key: string) => void;
}) {
  const service = () =>
    props.letter.kind === "notice" && props.letter.from.kind === "core";
  const party = (address: Common_TaskMail["from"] | Common_TaskMail["to"]) => {
    const id = partyOf(address);
    if (id === "core") return appName;
    if (id === "owner") return strings.team.owner;
    return props.partyName(id) ?? strings.team.unknownAgent;
  };
  const delivery = () => {
    const { state, reach } = props.letter.delivery;
    return state === "queued" && reach === "owner"
      ? strings.team.task.delivery.queued.owner
      : text.delivery[state];
  };

  return (
    <li class="agent-letter" data-service={service() ? "" : undefined}>
      <div class="agent-letter-heading">
        <p class="agent-letter-parties">
          <bdi title={party(props.letter.from)}>{party(props.letter.from)}</bdi>
          <span aria-hidden="true"> → </span>
          <span class="visually-hidden"> {text.to} </span>
          <bdi title={party(props.letter.to)}>{party(props.letter.to)}</bdi>
        </p>
        <time datetime={props.letter.sent_at}>
          {strings.team.at(props.letter.sent_at)}
        </time>
      </div>
      <div class="agent-letter-details">
        <Show when={props.taskKey}>
          {(key) => (
            <Show when={props.openTask} fallback={<span>{key()}</span>}>
              {(open) => (
                <button
                  type="button"
                  class="agent-letter-task"
                  aria-label={strings.overview.waiting.openTask(key())}
                  title={key()}
                  onClick={() => open()(key())}
                >
                  {key()}
                </button>
              )}
            </Show>
          )}
        </Show>
        <span>{delivery()}</span>
      </div>
      <p class="agent-letter-body" dir="auto">
        {service()
          ? noticeLine(props.letter.notice, props.taskKey)
          : props.letter.text}
      </p>
    </li>
  );
}

/** Mounted for one connection, project and role while its Letters are open. */
function AgentLetters(props: {
  client: CoreClient;
  projectId: string;
  roleId: string;
  partyName: (id: string) => string | undefined;
  taskKey: (id: string) => string | undefined;
  openTask?: (key: string) => void;
}) {
  const { client, projectId, roleId } = props;
  const [letters, setLetters] = createSignal(
    new Map<string, Common_TaskMail>(),
  );
  const [next, setNext] = createSignal<string | null>(null);
  const [loaded, setLoaded] = createSignal(false);
  const [reading, setReading] = createSignal<Read | null>(null);
  const [failed, setFailed] = createSignal<Read | null>(null);
  const [watchFailed, setWatchFailed] = createSignal(false);
  const abort = new AbortController();
  let resync = true;
  let older = false;
  let sub: number | undefined;

  const page = (before: string | null) =>
    client.request(
      "mail.list",
      {
        project_id: projectId,
        holder: { kind: "role", role_id: roleId },
        limit: pageSize,
        ...(before ? { before } : {}),
      },
      undefined,
      { background: true, signal: abort.signal },
    );

  const reads = createPacer(150, async () => {
    const mode = older && !resync ? "older" : "refresh";
    if (mode === "older") older = false;
    resync = false;
    setReading(mode);
    setFailed(null);
    try {
      const kept = letters();
      let before = mode === "older" ? next() : null;
      const oldest = mode === "refresh" ? [...kept.keys()].at(-1) : undefined;
      const found = new Map(mode === "older" ? kept : undefined);
      // A new letter moves the page boundaries. Read through the oldest
      // visible letter so a refresh neither loses rows nor leaves a gap.
      do {
        const result = await page(before);
        if (abort.signal.aborted) return;
        for (const letter of result.messages) found.set(letter.id, letter);
        before = result.next;
      } while (oldest && before && before > oldest);
      setLetters(found);
      setNext(before);
      setLoaded(true);
    } catch {
      if (!abort.signal.aborted) setFailed(mode);
    } finally {
      if (!abort.signal.aborted) {
        setReading(null);
        if (older && next()) void reads.poke();
        else older = false;
      }
    }
  });

  const refresh = () => {
    resync = true;
    void reads.poke();
  };
  const showOlder = () => {
    older = true;
    void reads.expedite();
  };
  const unsubscribe = (id: number) =>
    void client
      .request("events.unsubscribe", { sub: id })
      .catch(() => undefined);
  const watch = () => {
    setWatchFailed(false);
    void client
      .request(
        "events.subscribe",
        { topics: ["tasks"], project_id: projectId },
        ({ sub: id }) => {
          if (abort.signal.aborted) unsubscribe(id);
          else sub = id;
        },
      )
      .then(() => {
        if (abort.signal.aborted) return;
        refresh();
      })
      .catch(() => {
        if (abort.signal.aborted) return;
        setWatchFailed(true);
        refresh();
      });
  };
  const unlisten = client.onEvent((event) => {
    if (!("sub" in event) || sub === undefined || event.sub !== sub) return;
    if (event.name === "events.lagged") {
      sub = undefined;
      watch();
    } else if (event.name === "mail.updated" && event.data) {
      const { message } = event.data;
      if (
        message.project_id === projectId &&
        (partyOf(message.to) === roleId || partyOf(message.from) === roleId)
      )
        refresh();
    }
  });
  onCleanup(() => {
    abort.abort();
    reads.stop();
    unlisten();
    if (sub !== undefined) unsubscribe(sub);
  });
  watch();

  return (
    <>
      <Show when={!loaded() && !failed()}>
        <p class="muted" role="status">
          {text.loading}
        </p>
      </Show>
      <Show when={loaded() && letters().size === 0}>
        <p class="muted">{text.empty}</p>
      </Show>
      <Show when={letters().size > 0}>
        <ol class="agent-letter-list" role="list">
          <For each={[...letters().keys()]}>
            {(id) => {
              const initial = letters().get(id)!;
              const letter = () => letters().get(id) ?? initial;
              const key = () => {
                const taskId = letter().task_id;
                return taskId ? props.taskKey(taskId) : undefined;
              };
              return (
                <Letter
                  letter={letter()}
                  partyName={props.partyName}
                  taskKey={key()}
                  openTask={props.openTask}
                />
              );
            }}
          </For>
        </ol>
      </Show>
      <Show when={failed()}>
        {(mode) => (
          <div class="agent-letter-action">
            <p role="alert">{text.failed}</p>
            <button
              type="button"
              class="quiet"
              onClick={() => (mode() === "older" ? showOlder() : refresh())}
            >
              {strings.team.retry}
            </button>
          </div>
        )}
      </Show>
      <Show when={watchFailed() && !failed()}>
        <div class="agent-letter-action">
          <p role="status">{text.watchFailed}</p>
          <button type="button" class="quiet" onClick={watch}>
            {strings.team.retry}
          </button>
        </div>
      </Show>
      <Show when={next() && failed() !== "older"}>
        <div class="agent-letter-action">
          <button
            type="button"
            class="quiet"
            aria-disabled={reading() === "older" ? "true" : undefined}
            onClick={() => {
              if (reading() !== "older") showOlder();
            }}
          >
            {reading() === "older" ? text.loading : text.older}
          </button>
        </div>
      </Show>
    </>
  );
}

export function AgentLettersSection(props: {
  client: CoreClient | undefined;
  supported: boolean;
  projectId: string;
  roleId: string;
  partyName: (id: string) => string | undefined;
  taskKey: (id: string) => string | undefined;
  openTask?: (key: string) => void;
  headingRef?: (heading: HTMLHeadingElement) => void;
}) {
  const heading = createUniqueId();
  return (
    <section class="agent-letters" aria-labelledby={heading}>
      <h3 id={heading} tabindex={-1} ref={props.headingRef}>
        {text.title}
      </h3>
      <Show
        when={props.client}
        keyed
        fallback={<p class="muted">{strings.usage.problems.offline}</p>}
      >
        {(client) => (
          <Show when={props.supported} fallback={<p>{text.unavailable}</p>}>
            <AgentLetters
              client={client}
              projectId={props.projectId}
              roleId={props.roleId}
              partyName={props.partyName}
              taskKey={props.taskKey}
              openTask={props.openTask}
            />
          </Show>
        )}
      </Show>
    </section>
  );
}
