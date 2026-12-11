import { createSignal, onCleanup } from "solid-js";

/** The window is wide enough for the terminal and the dialogue side by side. */
export const WIDE_QUERY = "(min-width: 70rem)";

export function createWide(): () => boolean {
  const media = window.matchMedia(WIDE_QUERY);
  const [wide, setWide] = createSignal(media.matches);
  const change = () => setWide(media.matches);
  media.addEventListener("change", change);
  onCleanup(() => media.removeEventListener("change", change));
  return wide;
}
