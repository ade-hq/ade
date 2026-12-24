import { onSettled } from "solid-js";
import type { CoreActions } from "../data/projects-source";
import { CoreError, type CoreClient } from "../ipc/client";
import { setDeveloperMode } from "../shell/developer";
import { setThemeChoice } from "../shell/themes";
import { setLanguage } from "../strings";
import { setOptionAsMeta, setScreenReaderMode } from "../terminal/preferences";

const apply = {
  language(value: unknown) {
    if (typeof value === "string") setLanguage(value);
  },
  terminal_screen_reader(value: unknown) {
    if (typeof value === "boolean") setScreenReaderMode(value);
  },
  terminal_option_as_meta(value: unknown) {
    if (typeof value === "boolean") setOptionAsMeta(value);
  },
  developer_mode(value: unknown) {
    if (typeof value === "boolean") setDeveloperMode(value);
  },
  theme(value: unknown) {
    if (typeof value === "string") setThemeChoice(value);
  },
};

type Preference = keyof typeof apply;
const ids = Object.keys(apply) as Preference[];

/**
 * Mac-2: a core older than `terminal_option_as_meta` answers `not_found` for
 * it, and the window keeps the device's value (platform.md 8). That answer for
 * another setting, and any other error, is not this.
 */
function missingOnOlderCore(id: Preference, error: unknown): boolean {
  return (
    id === "terminal_option_as_meta" &&
    error instanceof CoreError &&
    error.code === "not_found"
  );
}

/** The core's answer for one preference; none from a core that lacks it. */
export async function readPreference(client: CoreClient, id: Preference) {
  try {
    return await client.request("settings.get", { id });
  } catch (error) {
    if (missingOnOlderCore(id, error)) return undefined;
    throw error;
  }
}

// A refresh that started before a local write must not overwrite that write.
let revision = 0;
let writing = 0;
export async function savePreference(
  core: CoreActions | undefined,
  id: Preference,
  value: string | boolean,
): Promise<void> {
  const client = core?.terminalClient();
  if (!client || client.welcome.principal.kind !== "owner") {
    apply[id](value);
    return;
  }
  ++revision;
  ++writing;
  try {
    const result = await client.request("settings.set", { id, value });
    apply[id](result.value);
  } catch (error) {
    if (
      (error instanceof CoreError && error.code === "unknown_op") ||
      missingOnOlderCore(id, error)
    )
      apply[id](value);
    else throw error;
  } finally {
    --writing;
    ++revision;
  }
}

export function syncPreferences(core: CoreActions | undefined) {
  onSettled(() => {
    let active = true;
    let refreshing = false;
    async function refresh() {
      const client = core?.terminalClient();
      if (
        !client ||
        client.welcome.principal.kind !== "owner" ||
        refreshing ||
        writing
      )
        return;
      const started = revision;
      refreshing = true;
      try {
        await Promise.all(
          ids.map(async (id) => {
            const result = await readPreference(client, id);
            if (
              result &&
              active &&
              started === revision &&
              core?.terminalClient() === client &&
              // The theme's copy follows a reset too, or the next start
              // would show the choice that was reset (ADE-204).
              (result.configured || id === "theme")
            )
              apply[id](result.value);
          }),
        );
      } catch {
        // Older cores and offline windows keep the saved device preferences.
      } finally {
        refreshing = false;
      }
    }
    void refresh();
    const timer = setInterval(() => void refresh(), 2000);
    return () => {
      active = false;
      clearInterval(timer);
    };
  });
}
