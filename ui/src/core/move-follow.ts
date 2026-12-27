// The account move a role tab shows, read from the core until it settles (accounts.md 5).
import { createEffect, createSignal } from "solid-js";
import type { CoreClient } from "../ipc/client";
import type { Common_AccountMove } from "../ipc/wire.generated";
import { keepsFollowing } from "./moves";

const EVERY_MS = 1000;

/**
 * No event tells of a move's steps, so the line asks each second. One read that fails is tried
 * again; the line stops after two in a row. The next connection takes it up again, and the next
 * move begins anew.
 */
export function followMove(input: {
  client: () => CoreClient | undefined;
  move: () => Common_AccountMove | undefined;
  told: (move: Common_AccountMove) => void;
}) {
  const [failure, setFailure] = createSignal<{
    client: CoreClient;
    move: string;
    reads: number;
  }>();
  createEffect(
    () => ({
      client: input.client(),
      current: input.move(),
      failure: failure(),
    }),
    ({ client, current, failure }) => {
      if (!client || !current) return;
      const move = current.move_id;
      const failed =
        failure?.client === client && failure.move === move ? failure.reads : 0;
      if (!keepsFollowing(current, failed)) return;
      const timer = setTimeout(() => {
        void client
          .request("account.move.get", { move_id: move })
          .then((result) => {
            setFailure(undefined);
            input.told(result.move);
          })
          .catch(() => setFailure({ client, move, reads: failed + 1 }));
      }, EVERY_MS);
      return () => clearTimeout(timer);
    },
  );
}
