import { Show } from "solid-js";
import type { Common_Account } from "../ipc/wire.generated";
import { accountCostHint } from "./launch-account";

/** A centred dialog or bottom sheet keeps the same height as charges change. */
export function LaunchCostLine(props: {
  account: Common_Account | undefined;
  id: string;
  named?: boolean;
}) {
  const hint = (account: Common_Account) =>
    accountCostHint(account, props.named ? "named" : "narrow-card");
  return (
    <Show when={props.account}>
      {(account) => (
        <div
          class="role-launch-cost launch-cost-slot"
          data-unknown={hint({ ...account(), overage: "unknown" })}
          data-possible={hint({ ...account(), overage: "possible" })}
        >
          <Show when={hint(account())}>
            {(line) => <span id={props.id}>{line()}</span>}
          </Show>
        </div>
      )}
    </Show>
  );
}
