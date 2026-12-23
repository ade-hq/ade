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
} from "solid-js";
import type { CoreClient } from "../ipc/client";
import type { Args, Result } from "../ipc/wire";
import type { Common_Terminal } from "../ipc/wire.generated";
import { strings } from "../strings";
import {
  approvalInput,
  approvalRefusal,
  asksQuestion,
  type ApprovalField,
} from "./approval-input";
import "./dialogue.css";

const text = strings.terminal.dialogue.composer;
type Approval = NonNullable<Result<"dialogue.turn">["approval"]>;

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
              {/* A text with nothing to see is named, outside the value's own
                  box, so the words are not read as the text. */}
              <Show
                when={field.value.trim()}
                fallback={
                  <p class="muted managed-approval-blank">
                    {field.value ? text.onlySpaces : text.emptyText}
                  </p>
                }
              >
                <pre>{field.value}</pre>
              </Show>
            </dd>
          </div>
        )}
      </For>
    </dl>
  );
}

export function ManagedApproval(props: {
  approval: Approval;
  disabled: boolean;
  onDecide: (allow: boolean) => void;
}) {
  const wholeId = createUniqueId();
  // The same request is read again every second: only new words draw it anew.
  const tool = createMemo(() => props.approval.tool);
  const raw = createMemo(() => props.approval.input);
  const shown = createMemo(() => approvalInput(tool(), raw()));
  // Kept by request, so the next one starts folded.
  const [opened, setOpened] = createSignal<string>();
  const whole = () => opened() === props.approval.request_id;
  return (
    <div class="managed-approval">
      <p>
        {asksQuestion(tool()) ? text.asksQuestion : text.permission(tool())}
      </p>
      <Show when={!props.approval.can_allow}>
        <p class="managed-approval-refusal">
          {text.cannotAllow[approvalRefusal(tool(), raw())]}
        </p>
      </Show>
      <Show when={shown()} fallback={<pre>{raw()}</pre>}>
        {(input) => (
          <Show
            when={input().main}
            fallback={<RequestFields fields={input().others} />}
          >
            {(main) => (
              <>
                <pre class="managed-approval-main">{main()}</pre>
                <Show when={input().others.length > 0}>
                  <p class="muted managed-approval-others">
                    {text.requestMore(
                      input()
                        .others.map(({ name }) => name)
                        .join(", "),
                    )}
                  </p>
                  <button
                    type="button"
                    class="quiet managed-approval-toggle"
                    aria-controls={whole() ? wholeId : undefined}
                    aria-expanded={whole() ? "true" : "false"}
                    onClick={() =>
                      setOpened(whole() ? undefined : props.approval.request_id)
                    }
                  >
                    {whole() ? text.requestLess : text.requestWhole}
                  </button>
                  <Show when={whole()}>
                    <RequestFields id={wholeId} fields={input().others} />
                  </Show>
                </Show>
              </>
            )}
          </Show>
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
