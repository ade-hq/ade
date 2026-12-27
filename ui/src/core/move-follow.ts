// The account move a role tab shows, read from the core until it settles (accounts.md 5).
import { createEffect, createSignal, onCleanup } from "solid-js";
import type { CoreClient } from "../ipc/client";
import type { Common_AccountMove } from "../ipc/wire.generated";
import { keepsFollowing } from "./moves";

const EVERY_MS = 1000;

/**
 * No event tells of a move's steps, so the line asks each second. One read that fails is tried
 * again; the line stops after two in a row. The next connection takes it up again, and the next
 * move begins anew. An answer that comes after either, or after the line has gone, counts for
 * nothing.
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
  let asked: { client: CoreClient; move: string } | undefined;
  onCleanup(() => (asked = undefined));
  createEffect(
    () => ({
      client: input.client(),
      current: input.move(),
      failure: failure(),
    }),
    ({ client, current, failure }) => {
      asked = client && current && { client, move: current.move_id };
      if (!client || !current) return;
      const move = current.move_id;
      // By the move's id: the same move can be told anew while its read is under way.
      const stands = () => asked?.client === client && asked?.move === move;
      const failed =
        failure?.client === client && failure.move === move ? failure.reads : 0;
      if (!keepsFollowing(current, failed)) return;
      const timer = setTimeout(() => {
        void client
          .request("account.move.get", { move_id: move })
          .then((result) => {
            if (!stands()) return;
            setFailure(undefined);
            input.told(result.move);
          })
          .catch(() => {
            if (stands()) setFailure({ client, move, reads: failed + 1 });
          });
      }, EVERY_MS);
      return () => clearTimeout(timer);
    },
  );
}
