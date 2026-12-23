// A permission request of a role that runs in «Писать в диалоге» (adapters.md
// 13.6): what the agent wants to do, and the owner's answer. The composer of
// the dialogue shows it, and so does the role's row in «Ждёт вас».
import {
  For,
  Show,
  createEffect,
  createMemo,
  createSignal,
  createUniqueId,
  onCleanup,
} from "solid-js";
import type { CoreClient } from "../ipc/client";
import type { Args } from "../ipc/wire";
import type { Common_Terminal } from "../ipc/wire.generated";
import { strings } from "../strings";
import { ManagedQuestion } from "./ManagedQuestion";
import {
  agentQuestions,
  isAnswered,
  noAnswer,
  sentAnswers,
  type AnswerDraft,
} from "./agent-question";
import {
  approvalInput,
  approvalRefusal,
  asksQuestion,
  blankSigns,
  leavesSandbox,
  outlinedInput,
  sizeShown,
  type Approval,
  type ApprovalField,
} from "./approval-input";
import {
  keepRequest,
  keptRequest,
  loadWhole,
  type Loaded,
  type ReadPart,
} from "./whole-input";
import "./dialogue.css";

const text = strings.terminal.dialogue.composer;
const size = (bytes: number) => strings.handover.size(sizeShown(bytes));

type Action = Args<"dialogue.turn">["action"];
type Decision = Extract<Action, { kind: "decide" | "allow" }>;
type InputRead = Extract<Action, { kind: "input" }>;

/** A text with nothing to see: named, then shown by signs, outside the value's
    own box, so neither is read as the text itself. */
function BlankText(props: { value: string }) {
  const blank = createMemo(() => blankSigns(props.value));
  return (
    <>
      <p class="muted managed-approval-blank">
        {!props.value
          ? text.emptyText
          : blank().counts.every(({ kind }) => ["space", "line"].includes(kind))
            ? text.onlySpaces
            : text.onlyBlanks}
      </p>
      <Show when={props.value}>
        <p class="managed-approval-signs" aria-hidden="true" translate="no">
          {blank().signs}
        </p>
        <p class="muted managed-approval-counts">
          {blank()
            .counts.map(({ kind, sign, count }) =>
              text.blankCount[kind](sign, count),
            )
            .join(", ")}
        </p>
      </Show>
    </>
  );
}

function StartOnly(props: { bytes: number | undefined }) {
  return (
    <Show when={props.bytes}>
      {(bytes) => (
        <p class="muted managed-approval-start">
          {text.startOf(size(bytes()))}
        </p>
      )}
    </Show>
  );
}

function RequestFields(props: {
  id?: string;
  fields: readonly ApprovalField[];
}) {
  return (
    <dl id={props.id} class="managed-approval-fields">
      <For each={props.fields}>
        {(field) => (
          <div>
            <dt translate="no">{field.name}</dt>
            <dd>
              <Show
                when={field.value.trim()}
                fallback={<BlankText value={field.value} />}
              >
                <pre>{field.value}</pre>
              </Show>
              <StartOnly bytes={field.bytes} />
            </dd>
          </div>
        )}
      </For>
    </dl>
  );
}

type ApprovalProps = {
  approval: Approval;
  disabled: boolean;
  onDecide: (decision: Decision) => void;
  onRead: (part: InputRead) => ReturnType<ReadPart>;
};

/** One card for each request, so the next one starts folded and unanswered. */
export function ManagedApproval(props: ApprovalProps) {
  return (
    <Show when={props.approval.request_id} keyed>
      {(requestId) => (
        <RequestCard
          requestId={requestId}
          approval={props.approval}
          disabled={props.disabled}
          onDecide={props.onDecide}
          onRead={props.onRead}
        />
      )}
    </Show>
  );
}

function RequestCard(props: ApprovalProps & { requestId: string }) {
  const wholeId = createUniqueId();
  const kept = keptRequest(props.requestId);
  // The same request is read again every second: only new words draw it anew.
  const tool = createMemo(() => props.approval.tool);
  const raw = createMemo(() => props.approval.input);
  const outline = createMemo(() => props.approval.fields, {
    equals: (a, b) => JSON.stringify(a) === JSON.stringify(b),
  });
  const bytes = () => props.approval.input_bytes ?? 0;

  const [opened, setOpened] = createSignal(kept.opened);
  const [loaded, setLoaded] = createSignal<Loaded>(kept.loaded);
  const [reading, setReading] = createSignal<
    "loading" | "ended" | "failed" | null
  >(null);
  const [answers, setAnswers] = createSignal<readonly AnswerDraft[]>(
    kept.answers ?? [],
  );
  let shownNow = true;
  onCleanup(() => {
    shownNow = false;
  });

  /** The input's whole text, once the page has it. */
  const whole = createMemo(() => {
    if (!outline()) return raw();
    const { text, next } = loaded();
    return next === null ? text : null;
  });
  const input = createMemo(() => {
    const fields = outline();
    const text = whole();
    return fields && (text === null || !opened())
      ? outlinedInput(tool(), fields)
      : approvalInput(tool(), text ?? raw());
  });
  const questions = createMemo(() => {
    const text = whole();
    return props.approval.allow_after === "answers" && text !== null
      ? agentQuestions(text)
      : null;
  });

  // The whole text must be here, and every question answered, before an allow.
  const canAllow = () => {
    if (props.approval.can_allow) return true;
    if (whole() === null) return false;
    return props.approval.allow_after === "whole" || questions() !== null;
  };
  const complete = () =>
    questions()?.every((_, at) => isAnswered(answers()[at] ?? noAnswer)) ??
    true;
  const refusal = () => {
    const { can_allow, allow_after } = props.approval;
    if (can_allow || (allow_after && (whole() === null || canAllow())))
      return null;
    return approvalRefusal(tool(), raw(), outline() !== undefined);
  };

  function open(next: boolean) {
    setOpened(next);
    keepRequest(props.requestId, { opened: next });
  }

  async function load() {
    if (reading() === "loading") return;
    setReading("loading");
    const { requestId, onRead } = props;
    const outcome = await loadWhole(
      (offset) => onRead({ kind: "input", request_id: requestId, offset }),
      requestId,
      bytes(),
      loaded(),
      () => shownNow,
      (next) => {
        setLoaded(next);
        keepRequest(requestId, { loaded: next });
      },
    );
    if (outcome === "left") return;
    setReading(outcome === "whole" ? null : outcome);
    if (outcome === "whole") open(true);
  }

  const answered = (next: AnswerDraft[]) => {
    setAnswers(next);
    keepRequest(props.requestId, { answers: next });
  };

  const allow = () => {
    const request_id = props.requestId;
    const asked = questions();
    props.onDecide(
      props.approval.can_allow
        ? { kind: "decide", request_id, allow: true }
        : {
            kind: "allow",
            request_id,
            input_bytes: bytes(),
            ...(asked && {
              answers: sentAnswers(
                asked.map((_, at) => answers()[at] ?? noAnswer),
              ),
            }),
          },
    );
  };

  return (
    <div class="managed-approval">
      <p>
        {asksQuestion(tool()) ? text.asksQuestion : text.permission(tool())}
      </p>
      <Show when={refusal()}>
        {(reason) => (
          <p class="managed-approval-refusal">{text.cannotAllow[reason()]}</p>
        )}
      </Show>
      <Show
        when={questions()}
        fallback={
          <Show when={input()} fallback={<pre>{raw()}</pre>}>
            {(input) => (
              <>
                <Show when={leavesSandbox(input())}>
                  <p class="managed-approval-outside">{text.outsideSandbox}</p>
                </Show>
                <Show
                  when={input().main}
                  fallback={<RequestFields fields={input().others} />}
                >
                  {(main) => (
                    <>
                      <pre class="managed-approval-main">{main()}</pre>
                      <StartOnly bytes={input().mainBytes} />
                      <Show when={input().others.length > 0}>
                        <p class="muted managed-approval-others">
                          {text.requestMore(
                            input()
                              .others.map(({ name }) => name)
                              .join(", "),
                          )}
                        </p>
                      </Show>
                    </>
                  )}
                </Show>
                <Show when={outline()}>
                  <p class="muted managed-approval-size">
                    {text.requestSize(size(bytes()))}
                  </p>
                </Show>
                {/* A cut request opens once its text is here; a whole one has
                    something to open only where a field was left out. */}
                <Show
                  when={
                    outline()
                      ? props.approval.allow_after
                      : input().main !== null && input().others.length > 0
                  }
                >
                  <button
                    type="button"
                    class="quiet managed-approval-toggle"
                    aria-controls={
                      opened() && input().main !== null ? wholeId : undefined
                    }
                    aria-expanded={opened() ? "true" : "false"}
                    aria-busy={reading() === "loading" ? "true" : undefined}
                    onClick={() =>
                      whole() === null ? void load() : open(!opened())
                    }
                  >
                    {opened()
                      ? text.requestLess
                      : outline()
                        ? text.showWhole
                        : text.requestWhole}
                  </button>
                  <Show when={opened() && input().main !== null}>
                    <RequestFields id={wholeId} fields={input().others} />
                  </Show>
                </Show>
              </>
            )}
          </Show>
        }
      >
        {(asked) => (
          <ManagedQuestion
            questions={asked()}
            answers={answers()}
            disabled={props.disabled}
            onAnswers={answered}
          />
        )}
      </Show>
      <div class="managed-approval-reading" role="status">
        <Show when={reading()}>
          {(state) => (
            <p>
              {state() === "loading"
                ? text.loadingWhole(
                    size(loaded().next ?? bytes()),
                    size(bytes()),
                  )
                : state() === "ended"
                  ? text.requestEnded
                  : text.wholeFailed}
            </p>
          )}
        </Show>
      </div>
      <Show when={props.approval.allow_after && whole() === null}>
        <p class="muted managed-approval-hint">{text.openFirst}</p>
      </Show>
      <Show when={questions() && !complete()}>
        <p class="muted managed-approval-hint">{text.answerAll}</p>
      </Show>
      <div class="managed-actions">
        <button
          type="button"
          class="quiet"
          disabled={props.disabled}
          onClick={() =>
            props.onDecide({
              kind: "decide",
              request_id: props.requestId,
              allow: false,
            })
          }
        >
          {text.deny}
        </button>
        <Show when={canAllow()}>
          <button
            type="button"
            class="primary"
            disabled={props.disabled || !complete()}
            onClick={allow}
          >
            {questions() ? text.answer : text.allow}
          </button>
        </Show>
      </div>
    </div>
  );
}

const ask = (
  client: CoreClient,
  id: string,
  generation: number,
  action: Action,
) =>
  client.request("dialogue.turn", {
    terminal_id: id,
    expect_generation: generation,
    action,
  });

/**
 * Whether the request of a folded row is a question. The terminal does not say
 * what waits in it, and no event tells of a request that follows another, so
 * it is read now and then; an open row's card reads it itself and says `heard`.
 */
export function createAsksQuestion(
  client: () => CoreClient | undefined,
  terminal: () => Common_Terminal,
) {
  const [asks, setAsks] = createSignal(false);
  const heard = (request: Approval) => setAsks(asksQuestion(request.tool));
  createEffect(
    () => [client(), terminal().id, terminal().generation] as const,
    ([client, id, generation]) => {
      if (!client) return;
      let disposed = false;
      let timer: ReturnType<typeof setTimeout> | undefined;
      const read = async () => {
        try {
          const { approval } = await ask(client, id, generation, {
            kind: "status",
          });
          if (!disposed && approval) heard(approval);
        } catch {
          // The row keeps what it said; its card tells of a failed read.
        } finally {
          if (!disposed) timer = setTimeout(() => void read(), 5000);
        }
      };
      void read();
      return () => {
        disposed = true;
        clearTimeout(timer);
      };
    },
  );
  return { asks, heard };
}

/**
 * The request that waits in a tab now, outside its dialogue. The core keeps
 * it and publishes no event for its content, so it is read while on screen,
 * as the composer does.
 */
export function ManagedRequest(props: {
  client: CoreClient;
  terminal: Common_Terminal;
  /** Hears each request that is shown. */
  onRequest?: (request: Approval) => void;
}) {
  const [approval, setApproval] = createSignal<Approval | null>(null);
  const [sending, setSending] = createSignal(false);
  const [failed, setFailed] = createSignal<"read" | "answer" | null>(null);
  // A status read that began before an answer says nothing about it.
  let answers = 0;

  const show = (next: Approval | null) => {
    setApproval(next);
    if (next) props.onRequest?.(next);
  };

  createEffect(
    () => [props.client, props.terminal.id, props.terminal.generation] as const,
    ([client, id, generation]) => {
      let disposed = false;
      let timer: ReturnType<typeof setTimeout> | undefined;
      const read = async () => {
        const before = answers;
        const current = () => !disposed && before === answers;
        try {
          const status = await ask(client, id, generation, { kind: "status" });
          if (current()) {
            show(status.approval);
            setFailed((shown) => (shown === "read" ? null : shown));
          }
        } catch {
          if (current()) setFailed("read");
        } finally {
          if (!disposed) timer = setTimeout(() => void read(), 1000);
        }
      };
      void read();
      return () => {
        disposed = true;
        clearTimeout(timer);
      };
    },
  );

  async function decide(decision: Decision) {
    if (sending()) return;
    answers++;
    setSending(true);
    setFailed(null);
    try {
      const { id, generation } = props.terminal;
      const next = await ask(props.client, id, generation, decision);
      show(next.approval);
    } catch {
      setFailed("answer");
    } finally {
      answers++;
      setSending(false);
    }
  }

  return (
    <>
      <Show when={approval()}>
        {(request) => (
          <ManagedApproval
            approval={request()}
            disabled={sending()}
            onDecide={(decision) => void decide(decision)}
            onRead={async (part) => {
              const { id, generation } = props.terminal;
              return (await ask(props.client, id, generation, part)).input_part;
            }}
          />
        )}
      </Show>
      <Show when={failed()}>
        {(reason) => (
          <p role="alert">
            {reason() === "read"
              ? strings.waiting.requestUnread
              : text.actionFailed}
          </p>
        )}
      </Show>
    </>
  );
}
