// A permission request of a role that runs in «Писать в диалоге» (adapters.md
// 13.6): what the agent wants to do, and the owner's answer. The composer of
// the dialogue shows it, and so does the role's row in «Ждёт вас».
import {
  Show,
  createEffect,
  createMemo,
  createSignal,
  createUniqueId,
} from "solid-js";
import type { CoreClient } from "../ipc/client";
import type { Args, Result } from "../ipc/wire";
import type { Common_Terminal } from "../ipc/wire.generated";
import { strings } from "../strings";
import { approvalInput } from "./approval-input";
import "./dialogue.css";

const text = strings.terminal.dialogue.composer;
type Approval = NonNullable<Result<"dialogue.turn">["approval"]>;

export function ManagedApproval(props: {
  approval: Approval;
  disabled: boolean;
  onDecide: (allow: boolean) => void;
}) {
  const wholeId = createUniqueId();
  const shown = createMemo(() =>
    approvalInput(props.approval.tool, props.approval.input),
  );
  // Kept by request, so the next one starts folded.
  const [opened, setOpened] = createSignal<string>();
  const whole = () => opened() === props.approval.request_id;
  return (
    <div class="managed-approval">
      <p>{text.permission(props.approval.tool)}</p>
      <Show when={shown()} fallback={<pre>{props.approval.input}</pre>}>
        {(input) => (
          <>
            <pre class="managed-approval-main">{input().main}</pre>
            <Show when={input().others.length > 0}>
              <p class="muted managed-approval-others">
                {text.requestMore(input().others.join(", "))}
              </p>
            </Show>
            <button
              type="button"
              class="quiet managed-approval-toggle"
              aria-controls={wholeId}
              aria-expanded={whole() ? "true" : "false"}
              onClick={() =>
                setOpened(whole() ? undefined : props.approval.request_id)
              }
            >
              {whole() ? text.requestLess : text.requestWhole}
            </button>
            <pre id={wholeId} hidden={!whole()}>
              {props.approval.input}
            </pre>
          </>
        )}
      </Show>
      <div class="managed-actions">
        <button
          type="button"
          class="quiet"
          disabled={props.disabled}
          onClick={() => props.onDecide(false)}
        >
          {text.deny}
        </button>
        <Show when={props.approval.can_allow}>
          <button
            type="button"
            class="primary"
            disabled={props.disabled}
            onClick={() => props.onDecide(true)}
          >
            {text.allow}
          </button>
        </Show>
      </div>
    </div>
  );
}

/**
 * The request that waits in a tab now, outside its dialogue. The core keeps
 * it and publishes no event for its content, so it is read while on screen,
 * as the composer does.
 */
export function ManagedRequest(props: {
  client: CoreClient;
  terminal: Common_Terminal;
}) {
  const [approval, setApproval] = createSignal<Approval | null>(null);
  const [sending, setSending] = createSignal(false);
  const [failed, setFailed] = createSignal<"read" | "answer" | null>(null);
  // A status read that began before an answer says nothing about it.
  let answers = 0;

  const ask = (
    client: CoreClient,
    id: string,
    generation: number,
    action: Args<"dialogue.turn">["action"],
  ) =>
    client.request("dialogue.turn", {
      terminal_id: id,
      expect_generation: generation,
      action,
    });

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
            setApproval(status.approval);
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

  async function decide(allow: boolean) {
    const request = approval();
    if (!request || sending()) return;
    answers++;
    setSending(true);
    setFailed(null);
    try {
      const { id, generation } = props.terminal;
      const next = await ask(props.client, id, generation, {
        kind: "decide",
        request_id: request.request_id,
        allow,
      });
      setApproval(next.approval);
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
            onDecide={(allow) => void decide(allow)}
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
