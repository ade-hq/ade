// PROBE ADE-633, not for main: writes to desktop.log when the page gets a new
// size, when the way out of full screen begins and when the room for the
// traffic lights goes or comes.
import { invoke, isTauri } from "@tauri-apps/api/core";

if (isTauri()) {
  const root = document.documentElement;
  let writing: Promise<unknown> = Promise.resolve();
  const note = (why: string) => {
    const room = root.hasAttribute("data-traffic-lights");
    const reason = `probe ${why} ${Date.now()} room ${room}, ${innerWidth}x${innerHeight}`;
    writing = writing
      .then(() => invoke("core_not_reached", { reason }))
      .catch(() => undefined);
  };
  new MutationObserver(() => note("room")).observe(root, {
    attributeFilter: ["data-traffic-lights"],
  });
  addEventListener("resize", () => note("resize"));
  addEventListener("ade-full-screen-ends", () => note("ends"));
}
