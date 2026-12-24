import type { Common_ControlRole } from "../ipc/wire.generated";
import { strings } from "../strings";

const text = strings.control.role;

/**
 * control.md 7.4: that the role's last compaction did not bring all its files
 * back. None once the person has turned the rereading off.
 */
export function rereadNotice(
  control: Common_ControlRole | undefined,
): string | undefined {
  const { observed_at: at, reread }: Common_ControlRole["compaction"] & {} = {};
  if (!control?.idle_compaction || !at) return undefined;
  switch (reread) {
    case "missed":
    case "unavailable":
      return text.rereadMissed(at);
    case "partial":
      return text.rereadPartial(at, text.compactionSettings);
    default:
      return undefined;
  }
}
