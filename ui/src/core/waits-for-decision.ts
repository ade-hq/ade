import type { Common_Terminal } from "../ipc/wire.generated";

export const isPromptWait = (reason: string | undefined): boolean =>
  reason === "question" ||
  reason === "permission" ||
  reason === "hooks_question";

export const hasOpenDecision = (terminal: Common_Terminal): boolean =>
  terminal.agent?.state === "waiting_approval" ||
  isPromptWait(terminal.waits?.reason);

/**
 * The agent rests, and adehq hands it nothing until the person decides: something other than its plan
 * may pay for the work (docs/contracts/accounts.md 1.7). It is not free then. Every place that names
 * its state says so. A client that only does not say who is signed in asks nothing of the person.
 */
export const waitsForDecision = (terminal: Common_Terminal): boolean =>
  terminal.state === "running" &&
  !hasOpenDecision(terminal) &&
  (!!terminal.key_sign_in_refusal ||
    !!terminal.key_balance_refusal ||
    (terminal.agent?.state === "waiting_input" &&
      !!terminal.letters_held?.paid_elsewhere));
