// PROBE ADE-199, not for main: writes to desktop.log each time the system's
// answer to «is the window zoomed» or the page's size changes, with the time.
import { invoke, isTauri } from "@tauri-apps/api/core";

if (isTauri()) {
  let last = "";
  let reading: Promise<unknown> = Promise.resolve();
  const read = () => {
    reading = reading
      .then(() => invoke<boolean>("window_maximized"))
      .then((zoomed) => {
        const line = `zoomed-${zoomed} ${innerWidth}x${innerHeight}`;
        if (line === last) return undefined;
        last = line;
        return invoke("core_not_reached", {
          reason: `probe ${line} ${Date.now()}`,
        });
      })
      .catch(() => undefined);
  };
  setInterval(read, 100);
}
