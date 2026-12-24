// PROBE ADE-633, not for main: writes to desktop.log each size of the page with
// what the window and the media query say about full screen, and F9 takes the
// room for the traffic lights out of the header or gives it back.
import { invoke, isTauri } from "@tauri-apps/api/core";

if (isTauri()) {
  let writing: Promise<unknown> = Promise.resolve();
  const note = (why: string) => {
    const at = Date.now();
    const query = matchMedia("(display-mode: fullscreen)").matches;
    const size = `${innerWidth}x${innerHeight} of ${screen.width}x${screen.height}`;
    writing = writing
      .then(() => invoke<boolean>("window_maximized"))
      .then((full) =>
        invoke("core_not_reached", {
          reason: `probe ${why} ${at} full-screen ${full} after ${Date.now() - at} ms, media query ${query}, ${size}`,
        }),
      )
      .catch(() => undefined);
  };
  note("start");
  addEventListener("resize", () => note("resize"));
  const style = document.createElement("style");
  style.textContent = `
    :root[data-probe-no-room] { --traffic-lights-block: 0px; }
    :root[data-probe-no-room] .topbar[data-traffic-lights] {
      --traffic-lights: 0px;
      padding-inline-start: var(--space-4);
    }`;
  document.head.append(style);
  addEventListener(
    "keydown",
    (event) => {
      if (event.code !== "F9") return;
      document.documentElement.toggleAttribute("data-probe-no-room");
      note("room");
    },
    true,
  );
}
