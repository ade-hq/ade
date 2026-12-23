// The model an OpenCode session goes on with after a restart (adapters.md 6.8).
import { modelName } from "../clients/model-name";
import type { Common_AdapterModelChange } from "../ipc/wire.generated";
import { strings } from "../strings";

/** Why the session now runs another model than it did before the restart. */
export function modelChangeText(change: Common_AdapterModelChange): string {
  const text = strings.core.openCodeModel;
  return (change.picked ? text.wentOnPicked : text.wentOnSet)(
    modelName(change.model),
    modelName(change.before),
  );
}
