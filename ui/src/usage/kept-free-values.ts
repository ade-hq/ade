// The two values of «Настройки» → «Локальные модели» (local-engines.md 11.4,
// ADE-26) as the open section holds them: read on each connection to core and
// saved one at a time. When core answers that the preferences file cannot be
// read, the values go and only the message stays, until a reading succeeds.
import { createEffect, createSignal, type Accessor } from "solid-js";
import { CoreNotReady } from "../data/core-source";
import type { CoreActions } from "../data/projects-source";
import { CoreError } from "../ipc/client";

/** The two settings of local-engines.md 11.4, in the order they show. */
export const keptFreeSettings = [
  "gpu_kept_free_with_screen_gib",
  "gpu_kept_free_without_screen_gib",
] as const;
export type KeptFreeSetting = (typeof keptFreeSettings)[number];

export type KeptFreeValues = {
  /** The values core last read; none while it cannot read them. */
  values: Accessor<Partial<Record<KeptFreeSetting, number>>>;
  /** Core answered that the preferences file cannot be read. */
  unreadable: Accessor<boolean>;
  /** Saves one value. Only an answer other than the unreadable file throws. */
  save: (id: KeptFreeSetting, value: number) => Promise<void>;
};

export function createKeptFreeValues(core: CoreActions): KeptFreeValues {
  const [values, setValues] = createSignal<
    Partial<Record<KeptFreeSetting, number>>
  >({});
  const [unreadable, setUnreadable] = createSignal(false);
  createEffect(
    () => core.terminalClient(),
    (client) => {
      if (!client) return;
      let active = true;
      void Promise.all(
        keptFreeSettings.map((id) => client.request("settings.get", { id })),
      ).then(
        (answers) => {
          if (!active) return;
          const next: Partial<Record<KeptFreeSetting, number>> = {};
          keptFreeSettings.forEach((id, index) => {
            const value = answers[index]?.value;
            if (typeof value === "number") next[id] = value;
          });
          setUnreadable(false);
          setValues(next);
        },
        (cause: unknown) => {
          if (!active) return;
          // The values of the last reading are no longer what launches take.
          // An older core has no such settings: the section then shows nothing.
          setValues({});
          setUnreadable(preferencesUnreadable(cause));
        },
      );
      return () => {
        active = false;
      };
    },
  );
  return {
    values,
    unreadable,
    async save(id, value) {
      const client = core.terminalClient();
      if (!client) throw new CoreNotReady("disconnected");
      try {
        await client.request("settings.set", { id, value });
      } catch (cause) {
        if (!preferencesUnreadable(cause)) throw cause;
        // The message stands for the whole section, not an error of the form.
        setValues({});
        setUnreadable(true);
        return;
      }
      setValues((before) => ({ ...before, [id]: value }));
    },
  };
}

/** The preferences file cannot be read, so launches take the defaults
 * (local-engines.md 11.4). */
function preferencesUnreadable(cause: unknown): boolean {
  return (
    cause instanceof CoreError &&
    cause.code === "unavailable" &&
    cause.payload.details.dependency === "preferences"
  );
}
