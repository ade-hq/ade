// The line in an account's row about the files that a person handed over, until
// they are written (ADE-682).
import { Show, flush } from "solid-js";
import { ErrorMessage, createAction, createAnswerView } from "../core/parts";
import type { AccountActions, CoreActions } from "../data/projects-source";
import { CoreError } from "../ipc/client";
import type { Common_Account } from "../ipc/wire.generated";
import { strings } from "../strings";
import { handoverTrouble } from "./handover-state";
import { PausedCopy, Paths, arriveIn, restoreErrorText } from "./OwnSkills";

const text = strings.accounts.own;
const { reviewAgain } = strings.accounts.generator.state;

export function HandoverState(props: {
  core: CoreActions;
  actions: AccountActions;
  account: Common_Account;
  /** The person asks for the files to hand over once more. */
  onReview: () => void;
  /** The account's row, which takes the keyboard when the line has gone. */
  row: () => HTMLElement | undefined;
}) {
  const action = createAction(props.core);
  const trouble = () => handoverTrouble(props.account);
  // A write that failed once more is what the line says already.
  const refusal = () => {
    const error = action.error();
    return error instanceof CoreError &&
      error.code === "projection_failed" &&
      trouble()?.fix !== "restore"
      ? null
      : error;
  };
  const answer = createAnswerView(refusal, action.running);
  let note: HTMLDivElement | undefined;

  function arrive() {
    flush();
    arriveIn(note?.isConnected ? note : props.row());
  }

  async function retry() {
    await action.run(
      () => props.actions.applyProjection({ account_id: props.account.id }),
      "shown",
    );
    arrive();
  }

  return (
    <Show when={trouble()}>
      {(now) => (
        <div
          class={now().fix ? "accounts-note accounts-changed" : "accounts-note"}
          data-handover={props.account.projection_state?.state}
          aria-busy={action.running() ? "true" : undefined}
          tabindex={-1}
          ref={(element) => (note = element)}
        >
          <p role="status">{action.running() ? text.working : now().line}</p>
          <Show when={now().fix === "retry"}>
            <Paths paths={now().paths} />
            <div class="account-actions">
              <button
                type="button"
                aria-label={`${text.retry}: ${props.account.label}`}
                disabled={action.running()}
                onClick={() => void retry()}
              >
                {text.retry}
              </button>
            </div>
          </Show>
          <Show when={now().fix === "review"}>
            <div class="account-actions">
              <button
                type="button"
                aria-label={`${reviewAgain}: ${props.account.label}`}
                onClick={() => props.onReview()}
              >
                {reviewAgain}
              </button>
            </div>
          </Show>
          <Show
            when={now().fix === "restore" && props.account.projection_state}
          >
            {(paused) => (
              <PausedCopy
                accountId={props.account.id}
                label={props.account.label}
                projection={paused()}
                action={action}
                actions={props.actions}
                arrive={arrive}
              />
            )}
          </Show>
          <Show when={refusal()}>
            {(error) => (
              <ErrorMessage
                error={error()}
                texts={restoreErrorText}
                lineOnly
                place={answer.place}
              />
            )}
          </Show>
        </div>
      )}
    </Show>
  );
}
