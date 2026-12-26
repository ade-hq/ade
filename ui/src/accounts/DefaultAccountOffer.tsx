import { Show, createUniqueId } from "solid-js";
import { ActionError, createAction } from "../core/parts";
import type { AccountActions, CoreActions } from "../data/projects-source";
import type { Common_Account } from "../ipc/wire.generated";
import { strings } from "../strings";
import { accountErrorText } from "./errors";
import { paidDefault } from "./paid-billing";

const text = strings.accounts;

/** After an add that had no default checkbox, the decision is a separate press. */
export function DefaultAccountOffer(props: {
  core: CoreActions;
  actions: AccountActions;
  account: Common_Account;
  onDone: () => void;
}) {
  const reason = createUniqueId();
  const action = createAction(props.core);
  const current = () => paidDefault(props.actions.list(), props.account.client);
  return (
    <Show when={current()}>
      {(account) => (
        <div class="accounts-default-offer">
          <p id={reason} class="muted accounts-default-reason">
            {text.paidDefault(account().label)}
          </p>
          <button
            type="button"
            aria-describedby={reason}
            disabled={action.running()}
            onClick={async () => {
              if (
                await action.run(() =>
                  props.actions.setDefault(props.account.id),
                )
              )
                props.onDone();
            }}
          >
            {text.makeDefaultLabel(props.account.label)}
          </button>
          <ActionError action={action} texts={accountErrorText} />
        </div>
      )}
    </Show>
  );
}
