// Which of two records of one client's install is the fresher (accounts.md 2.7). The core keeps
// the latest install of each client in memory, so a record is a position along one install and a
// newer install replaces an older one. Events arrive in order and are applied as they come; an
// answer to a read or to the install request can be older than an event that already arrived, or
// newer than one that never did (a gap in the journal, a core that restarted), so it is compared.
import type { Common_AccountInstall } from "./wire.generated";

const progress: Record<Common_AccountInstall["state"], number> = {
  downloading: 0,
  running: 1,
  detecting: 2,
  succeeded: 3,
  failed: 3,
};

/** Whether `incoming` should replace `known`: a later install, or a later stage of the same one. */
export function replacesInstall(
  incoming: Common_AccountInstall,
  known: Common_AccountInstall | undefined,
): boolean {
  if (!known) return true;
  // Install ids are UUIDv7: they sort by the time the install started.
  if (incoming.install_id !== known.install_id)
    return incoming.install_id > known.install_id;
  const ahead = progress[incoming.state] - progress[known.state];
  if (ahead !== 0) return ahead > 0;
  // The same stage: the one that shows more of the installer's output, or the same record again.
  return incoming.output.length >= known.output.length;
}
