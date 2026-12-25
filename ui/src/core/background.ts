// What a role shows instead of «Свободен» while a command it left in the
// background goes on after its turn (docs/contracts/tasks.md 9.2).
import type { Common_Background } from "../ipc/wire.generated";
import { strings } from "../strings";
import { minutesSince } from "./approvals";

/** With `now` the words say how long, from the first whole minute on. */
export function backgroundWords(
  { kind, since }: Common_Background,
  now?: number,
): string {
  const text = strings.terminal.role.background;
  if (kind !== "command") return text.unknown;
  const minutes = now === undefined ? 0 : minutesSince(since, now);
  return minutes > 0 ? text.commandFor(minutes) : text.command;
}
