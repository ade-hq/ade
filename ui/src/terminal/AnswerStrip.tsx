// ADE-723: the question an agent waits with, and buttons that answer it, over
// the phone's row of keys (docs/contracts/waiting.md 6). An answer carries the
// question's id, so it never meets another question, as a key can.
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
import { revealQuietly } from "../actions/arrival";
import { isStillStopping } from "../core/errors";
import { notConnected } from "../data/start-reason";
import { CoreError, type CoreClient } from "../ipc/client";
import type {
  Common_AdapterState,
  Common_AgentQuestion,
  Common_Waits,
} from "../ipc/wire.generated";
import { strings } from "../strings";
import { createReadPacer } from "../usage/refresh";
import { asksInTerminal, type questionTaps } from "./keys";

const text = strings.terminal.answer;
const words = strings.terminal.dialogue.composer;

/** How long the word about an answer stays. */
const TOLD_MS = 4_000;

/** A refusal of one request, or of several: then a closed one can still stand
    in the terminal. */
export type Refused = "one" | "several";
type Taps = ReturnType<typeof questionTaps>;

export const offersAnswers = (client: CoreClient) =>
  client.welcome.features.includes("agent_answer");

/** Somebody has answered the question, or the agent took it back. */
const isAnswered = (error: unknown) =>
  error instanceof CoreError &&
  error.code === "conflict" &&
  error.payload.details.reason === "question_answered";

/** Why an answer did not reach the agent, as the card says it. */
type Unsent = "silent" | "stopping";
const unsent = (error: unknown): Unsent =>
  error instanceof CoreError &&
  isStillStopping(error.code, error.payload.details)
    ? "stopping"
    : "silent";

const noteText = (note: "openFirst" | Unsent) =>
  note === "openFirst" ? words.openFirst : text[note];

function heading({ kind, tool = "" }: Common_AgentQuestion): string {
  if (kind === "question") return words.asksQuestion;
  return Object.hasOwn(text.asks, tool)
    ? text.asks[tool as keyof typeof text.asks]
    : words.permission(tool);
}

function choiceLabel({
  id,
  label,
}: Common_AgentQuestion["choices"][number]): string {
  if (id === "once") return words.allow;
  if (id === "reject") return words.deny;
  return label ?? id;
}

/** One card for each question, so the next one starts folded and unanswered. */
function QuestionCard(props: {
  id: string;
  question: Common_AgentQuestion;
  taps: Taps;
  /** Sends the answer, and says why it did not reach the agent. */
  onAnswer: (
    question: Common_AgentQuestion,
    choice: string,
  ) => Promise<Unsent | undefined>;
}) {
  const headingId = createUniqueId();
  /** The text the person has opened: another one of this question is folded. */
  const [openedText, setOpenedText] = createSignal<string>();
  const opened = () => openedText() === props.question.text;
  const [cut, setCut] = createSignal(false);
  const [sending, setSending] = createSignal(false);
  const [note, setNote] = createSignal<"openFirst" | Unsent>();
  let card!: HTMLDivElement;
  let asked!: HTMLPreElement;
  /** As in the dialogue: Deny, then Allow. */
  const choices = () =>
    props.question.kind === "permission"
      ? [...props.question.choices].reverse()
      : props.question.choices;
  /** Whether the strip leaves a part of the text out. */
  const leavesOut = () => asked.scrollHeight > asked.clientHeight + 1;

  onSettled(() => {
    const measure = () => setCut(leavesOut());
    const observer = new ResizeObserver(measure);
    observer.observe(asked);
    measure();
    // The strip takes the place of the row of keys and moves it down. By the
    // next frame it has the button that opens a long text, too.
    const frame = requestAnimationFrame(() => {
      const view = window.visualViewport;
      const end = view ? view.offsetTop + view.height : window.innerHeight;
      if (card.getBoundingClientRect().top < end)
        revealQuietly(card, { block: "nearest" });
    });
    return () => {
      cancelAnimationFrame(frame);
      observer.disconnect();
    };
  });

  async function press(choice: string, at: number) {
    if (!props.taps.goesOut("answer", props.id, at) || sending()) return;
    if (choice === "once" && leavesOut()) {
      setCut(true);
      setNote("openFirst");
      return;
    }
    setNote(undefined);
    setSending(true);
    const failed = await props.onAnswer(props.question, choice);
    setSending(false);
    setNote(failed);
  }

  return (
    <div
      class="terminal-answer"
      role="group"
      aria-labelledby={headingId}
      data-kind={props.question.kind}
      ref={(element) => (card = element)}
    >
      <p id={headingId} class="terminal-answer-heading">
        {heading(props.question)}
      </p>
      <pre
        class="terminal-answer-text"
        data-folded={opened() ? undefined : ""}
        ref={(element) => (asked = element)}
      >
        {props.question.text}
      </pre>
      <Show when={cut() && !opened()}>
        <button
          type="button"
          class="quiet terminal-answer-open"
          onClick={() => {
            setOpenedText(props.question.text);
            setNote(undefined);
          }}
        >
          {words.showWhole}
        </button>
      </Show>
      <Show
        when={props.question.choices.length > 0}
        fallback={<p class="muted">{text.inTerminal}</p>}
      >
        <Show when={props.question.others > 0}>
          <p>{text.others(props.question.others)}</p>
        </Show>
        <div class="terminal-answer-choices">
          {/* The question is read again while a finger is down: its button stays. */}
          <For each={choices()} keyed={(choice) => choice.id}>
            {(choice) => (
              <button
                type="button"
                class={choice().id === "once" ? "primary" : undefined}
                disabled={sending()}
                onPointerDown={() => props.taps.begin("answer", props.id)}
                onClick={(event) => void press(choice().id, event.timeStamp)}
              >
                <span>{choiceLabel(choice())}</span>
                <Show when={choice().detail}>
                  <span class="muted">{choice().detail}</span>
                </Show>
              </button>
            )}
          </For>
        </div>
      </Show>
      <Show when={note()}>
        {(kind) => <p role="alert">{noteText(kind())}</p>}
      </Show>
    </div>
  );
}

/** The strip of one tab. */
export function AnswerStrip(props: {
  client: CoreClient;
  terminalId: string;
  waits: Common_Waits | undefined;
  agentState: Common_AdapterState | undefined;
  taps: Taps;
  /** The person's refusal here, until they or the agent go on. */
  refused: Refused | undefined;
  onRefused: (refused: Refused | undefined) => void;
}) {
  // The same question is read again with every update of the tab: only a
  // change draws it anew, so no button goes from under a finger.
  const [question, setQuestion] = createSignal<Common_AgentQuestion | null>(
    null,
    { equals: (a, b) => JSON.stringify(a) === JSON.stringify(b) },
  );
  const [told, setTold] = createSignal<"sent" | "late">();
  let timer: ReturnType<typeof setTimeout> | undefined;
  let reads: ReturnType<typeof createReadPacer> | undefined;
  let lastWait: Common_Waits | undefined;
  let answered = 0;
  let shownNow = true;
  onCleanup(() => {
    shownNow = false;
    clearTimeout(timer);
  });

  function update(waits: Common_Waits | undefined) {
    const first = !asksInTerminal(lastWait) || lastWait?.id !== waits?.id;
    lastWait = waits;
    if (first || !asksInTerminal(waits)) setQuestion(null);
    if (asksInTerminal(waits)) void reads?.poke(!first);
  }

  createEffect(
    () => [props.client, props.terminalId] as const,
    ([client, terminal_id]) => {
      const visit = new AbortController();
      const { signal } = visit;
      const pacer = createReadPacer(0, async (background) => {
        const waiting = untrack(() => props.waits);
        const beforeAnswer = answered;
        if (!asksInTerminal(waiting)) return;
        const next = await client
          .request("agent.question", { terminal_id }, undefined, {
            background,
            read: true,
            signal,
          })
          .then(
            ({ question }) => question,
            (error: unknown) =>
              error instanceof CoreError && error.code === "not_found"
                ? null
                : undefined,
          );
        if (next === undefined) return;
        const current = untrack(() => props.waits);
        if (
          !signal.aborted &&
          beforeAnswer === answered &&
          asksInTerminal(current) &&
          current?.id === waiting?.id
        )
          setQuestion(next);
      });
      reads = pacer;
      lastWait = undefined;
      setQuestion(null);
      update(untrack(() => props.waits));
      return () => {
        reads = undefined;
        pacer.stop();
        visit.abort();
      };
    },
  );
  // An update can change the question or the number waiting after it.
  createEffect(
    () => props.waits,
    (waits) => {
      if (waits !== lastWait) update(waits);
    },
  );

  // The refused turn can still run for a moment, so the next one is the first
  // to begin after the agent stood.
  let stood = false;
  createEffect(
    () => [props.refused, props.agentState] as const,
    ([refused, state]) => {
      stood = refused !== undefined && (stood || state === "waiting_input");
      if (stood && state === "running") props.onRefused(undefined);
    },
  );

  const shown = createMemo(() => {
    const asked = question();
    return asked && asked.id === props.waits?.id ? asked : null;
  });

  function tell(kind: "sent" | "late") {
    setTold(kind);
    clearTimeout(timer);
    timer = setTimeout(() => setTold(undefined), TOLD_MS);
  }

  async function answer(
    asked: Common_AgentQuestion,
    choice: string,
  ): Promise<Unsent | undefined> {
    const { client, terminalId: terminal_id } = props;
    const close = () => {
      answered++;
      setQuestion((now) => (now?.id === asked.id ? null : now));
    };
    try {
      await client.request("agent.answer", {
        terminal_id,
        id: asked.id,
        choice,
      });
    } catch (error) {
      if (!isAnswered(error))
        return notConnected(error) ? undefined : unsent(error);
      if (!shownNow) return undefined;
      tell("late");
      close();
      if (client === props.client && terminal_id === props.terminalId)
        void reads?.poke(false);
      return undefined;
    }
    if (!shownNow) return undefined;
    if (choice === "reject") {
      setTold(undefined);
      props.onRefused(asked.others > 0 ? "several" : "one");
    } else {
      tell("sent");
      props.onRefused(undefined);
    }
    close();
    return undefined;
  }

  const line = () => {
    if (shown()) return "";
    const last = told();
    if (last) return text[last];
    return props.refused ? text.refused[props.refused] : "";
  };

  return (
    <>
      <Show when={shown()}>
        {(asked) => (
          <Show when={asked().id} keyed>
            {(id) => (
              <QuestionCard
                id={id}
                question={asked()}
                taps={props.taps}
                onAnswer={answer}
              />
            )}
          </Show>
        )}
      </Show>
      <p class="terminal-answer-line" role="status">
        {line()}
      </p>
    </>
  );
}
