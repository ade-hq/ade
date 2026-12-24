import { Show, createEffect, createSignal, createUniqueId } from "solid-js";
import { notConnected } from "../data/start-reason";
import { CoreError, type CoreClient } from "../ipc/client";
import type { Args, Result } from "../ipc/wire";
import type { Common_Terminal } from "../ipc/wire.generated";
import { strings } from "../strings";
import { ManagedApproval } from "./ManagedApproval";
import { dropAnswers } from "./kept-answers";

const text = strings.terminal.dialogue.composer;
type Action = Args<"dialogue.turn">["action"];
type TurnStatus = Result<"dialogue.turn">;
type Attempt = { id: string; text: string; scope: string };
type Draft = { text: string; attempt?: Attempt };

export function ManagedComposer(props: {
  client: () => CoreClient | undefined;
  terminal: Common_Terminal;
  terminalId: string;
  /** A start of the stopped agent was asked for and is on its way. */
  starting: boolean;
}) {
  const key = `ade.managed-draft.${props.terminalId}`;
  const fieldId = createUniqueId();
  const [draft, setDraft] = createSignal<Draft>(readDraft(key));
  const [view, setView] = createSignal<TurnStatus>();
  const [sending, setSending] = createSignal(false);
  const [failed, setFailed] = createSignal(false);
  const [checked, setChecked] = createSignal<string>();
  const [approvalError, setApprovalError] = createSignal(false);
  const scope = () =>
    props.terminal.agent?.session.id ?? String(props.terminal.generation);
  const attempt = () => draft().attempt;
  const live = () => props.terminal.state === "running";
  /** The core takes no message then (adapters.md 13.6). */
  const stopped = () =>
    !props.starting &&
    (props.terminal.state === "exited" || props.terminal.state === "lost");
  let serial = 0;

  const keep = (next: Draft) => {
    setDraft(next);
    try {
      if (next.text || next.attempt)
        sessionStorage.setItem(key, JSON.stringify(next));
      else sessionStorage.removeItem(key);
    } catch {
      // The mounted draft also works when the browser disables storage.
    }
  };

  function observe(
    result: TurnStatus,
    readScope: string,
    requestedId?: string,
  ) {
    setView(result);
    dropAnswers(props.terminal, result.approval);
    const pending = attempt();
    if (!pending || pending.scope !== readScope || pending.id !== requestedId)
      return;
    if (!result.submission || result.submission.id !== pending.id) {
      setChecked(pending.id);
      return;
    }
    keep({ text: draft().text === pending.text ? "" : draft().text });
    setFailed(false);
  }

  async function request(
    action: Action,
    connected: CoreClient,
    generation: number,
  ) {
    return connected.request("dialogue.turn", {
      terminal_id: props.terminalId,
      expect_generation: generation,
      action,
    });
  }

  let read: number | undefined;
  createEffect(
    () => [props.client(), props.terminal.generation] as const,
    ([connected, generation]) => {
      // The next connection to the same core corrects what the last one said.
      if (!connected || generation !== read) {
        setView(undefined);
        setChecked(undefined);
      }
      read = generation;
      if (!connected) return;
      let disposed = false;
      let timer: ReturnType<typeof setTimeout> | undefined;
      const refresh = async () => {
        const pending = attempt();
        const requested = serial;
        const readScope = scope();
        try {
          const result = await request(
            {
              kind: "status",
              ...(pending?.scope === readScope ? { id: pending.id } : {}),
            },
            connected,
            generation,
          );
          if (!disposed && requested === serial && !sending())
            observe(result, readScope, pending?.id);
        } catch (error) {
          if (
            !disposed &&
            requested === serial &&
            !sending() &&
            !notConnected(error)
          ) {
            setView(undefined);
            setChecked(undefined);
          }
        } finally {
          if (!disposed) timer = setTimeout(() => void refresh(), 1000);
        }
      };
      void refresh();
      return () => {
        disposed = true;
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
    setChecked(undefined);
    try {
      const result = await request(action, connected, generation);
      if (scope() === readScope && generation === props.terminal.generation)
        observe(
          result,
          readScope,
          action.kind === "submit" ? action.id : undefined,
        );
    } catch (cause) {
      if (action.kind === "submit") {
        setFailed(true);
        if (cause instanceof CoreError && cause.code === "invalid_argument") {
          keep({ text: draft().text });
        }
      } else {
        setApprovalError(true);
      }
    } finally {
      serial++;
      setSending(false);
    }
  }

  function send() {
    if (!live() || !view()?.online || sending() || !draft().text.trim()) return;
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
          <span>{stopped() ? text.stopped : text.offline}</span>
        </Show>
        <Show when={approvalError()}>
          <span>{text.actionFailed}</span>
        </Show>
        <Show when={failed()}>
          <span>{text.sendFailed}</span>
        </Show>
        <Show when={attempt() && checked() !== attempt()?.id}>
          <span>{text.checking}</span>
        </Show>
      </div>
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
          onClick={() => keep({ text: draft().text })}
        >
          {text.keepDraft}
        </button>
      </Show>
      <label for={fieldId}>{text.label}</label>
      <div class="managed-actions">
        <textarea
          id={fieldId}
          rows="2"
          maxlength={16_384}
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
        };
      }
      return { text: value.text };
    }
  } catch {
    // Storage may be unavailable on this device.
  }
  return { text: "" };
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
