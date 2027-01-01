import {
  For,
  Show,
  createEffect,
  createSignal,
  createUniqueId,
  onCleanup,
} from "solid-js";
import { CoreError, prepareOperation, type CoreClient } from "../ipc/client";
import type { Result } from "../ipc/wire";
import type {
  Owner_pages_link as Link,
  Owner_pages_media_attachment as Attachment,
  Owner_pages_proposal as Proposal,
  Owner_pages_round as Round,
  Owner_pages_verdict as Verdict,
} from "../ipc/wire.generated";
import { language, strings } from "../strings";
import { KeyText } from "./parts";
import { createAnswerView } from "../core/parts";
import { useNotice } from "../shell/notice";
import { useWaiting } from "../waiting/waiting";
import { HeldAnswerLine } from "./HeldAnswerLine";
import { followAnswer } from "./answer-way";
import { createHeldAnswer } from "./held-answer";
import { showWithButton } from "./line-view";

const text = strings.ownerPages;

/**
 * The areas with a name in the interface; the roles' names where they match.
 * Read at each call, since the language can change.
 */
const topicNames = (): Record<string, string> => ({
  ...strings.team.roleForm.areas,
  product: text.product,
});

export function ownerTopicName(topic: string) {
  const names = topicNames();
  if (Object.hasOwn(names, topic)) return names[topic]!;
  return topic.charAt(0).toUpperCase() + topic.slice(1).replaceAll("-", " ");
}

export function ownerPageDate(value: string | number) {
  const date = new Date(value);
  const dayOnly =
    typeof value === "string" && /^\d{4}-\d{2}-\d{2}$/.test(value);
  const year = dayOnly ? date.getUTCFullYear() : date.getFullYear();
  return new Intl.DateTimeFormat(language(), {
    day: "numeric",
    month: "short",
    year: year === new Date().getFullYear() ? undefined : "numeric",
    ...(dayOnly ? { timeZone: "UTC" } : { hour: "numeric", minute: "2-digit" }),
  }).format(date);
}

export function OwnerLinks(props: { links: readonly Link[] }) {
  return (
    <Show when={props.links.length > 0}>
      <ul class="owner-pages-links">
        <For each={props.links}>
          {(link) => (
            <li>
              <a href={link.url} target="_blank" rel="noreferrer">
                <KeyText text={link.label} />
              </a>
            </li>
          )}
        </For>
      </ul>
    </Show>
  );
}

export type Draft = { words: string; changed: boolean; roundKey?: string };
export type VerdictOperation = ReturnType<
  typeof prepareOperation<"proposal.verdict">
>;

/**
 * The answers that the core has not replied to yet. The card of a proposal moves to
 * another list once it is answered, which can come before the reply, and is made
 * anew there.
 */
const [sending, setSending] = createSignal<ReadonlySet<VerdictOperation>>(
  new Set<VerdictOperation>(),
);
function onItsWay(operation: VerdictOperation, goes: boolean) {
  setSending((previous) => {
    const next = new Set(previous);
    if (goes) next.add(operation);
    else next.delete(operation);
    return next;
  });
}

export function ProposalCard(props: {
  proposal(): Proposal | undefined;
  client(): CoreClient;
  draft: Map<string, Draft>;
  pending(): VerdictOperation | undefined;
  setPending(operation: VerdictOperation | undefined): void;
  onChanged(): void;
}) {
  const id = props.proposal()?.id ?? "";
  const wordsId = createUniqueId();
  const [detail, setDetail] = createSignal(false);
  const [words, setWords] = createSignal(props.draft.get(id)?.words ?? "");
  const [selected, setSelected] = createSignal<string>();
  const selectedOption = () =>
    props
      .proposal()
      ?.current_round.options.find((option) => option.id === selected());
  const requiresComment = () => selectedOption()?.action === "rework";
  const roundKey = () => {
    const round = props.proposal()?.current_round;
    return round && `${round.number}:${round.verdict?.revision ?? 0}`;
  };
  const isStale = (draft: Draft | undefined) =>
    Boolean(draft && (draft.changed || draft.roundKey !== roundKey()));
  // The person's own answer, still on its way, has made the round another one.
  const [changed, setChanged] = createSignal(
    !props.pending() && isStale(props.draft.get(id)),
  );
  const [problem, setProblem] = createSignal("");
  const pending = props.pending;
  const busy = () => {
    const operation = pending();
    return !!operation && sending().has(operation);
  };
  const answer = createAnswerView(problem, busy);
  const notice = useNotice();
  const waiting = useWaiting();
  const askerTab = () => {
    const proposal = props.proposal();
    const role = proposal?.asked_by.role_id;
    return proposal && role
      ? waiting?.roleTab(proposal.project_id, role)
      : undefined;
  };
  // An answer that is sent once more names what was read before the first press.
  const held = createHeldAnswer(() => (pending() ? undefined : askerTab()));
  let saves: HTMLButtonElement | undefined;
  const lineId = createUniqueId();
  const [history, setHistory] = createSignal<Result<"proposal.get">>();
  const [historyLoading, setHistoryLoading] = createSignal(false);
  const [historyProblem, setHistoryProblem] = createSignal(false);
  let requestNumber = 0;
  let active = true;
  onCleanup(() => {
    active = false;
    requestNumber++;
  });

  function storeDraft(next: string, stale = changed()) {
    props.draft.set(id, { words: next, changed: stale, roundKey: roundKey() });
    if (active) {
      setWords(next);
      setChanged(stale);
    }
  }

  let previous: string | undefined;
  createEffect(roundKey, (revision) => {
    if (previous && revision !== previous && !pending() && selected()) {
      setSelected(undefined);
      storeDraft(words(), true);
    }
    previous = revision;
  });

  let waited = false;
  createEffect(pending, (operation) => {
    if (waited && !operation) {
      // Perhaps another card of this proposal has sent it.
      const draft = props.draft.get(id);
      setWords(draft?.words ?? "");
      setChanged(isStale(draft));
    }
    waited = !!operation;
  });

  async function save() {
    const shown = held.shown();
    if (busy()) return;
    const proposal = props.proposal();
    if (!proposal) return;
    const round = proposal.current_round;
    let operation = pending();
    if (!operation) {
      const option = selectedOption();
      if (!option) return;
      if (option.action === "rework" && !words().trim()) {
        answer.pressed();
        setProblem(text.reworkWords);
        return;
      }
      operation = prepareOperation("proposal.verdict", {
        project_id: proposal.project_id,
        proposal_id: proposal.id,
        round: round.number,
        expected_verdict_revision: round.verdict?.revision ?? 0,
        option_id: option.id,
        words: words(),
        ...(shown ? { held_shown: shown } : {}),
      });
      props.setPending(operation);
    }
    const role = proposal.asked_by.role_id;
    const way = followAnswer({
      client: () => waiting?.client(),
      tab: () =>
        role ? waiting?.roleTab(proposal.project_id, role) : undefined,
      isIt: ({ proposal_verdict: verdict }) =>
        verdict?.proposal_id === proposal.id &&
        verdict.round === round.number &&
        verdict.revision > (round.verdict?.revision ?? 0),
      notice,
    });
    onItsWay(operation, true);
    setProblem("");
    try {
      const { kept, letters_held } = await operation.attempt(props.client());
      props.setPending(undefined);
      props.draft.delete(id);
      if (active) {
        setSelected(undefined);
        setWords("");
        setChanged(false);
      }
      if (kept) way.waits({ kept, held: letters_held });
      else way.ends();
      props.onChanged();
    } catch (error) {
      way.ends();
      if (error instanceof CoreError) {
        props.setPending(undefined);
        if (
          error.payload.details.reason === "stale_round" ||
          error.payload.details.reason === "stale_verdict"
        ) {
          storeDraft(words(), true);
          if (active) setSelected(undefined);
          props.onChanged();
        } else if (active) setProblem(text.saveFailed);
      } else if (active) {
        setProblem(text.retryVerdict);
      }
    } finally {
      onItsWay(operation, false);
    }
  }

  async function openHistory(number: number, cursor?: string) {
    const proposal = props.proposal();
    if (!proposal) return;
    const request = ++requestNumber;
    if (!cursor) setHistory(undefined);
    setHistoryProblem(false);
    setHistoryLoading(true);
    try {
      const reply = await props.client().request("proposal.get", {
        project_id: proposal.project_id,
        proposal_id: proposal.id,
        round: number,
        verdict_cursor: cursor,
      });
      if (request !== requestNumber) return;
      setHistory((previous) => ({
        ...reply,
        verdict_history: cursor
          ? [...(previous?.verdict_history ?? []), ...reply.verdict_history]
          : reply.verdict_history,
      }));
    } catch {
      if (request === requestNumber) setHistoryProblem(true);
    } finally {
      if (request === requestNumber) setHistoryLoading(false);
    }
  }

  function closeHistory() {
    requestNumber++;
    setHistory(undefined);
    setHistoryLoading(false);
    setHistoryProblem(false);
  }

  const locked = () => busy() || !!pending();
  return (
    <Show when={props.proposal()}>
      {(proposal) => {
        const round = () => proposal().current_round;
        const hasEarlier = () =>
          !!proposal().asked_by.role_id && round().number > 1;
        return (
          <article class="owner-page-card">
            <header class="owner-pages-stack tight">
              <h3>
                <KeyText text={proposal().title} />
              </h3>
              <div class="owner-pages-meta">
                <span>
                  <KeyText
                    text={[
                      ownerTopicName(proposal().area),
                      proposal().asked_by.label,
                      `${text.round}\u00a0${round().number}`,
                    ].join("\u00a0· ")}
                  />
                  {"\u00a0· "}
                  <time datetime={round().submitted_at}>
                    {ownerPageDate(round().submitted_at)}
                  </time>
                </span>
              </div>
            </header>
            <Show when={round().verdict}>
              {(verdict) => (
                <VerdictSummary round={round()} verdict={verdict()} />
              )}
            </Show>
            <Show
              when={
                detail() ||
                proposal().state === "open" ||
                !!pending() ||
                changed()
              }
            >
              <RoundContent
                client={props.client}
                project={proposal().project_id}
                proposal={proposal().id}
                round={round()}
              />
              <fieldset class="owner-pages-verdict" disabled={locked()}>
                <legend>
                  {round().verdict ? text.changeVerdict : text.chooseVerdict}
                </legend>
                <div class="owner-pages-row">
                  <For each={round().options}>
                    {(option) => (
                      <button
                        type="button"
                        class="owner-page-button"
                        aria-pressed={
                          selected() === option.id ? "true" : "false"
                        }
                        onClick={() => {
                          setSelected(option.id);
                          setProblem("");
                          storeDraft(words(), false);
                          if (held.line()) showWithButton(lineId, saves);
                        }}
                      >
                        {/* One item of the button's flex row. */}
                        <span>
                          <KeyText text={option.label} />
                        </span>
                      </button>
                    )}
                  </For>
                </div>
                <label for={wordsId}>
                  {requiresComment()
                    ? text.requiredComment
                    : text.optionalComment}
                </label>
                <textarea
                  id={wordsId}
                  rows={3}
                  maxlength={2000}
                  required={requiresComment()}
                  value={words()}
                  onInput={(event) => storeDraft(event.currentTarget.value)}
                />
              </fieldset>
              <Show when={changed()}>
                <p role="status">{text.stale}</p>
              </Show>
              <button
                ref={(element) => {
                  saves = element;
                  held.pressedBy(element);
                }}
                type="button"
                class="owner-page-button owner-page-primary"
                disabled={busy() || (!pending() && !selected())}
                aria-describedby={held.line() ? lineId : undefined}
                onClick={() => void save()}
              >
                {busy()
                  ? text.saving
                  : pending()
                    ? text.retrySave
                    : text.saveVerdict}
              </button>
              {/* Below it, so that the button stays where the finger goes. */}
              <HeldAnswerLine id={lineId} held={held} />
              <Show when={problem()}>
                {(message) => (
                  <p class="press-answer" role="alert" ref={answer.place}>
                    {message()}
                  </p>
                )}
              </Show>
            </Show>
            <div class="owner-pages-row">
              <Show
                when={
                  proposal().state === "answered" && !changed() && !pending()
                }
              >
                <button
                  type="button"
                  class="owner-page-button"
                  aria-expanded={detail() ? "true" : "false"}
                  onClick={() => setDetail((value) => !value)}
                >
                  {detail() ? text.hideRound : text.openRound}
                </button>
              </Show>
              <Show when={round().verdict || hasEarlier()}>
                <button
                  type="button"
                  class="owner-page-button"
                  aria-expanded={history() ? "true" : "false"}
                  disabled={historyLoading()}
                  onClick={() =>
                    history()
                      ? closeHistory()
                      : void openHistory(round().number)
                  }
                >
                  {history() ? text.hideHistory : text.roundHistory}
                </button>
              </Show>
            </div>
            <Show when={historyProblem()}>
              <p role="alert">{text.loadFailed}</p>
            </Show>
            <Show when={historyLoading()}>
              <p role="status">{text.loading}</p>
            </Show>
            <Show when={history()}>
              {(page) => (
                <section class="owner-pages-history">
                  <div class="owner-pages-row">
                    <h4>
                      {text.round} {page().round.number}
                    </h4>
                    <Show when={hasEarlier() && page().round.number > 1}>
                      <button
                        type="button"
                        class="owner-page-button"
                        onClick={() =>
                          void openHistory(page().round.number - 1)
                        }
                      >
                        {text.previousRound}
                      </button>
                    </Show>
                    <Show when={page().round.number < round().number}>
                      <button
                        type="button"
                        class="owner-page-button"
                        onClick={() =>
                          void openHistory(page().round.number + 1)
                        }
                      >
                        {text.nextRound}
                      </button>
                    </Show>
                  </div>
                  <Show when={page().round.number !== round().number}>
                    <RoundContent
                      client={props.client}
                      project={proposal().project_id}
                      proposal={proposal().id}
                      round={page().round}
                    />
                  </Show>
                  <For each={page().verdict_history}>
                    {(verdict) => (
                      <VerdictSummary round={page().round} verdict={verdict} />
                    )}
                  </For>
                  <Show when={page().next_verdict_cursor}>
                    {(cursor) => (
                      <button
                        type="button"
                        class="owner-page-button"
                        disabled={historyLoading()}
                        onClick={() =>
                          void openHistory(page().round.number, cursor())
                        }
                      >
                        {text.more}
                      </button>
                    )}
                  </Show>
                </section>
              )}
            </Show>
          </article>
        );
      }}
    </Show>
  );
}

function VerdictSummary(props: { round: Round; verdict: Verdict }) {
  return (
    <div class="owner-pages-verdict-summary">
      <strong>
        <KeyText
          text={
            props.round.options.find(
              (choice) => choice.id === props.verdict.option_id,
            )?.label ?? props.verdict.option_id
          }
        />
      </strong>
      <div class="owner-pages-meta">
        <span>
          {text.revision} {props.verdict.revision}
        </span>
        <span>
          {props.verdict.by.surface === "phone"
            ? text.ownerPhone
            : text.ownerDesktop}
        </span>
        <time datetime={props.verdict.at}>
          {ownerPageDate(props.verdict.at)}
        </time>
      </div>
      <Show when={props.verdict.words}>
        <blockquote>
          <KeyText text={props.verdict.words} />
        </blockquote>
      </Show>
    </div>
  );
}

function RoundContent(props: {
  client(): CoreClient;
  project: string;
  proposal: string;
  round: Round;
}) {
  return (
    <>
      <p class="owner-pages-description">
        <KeyText text={props.round.description} />
      </p>
      <OwnerLinks links={props.round.links} />
      <Show when={props.round.media.length}>
        <div class="owner-pages-media">
          <For each={props.round.media.map((item) => item.id)}>
            {(id) => {
              const media = () =>
                props.round.media.find((item) => item.id === id);
              return (
                <Show when={media()}>
                  {(item) => (
                    <RoundMedia
                      client={props.client}
                      project={props.project}
                      proposal={props.proposal}
                      round={props.round.number}
                      media={item()}
                    />
                  )}
                </Show>
              );
            }}
          </For>
        </div>
      </Show>
    </>
  );
}

function RoundMedia(props: {
  client(): CoreClient;
  project: string;
  proposal: string;
  round: number;
  media: Attachment;
}) {
  const [target, setTarget] = createSignal<HTMLElement>();
  const [url, setUrl] = createSignal<string>();
  const [loading, setLoading] = createSignal(false);
  const [problem, setProblem] = createSignal(false);
  const image = () => props.media.media_type.startsWith("image/");
  const audio = () => props.media.media_type.startsWith("audio/");
  let controller: AbortController | undefined;
  let objectUrl: string | undefined;

  const cancel = () => {
    controller?.abort();
    if (objectUrl) URL.revokeObjectURL(objectUrl);
  };
  onCleanup(cancel);

  async function load() {
    if (loading() || url()) return;
    const live = props.client();
    const controllerForRead = new AbortController();
    controller = controllerForRead;
    setLoading(true);
    setProblem(false);
    try {
      const chunks: Uint8Array<ArrayBuffer>[] = [];
      let offset: number | null = 0;
      while (offset !== null) {
        const chunk: Result<"proposal.media.read"> = await live.request(
          "proposal.media.read",
          {
            project_id: props.project,
            proposal_id: props.proposal,
            round: props.round,
            media_id: props.media.id,
            offset,
          },
        );
        if (controllerForRead.signal.aborted) return;
        const binary = atob(chunk.data);
        if (
          chunk.offset !== offset ||
          offset + binary.length > props.media.size_bytes ||
          (chunk.next_offset !== null &&
            (binary.length === 0 ||
              chunk.next_offset !== offset + binary.length))
        ) {
          throw new Error("Invalid media range");
        }
        chunks.push(Uint8Array.from(binary, (char) => char.charCodeAt(0)));
        offset = chunk.next_offset;
      }
      if (
        chunks.reduce((size, chunk) => size + chunk.length, 0) !==
        props.media.size_bytes
      )
        throw new Error("Incomplete media");
      objectUrl = URL.createObjectURL(
        new Blob(chunks, { type: props.media.media_type }),
      );
      setUrl(objectUrl);
    } catch {
      if (!controllerForRead.signal.aborted) setProblem(true);
    } finally {
      if (!controllerForRead.signal.aborted) setLoading(false);
    }
  }

  createEffect(target, (node) => {
    if (!node || !image()) return;
    const observer = new IntersectionObserver((entries) => {
      if (entries.some((entry) => entry.isIntersecting)) {
        observer.disconnect();
        void load();
      }
    });
    observer.observe(node);
    onCleanup(() => observer.disconnect());
  });

  const label = () => props.media.label ?? props.media.name;
  return (
    <figure ref={setTarget}>
      <figcaption>
        <span>{label()}</span>
        <span class="owner-pages-meta">
          {text.mediaViews[props.media.view]}{" "}
          {props.media.before ? text.before : ""}
        </span>
      </figcaption>
      <Show
        when={url()}
        fallback={
          <Show when={!image() || problem()}>
            <button
              class="owner-page-button"
              type="button"
              disabled={loading()}
              onClick={() => void load()}
            >
              {loading()
                ? text.loading
                : problem()
                  ? text.retryMedia
                  : text.openMedia}
            </button>
          </Show>
        }
      >
        {(src) => (
          <Show
            when={image()}
            fallback={
              <Show
                when={audio()}
                fallback={
                  <video
                    controls
                    playsinline
                    preload="metadata"
                    src={src()}
                    onError={() => setProblem(true)}
                  />
                }
              >
                <audio
                  controls
                  preload="metadata"
                  src={src()}
                  onError={() => setProblem(true)}
                />
              </Show>
            }
          >
            <img src={src()} alt={label()} onError={() => setProblem(true)} />
          </Show>
        )}
      </Show>
      <Show when={image() && loading()}>
        <span role="status">{text.loading}</span>
      </Show>
      <Show when={problem()}>
        <span role="alert">{text.mediaFailed}</span>
      </Show>
    </figure>
  );
}
