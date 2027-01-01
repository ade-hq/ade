import { cutShort, neverSent } from "../data/start-reason";
import { CoreBye, CoreError, type CoreClient, newOpId } from "../ipc/client";
import type { Args } from "../ipc/wire";

type KeyTarget =
  { account_id: string } | { client: Args<"account.key_add">["client"] };

/** Keep the operation ID through a reconnect without keeping the key. */
export function createKeySubmission() {
  let id: string | undefined;
  let awaitingReceipt = false;

  return {
    async send(core: CoreClient, target: KeyTarget, key: string) {
      if (awaitingReceipt) return { state: "pending" } as const;
      id ??= newOpId();
      try {
        const answer =
          "account_id" in target
            ? await core.submitAccountKey(
                "account.key_replace",
                { ...target, key },
                id,
              )
            : await core.submitAccountKey(
                "account.key_add",
                { ...target, key },
                id,
              );
        id = undefined;
        return { state: "saved", answer } as const;
      } catch (cause) {
        if (cause instanceof CoreBye || cutShort(cause)) {
          awaitingReceipt = true;
          return { state: "pending", reason: "interrupted" } as const;
        }
        if (cause instanceof CoreError && cause.code === "op_in_progress") {
          awaitingReceipt = true;
          const reason = cause.payload.details.reason;
          return { state: "pending", reason } as const;
        }
        if (!neverSent(cause)) id = undefined;
        throw cause;
      }
    },

    async receipt(core: CoreClient) {
      if (!awaitingReceipt || !id) return;
      try {
        const { operation } = await core.request("operation.get", {
          op_id: id,
        });
        if (operation.state !== "running") {
          awaitingReceipt = false;
          id = undefined;
        }
        return operation;
      } catch (cause) {
        if (!(cause instanceof CoreError) || cause.code !== "not_found")
          throw cause;
        // If the first request arrives late, a retry still carries its ID.
        awaitingReceipt = false;
        return undefined;
      }
    },
  };
}
