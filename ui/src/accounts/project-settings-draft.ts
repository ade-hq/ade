import { createRenderEffect, type Accessor } from "solid-js";
import { strings } from "../strings";

export interface ProjectSettingsDraft {
  available: Accessor<boolean>;
  onDirty: (dirty: boolean) => void;
}

export const settingsDraftOffline = () =>
  strings.overview.settings.unsavedOffline;

/** Disabling a focused input can move focus to the body, especially on a phone. */
export function keepSettingsFocus(
  section: Accessor<HTMLElement | undefined>,
  blocked: Accessor<boolean>,
) {
  createRenderEffect(
    () => {
      if (!blocked()) return;
      const container = section();
      const focused = document.activeElement;
      if (container && focused && container.contains(focused))
        return { container, focused };
    },
    (held) => {
      if (!held) return;
      const { container, focused } = held;
      queueMicrotask(() => {
        if (
          blocked() &&
          container.isConnected &&
          (document.activeElement === focused ||
            document.activeElement === document.body) &&
          (!focused.isConnected || focused.matches(":disabled"))
        ) {
          container.focus({ preventScroll: true });
        }
      });
    },
  );
}
