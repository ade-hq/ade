import { createSignal, onCleanup } from "solid-js";

/** The width up to which the styles give a phone its own layout. */
export const PHONE_QUERY = "(max-width: 43.99rem)";

/** A short desktop window still has the rail and the project's own tabs. */
export const SHORT_TERMINALS = "(min-width: 44rem) and (max-height: 42rem)";
/** Widths and heights where the terminals view uses its compact header. */
export const COMPACT_TERMINALS = `${PHONE_QUERY}, ${SHORT_TERMINALS}`;
/** A phone under a finger, which gets keys under a question (terminal.css). */
export const TOUCH_PHONE_QUERY = `(pointer: coarse) and ${PHONE_QUERY}`;

/** Whether the window matches the query now. */
export function createMedia(query: string): () => boolean {
  const media = window.matchMedia(query);
  const [matches, setMatches] = createSignal(media.matches);
  const change = () => setMatches(media.matches);
  media.addEventListener("change", change);
  onCleanup(() => media.removeEventListener("change", change));
  return matches;
}
