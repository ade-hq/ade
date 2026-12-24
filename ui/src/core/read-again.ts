// ADE-685: a part of the page that reads when it is opened, and whose read was
// cut, reads by itself once there is a connection again.
import { createEffect, untrack } from "solid-js";
import type { CoreActions } from "../data/projects-source";
import type { CoreClient } from "../ipc/client";

/**
 * Returns the read for the press that opens the part. `missing` holds while the
 * part is open, has nothing to show and no read is under way. A read that failed
 * is not repeated on the connection it was asked on.
 */
export function createReadAgain(
  core: Pick<CoreActions, "terminalClient">,
  missing: () => boolean,
  read: () => Promise<void>,
): () => Promise<void> {
  let asked: CoreClient | undefined;
  const ask = () => {
    asked = untrack(() => core.terminalClient());
    return read();
  };
  createEffect(
    () => (missing() ? core.terminalClient() : undefined),
    (client) => {
      if (client && client !== asked) void ask();
    },
  );
  return ask;
}
