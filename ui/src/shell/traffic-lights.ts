// macOS keeps its traffic lights over the window's top start corner (ADE-199):
// a surface that reaches that corner reads the attribute this sets on the root
// to start after or below them. In full screen the lights leave the page. With
// the mouse at the upper edge macOS slides them out in a strip of its own, over
// the whole header, so nothing there keeps them room (ADE-633).
import { invoke } from "@tauri-apps/api/core";

export function leaveRoomForTrafficLights() {
  const show = (shown: boolean) =>
    document.documentElement.toggleAttribute("data-traffic-lights", shown);
  const ask = () => {
    invoke<boolean>("window_full_screen").then(
      (full) => show(full !== true),
      (error: unknown) => console.error("full screen unread", error),
    );
  };
  show(true);
  // A page can be loaded again in full screen, with no new size after it.
  ask();
  // app/src-tauri/src/window_frame.rs says so as the way out begins, before
  // macOS shows the smaller window with its lights.
  addEventListener("ade-full-screen-ends", () => show(true));
  // On the way in the page gets its new size at the start of macOS's fade. The
  // room goes with it, so nobody sees it jump.
  addEventListener("resize", ask);
}
