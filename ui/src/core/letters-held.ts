// The payer of an agent's work has changed, so its letters and events wait
// (docs/contracts/accounts.md 1.7): why, in one sentence.
import type {
  Common_AccountClient,
  Common_LettersHeld,
} from "../ipc/wire.generated";
import { strings } from "../strings";

export function heldLine(
  {
    paid_elsewhere: payer,
    signed_out: signedOut,
  }: Pick<Common_LettersHeld, "paid_elsewhere" | "signed_out">,
  client: Common_AccountClient | undefined,
): string {
  const text = strings.terminal.role.lettersHeld;
  if (signedOut)
    return text.signedOut[signedOut](
      strings.accounts.clients[client ?? "claude_code"],
    );
  const program = client ? strings.accounts.clients[client] : text.program;
  const why = () => {
    // Silence is no change of the payer, so nobody is named.
    if (!payer) return text.unanswered(program);
    const named = payer.path || payer.variable;
    if (payer.kind === "key" || payer.kind === "key_command")
      return named ? text.byNamedKey : text.byKey(program);
    return named ? strings.waiting.payer.unknown(payer) : text.byToken;
  };
  return `${why()} ${text.wait}`;
}

/** Whether a press of a button begins with this event: of the keys only Enter and Space press it. */
export const beginsPress = (event: Event) =>
  !("key" in event) ||
  (!(event as KeyboardEvent).repeat &&
    ["Enter", " "].includes((event as KeyboardEvent).key));

/** How long a new billing warning stands before a press beside it counts as made with it read. */
export const WARNING_STANDS_MS = 500;
