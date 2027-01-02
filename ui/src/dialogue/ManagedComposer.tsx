import {
  For,
  Show,
  createEffect,
  createMemo,
  createSignal,
  createUniqueId,
  onCleanup,
} from "solid-js";
import { notConnected } from "../data/start-reason";
import { handedIn } from "../core/handed-in";
import { CoreError, type CoreClient } from "../ipc/client";
import type { Args, Result } from "../ipc/wire";
import type { Common_Terminal } from "../ipc/wire.generated";
import { strings } from "../strings";
import { ManagedApproval } from "./ManagedApproval";
import { dropAnswers } from "./kept-answers";

const text = strings.terminal.dialogue.composer;
type Action = Args<"dialogue.turn">["action"];
type TurnStatus = Result<"dialogue.turn">;
export type ManagedActivity = {
  client: CoreClient | undefined;
  terminalId: string;
  generation: number;
  session: string;
  status: TurnStatus | undefined;
  sending: boolean;
};
type Attempt = { id: string; text: string; scope: string };
/** A message asked back from the queue whose text has not come yet. */
type Taking = { id: string; scope: string; claim?: string };
type Draft = {
  text: string;
  attempt?: Attempt | undefined;
  taking?: Taking | undefined;
};

/** What the core takes as one message (adapters.md 13.6). */
const MESSAGE_LENGTH = 16_384;

export function ManagedComposer(props: {
  client: () => CoreClient | undefined;
  terminal: Common_Terminal;
  terminalId: string;
  /** A start of the stopped agent was asked for and is on its way. */
  starting: boolean;
  onActivity?: (activity: ManagedActivity | undefined) => void;
}) {
  const key = `ade.managed-draft.${props.terminalId}`;
  const fieldId = createUniqueId();
  const [draft, setDraft] = createSignal<Draft>(readDraft(key));
  const [observed, setObserved] = createSignal<{
    status: TurnStatus;
    client: CoreClient;
    generation: number;
    session: string;
  }>();
  const view = () => {
    const reading = observed();
    return reading &&
      reading.client === props.client() &&
      reading.generation === props.terminal.generation &&
      reading.session === scope()
      ? reading.status
      : undefined;
  };
  const waiting = createMemo(() => {
    const rows = view()?.waiting ?? [];
    return [
      ...rows.filter((row) => !row.previous),
      ...rows.filter((row) => row.previous),
    ];
  });
  const [sending, setSending] = createSignal(false);
  const [failed, setFailed] = createSignal(false);
  const [checked, setChecked] = createSignal<string>();
  const [approvalError, setApprovalError] = createSignal(false);
  const [alreadySent, setAlreadySent] = createSignal(false);
  const [changed, setChanged] = createSignal(false);
  let field: HTMLTextAreaElement | undefined;
  const scope = () =>
    props.terminal.agent?.session.id ?? String(props.terminal.generation);
  createEffect(
    () => ({
      client: props.client(),
      terminalId: props.terminalId,
      generation: props.terminal.generation,
      session: scope(),
      status: view(),
      sending: sending(),
    }),
    (activity) => props.onActivity?.(activity),
  );
  onCleanup(() => props.onActivity?.(undefined));
  const attempt = () => draft().attempt;
  const taking = () => {
    const asked = draft().taking;
    return asked?.claim || asked?.scope === scope() ? asked : undefined;
  };
  const live = () => props.terminal.state === "running";
  /** Only a text that came back from the queue can make the field hold more. */
  const tooLong = () => !attempt() && draft().text.length > MESSAGE_LENGTH;
  /** The core takes no message then (adapters.md 13.6). */
  const stopped = () =>
    !props.starting &&
    (props.terminal.state === "exited" || props.terminal.state === "lost");
  let serial = 0;
  const visit = new AbortController();
  onCleanup(() => visit.abort());

  const keep = (next: Draft) => {
    setDraft(next);
    try {
      if (next.text || next.attempt || next.taking)
        sessionStorage.setItem(key, JSON.stringify(next));
      else sessionStorage.removeItem(key);
    } catch {
      // The mounted draft also works when the browser disables storage.
    }
  };

  function observe(
    result: TurnStatus,
    client: CoreClient,
    generation: number,
    readScope: string,
    requestedId?: string,
  ) {
    setObserved({ status: result, client, generation, session: readScope });
    dropAnswers(props.terminal, result.approval);
    const pending = attempt();
    if (!pending || pending.scope !== readScope || pending.id !== requestedId)
      return;
    if (!result.submission || result.submission.id !== pending.id) {
      setChecked(pending.id);
      return;
    }
    keep({
      text: draft().text === pending.text ? "" : draft().text,
      taking: draft().taking,
    });
    setFailed(false);
  }

  async function request(
    action: Action,
    connected: CoreClient,
    generation: number,
    signal = visit.signal,
  ) {
    return connected.request(
      "dialogue.turn",
      {
        terminal_id: props.terminalId,
        expect_generation: generation,
        action,
      },
      undefined,
      { background: action.kind === "status", signal },
    );
  }

  createEffect(
    () => [props.client(), props.terminal.generation, scope()] as const,
    ([connected, generation, readScope]) => {
      setObserved(undefined);
      setChecked(undefined);
      if (!connected) return;
      const polling = new AbortController();
      let disposed = false;
      let timer: ReturnType<typeof setTimeout> | undefined;
      const refresh = async () => {
        const asked = taking();
        if (asked && !sending()) {
          // The last answer was lost: the core gives the same text again.
          await change(
            asked.claim
              ? { kind: "take_waiting", id: asked.id, claim: asked.claim }
              : { kind: "withdraw", id: asked.id },
          );
          if (disposed) return;
        }
        const pending = attempt();
        const requested = serial;
        try {
          const result = await request(
            {
              kind: "status",
              ...(pending?.scope === readScope ? { id: pending.id } : {}),
            },
            connected,
            generation,
            polling.signal,
          );
          if (!disposed && requested === serial && !sending())
            observe(result, connected, generation, readScope, pending?.id);
        } catch (error) {
          if (
            !disposed &&
            requested === serial &&
            !sending() &&
            !notConnected(error)
          ) {
            setObserved(undefined);
            setChecked(undefined);
          }
        } finally {
          if (!disposed) timer = setTimeout(() => void refresh(), 1000);
        }
      };
      void refresh();
      return () => {
        disposed = true;
        polling.abort();
        clearTimeout(timer);
      };
    },
  );

  async function change(action: Action) {
    const connected = props.client();
    if (!connected || sending()) return;
    const readScope = scope();
    const generation = props.terminal.generation;
    serial++;
    setSending(true);
    setFailed(false);
    setApprovalError(false);
    setAlreadySent(false);
    setChanged(false);
    setChecked(undefined);
    try {
      const result = await request(action, connected, generation);
      if (result.withdrawn && taking()?.id === result.withdrawn.id)
        putBack(result.withdrawn.text);
      if (
        props.client() === connected &&
        scope() === readScope &&
        generation === props.terminal.generation
      )
        observe(
          result,
          connected,
          generation,
          readScope,
          action.kind === "submit" ? action.id : undefined,
        );
    } catch (cause) {
      const changedTurn =
        cause instanceof CoreError &&
        cause.payload.details.reason === "turn_changed";
      if (action.kind === "submit") {
        setFailed(true);
        if (cause instanceof CoreError && cause.code === "invalid_argument") {
          keep({ text: draft().text, taking: draft().taking });
        }
      } else if (action.kind === "withdraw" || action.kind === "take_waiting") {
        // A move or a failed read can interrupt a retry after the core saved the claim.
        if (
          cause instanceof CoreError &&
          (changedTurn ||
            cause.code === "invalid_argument" ||
            cause.code === "not_found")
        ) {
          keep({ ...draft(), taking: undefined });
          if (changedTurn) {
            if (action.kind === "withdraw") setAlreadySent(true);
            else setChanged(true);
          } else setApprovalError(true);
        }
      } else if (action.kind === "send_waiting") {
        if (changedTurn) setChanged(true);
        else setFailed(true);
      } else {
        setApprovalError(true);
      }
    } finally {
      serial++;
      setSending(false);
    }
  }

  function takeBack(id: string, previous: boolean) {
    if (!props.client() || sending() || taking()) return;
    const claim = previous ? newTurnId() : undefined;
    keep({
      ...draft(),
      taking: { id, scope: scope(), ...(claim ? { claim } : {}) },
    });
    void change(
      claim ? { kind: "take_waiting", id, claim } : { kind: "withdraw", id },
    );
  }

  function putBack(message: string) {
    const typed = draft().text;
    keep({
      ...draft(),
      text: typed ? `${typed}\n${message}` : message,
      taking: undefined,
    });
    // The pressed button goes with its message.
    field?.focus();
  }

  function send() {
    if (
      !live() ||
      !view()?.online ||
      sending() ||
      !draft().text.trim() ||
      tooLong()
    )
      return;
    const pending = attempt();
    if (pending && (pending.scope !== scope() || checked() !== pending.id))
      return;
    // UUIDv4 in the browser's complete-turn namespace. Mail uses core UUIDv7s.
    const id = pending?.id ?? newTurnId();
    const submission = pending ?? { id, text: draft().text, scope: scope() };
    keep({ ...draft(), attempt: submission });
    void change({ kind: "submit", id, text: submission.text });
  }

  return (
    <form
      class="managed-composer"
      onSubmit={(event) => {
        event.preventDefault();
        send();
      }}
    >
      <Show when={view()?.approval}>
        {(approval) => (
          <ManagedApproval
            terminal={props.terminal}
            approval={approval()}
            disabled={sending()}
            onDecide={(decision) => void change(decision)}
            onRead={async (part) => {
              const connected = props.client();
              if (!connected) return undefined;
              const { generation } = props.terminal;
              return (await request(part, connected, generation)).input_part;
            }}
          />
        )}
      </Show>
      <div class="managed-status muted" role="status">
        <Show when={view()?.current}>
          {(turn) => (
            <span>
              {turn().mail ? text.mail : text.message} ·{" "}
              {text.state[turn().state]}
            </span>
          )}
        </Show>
        <Show when={view()?.queued}>
          {(count) => <span>{text.queued(count())}</span>}
        </Show>
        <Show when={stopped() || !view()?.online}>
          <span>
            {stopped()
              ? handedIn(props.terminal)
                ? strings.terminal.handedIn.input
                : text.stopped
              : text.offline}
          </span>
        </Show>
        <Show when={view()?.hold}>
          {(hold) => <span>{text.held(hold().until, hold().may_move)}</span>}
        </Show>
        <Show when={approvalError()}>
          <span>{text.actionFailed}</span>
        </Show>
        <Show when={alreadySent()}>
          <span>{text.alreadySent}</span>
        </Show>
        <Show when={changed()}>
          <span>{text.changed}</span>
        </Show>
        <Show when={tooLong()}>
          <span>{text.tooLong}</span>
        </Show>
        <Show when={failed()}>
          <span>{text.sendFailed}</span>
        </Show>
        <Show when={attempt() && checked() !== attempt()?.id}>
          <span>{text.checking}</span>
        </Show>
      </div>
      <Show when={view()?.waiting}>
        <ul class="managed-waiting" aria-label={text.waiting}>
          <For each={waiting()} keyed={(message) => message.id}>
            {(message, index) => (
              <li data-previous={message().previous ? "" : undefined}>
                <Show
                  when={message().previous && !waiting()[index() - 1]?.previous}
                >
                  <p class="managed-previous">
                    <strong>{text.previous}</strong> {text.previousHint}
                  </p>
                </Show>
                <span id={`${fieldId}-${message().id}`}>
                  {message().full_text ?? message().text}
                  {message().cut && !message().full_text ? "…" : ""}
                </span>
                <Show when={message().previous}>
                  <button
                    type="button"
                    class="quiet"
                    aria-describedby={`${fieldId}-${message().id}`}
                    disabled={
                      sending() ||
                      Boolean(taking()) ||
                      !live() ||
                      !view()?.online
                    }
                    onClick={() =>
                      void change({
                        kind: "send_waiting",
                        id: message().id,
                      })
                    }
                  >
                    {text.send}
                  </button>
                </Show>
                <button
                  type="button"
                  class="quiet"
                  aria-describedby={`${fieldId}-${message().id}`}
                  disabled={sending() || Boolean(taking())}
                  onClick={() =>
                    takeBack(message().id, Boolean(message().previous))
                  }
                >
                  {text.withdraw}
                </button>
              </li>
            )}
          </For>
        </ul>
      </Show>
      <Show when={view()?.current?.state === "unknown" && view()?.online}>
        <button
          type="button"
          class="quiet"
          disabled={sending()}
          onClick={() => {
            const turn = view()?.current;
            if (turn) void change({ kind: "dismiss", id: turn.id });
          }}
        >
          {text.continueQueue}
        </button>
      </Show>
      <Show when={attempt()?.scope && attempt()?.scope !== scope()}>
        <button
          type="button"
          class="quiet"
          disabled={sending()}
          onClick={() => keep({ text: draft().text, taking: draft().taking })}
        >
          {text.keepDraft}
        </button>
      </Show>
      <label for={fieldId}>{text.label}</label>
      <div class="managed-actions">
        <textarea
          ref={(element) => (field = element)}
          id={fieldId}
          rows="2"
          maxlength={MESSAGE_LENGTH}
          value={draft().text}
          onInput={(event) =>
            keep({ ...draft(), text: event.currentTarget.value })
          }
          onKeyDown={(event) => {
            if (
              !event.isComposing &&
              event.key === "Enter" &&
              (event.ctrlKey || event.metaKey)
            ) {
              event.preventDefault();
              send();
            }
          }}
        />
        <button
          type="submit"
          class="primary"
          disabled={
            !view()?.online ||
            !live() ||
            sending() ||
            !draft().text.trim() ||
            tooLong() ||
            Boolean(
              attempt() &&
              (attempt()?.scope !== scope() || checked() !== attempt()?.id),
            )
          }
        >
          {attempt() ? text.retry : text.send}
        </button>
      </div>
    </form>
  );
}

function readDraft(key: string): Draft {
  try {
    const value: unknown = JSON.parse(sessionStorage.getItem(key) ?? "null");
    if (
      value &&
      typeof value === "object" &&
      "text" in value &&
      typeof value.text === "string"
    ) {
      const taking = readTaking("taking" in value ? value.taking : undefined);
      const attempt = "attempt" in value ? value.attempt : undefined;
      if (
        attempt &&
        typeof attempt === "object" &&
        "id" in attempt &&
        typeof attempt.id === "string" &&
        "text" in attempt &&
        typeof attempt.text === "string" &&
        "scope" in attempt &&
        typeof attempt.scope === "string"
      ) {
        return {
          text: value.text,
          attempt: { id: attempt.id, text: attempt.text, scope: attempt.scope },
          taking,
        };
      }
      return { text: value.text, taking };
    }
  } catch {
    // Storage may be unavailable on this device.
  }
  return { text: "" };
}

function readTaking(value: unknown): Taking | undefined {
  return value &&
    typeof value === "object" &&
    "id" in value &&
    typeof value.id === "string" &&
    "scope" in value &&
    typeof value.scope === "string"
    ? {
        id: value.id,
        scope: value.scope,
        ...("claim" in value && typeof value.claim === "string"
          ? { claim: value.claim }
          : {}),
      }
    : undefined;
}

function newTurnId(): string {
  const bytes = crypto.getRandomValues(new Uint8Array(16));
  bytes[6] = ((bytes[6] ?? 0) & 0x0f) | 0x40;
  bytes[8] = ((bytes[8] ?? 0) & 0x3f) | 0x80;
  const hex = Array.from(bytes, (byte) =>
    byte.toString(16).padStart(2, "0"),
  ).join("");
  return [
    hex.slice(0, 8),
    hex.slice(8, 12),
    hex.slice(12, 16),
    hex.slice(16, 20),
    hex.slice(20),
  ].join("-");
}
