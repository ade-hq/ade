// PROBE ADE-633, not for main: writes to desktop.log each size of the page and
// each change of what the window says about full screen, with the time, and F9
// takes the room for the traffic lights out of the header or gives it back.
import { invoke, isTauri } from "@tauri-apps/api/core";

if (isTauri()) {
  let last: boolean | undefined;
  let watching = 0;
  const ask = async (why: string, always: boolean) => {
    const at = Date.now();
    const size = `${innerWidth}x${innerHeight} of ${screen.width}x${screen.height}`;
    const query = matchMedia("(display-mode: fullscreen)").matches;
    const full = await invoke<boolean>("window_maximized");
    if (!always && full === last) return;
    last = full;
    await invoke("core_not_reached", {
      reason: `probe ${why} ${at} full-screen ${full}, media query ${query}, ${size}`,
    });
  };
  // After each new size, asks every 50 ms for 3 s when the window changes its
  // mind: on the way out its answer may come after the last new size.
  const watch = async () => {
    const mine = ++watching;
    for (let i = 0; i < 60 && mine === watching; i++) {
      await new Promise((done) => setTimeout(done, 50));
      await ask("change", false);
    }
  };
  void ask("start", true);
  addEventListener("resize", () => {
    void ask("resize", true).then(watch);
  });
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
      void ask("room", true);
    },
    true,
  );
}
