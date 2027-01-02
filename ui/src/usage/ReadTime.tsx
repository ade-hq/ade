import { Show } from "solid-js";
import { strings } from "../strings";
import type { LimitsAccount } from "./usage-source";

/** When the shown reading was taken; nothing for an account without one. */
export function ReadTime(props: {
  account: Pick<LimitsAccount, "reading" | "home">;
  format?: (time: string) => string;
}) {
  const at = () =>
    "read_at" in props.account.reading && !props.account.home
      ? props.account.reading.read_at
      : null;
  // Keyed: a callback that gives bare text runs once, and the old time stood
  // beside the next reading's percent (ADE-680).
  return (
    <Show when={at()} keyed>
      {(time) => (props.format ?? strings.usage.moment)(time)}
    </Show>
  );
}
