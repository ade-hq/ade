// A list that grows by itself keeps what the person reads where it is: the row
// at the top of the window stays there while rows come in above it (ADE-933).
// Not left to scroll anchoring, which not every WebKit has.
import { isRendered } from "../format";
import { projectScroller } from "./project-scroller";

interface Anchor {
  row: Element;
  /** From the list's own top, so what changes above the list does not count. */
  offset: number;
  scrolled: number;
}

/** Where the rows come into sight: under what stays at the top of the window. */
function sightTop(scroller: Element): number {
  const own =
    scroller === document.scrollingElement
      ? 0
      : scroller.getBoundingClientRect().top;
  const heads = document.querySelectorAll(".topbar, .project-head-main");
  return Math.max(
    own,
    ...[...heads]
      .filter((head) => getComputedStyle(head).position === "sticky")
      .map((head) => head.getBoundingClientRect().bottom),
  );
}

export function holdPlace(list: HTMLElement, rows: string): () => void {
  let anchor: Anchor | undefined;
  const offsetOf = (row: Element) =>
    row.getBoundingClientRect().top - list.getBoundingClientRect().top;
  const look = () => {
    anchor = undefined;
    const scroller = projectScroller();
    if (!scroller || !isRendered(list)) return;
    const top = sightTop(scroller);
    for (const row of list.querySelectorAll(rows))
      if (isRendered(row) && row.getBoundingClientRect().top >= top) {
        anchor = { row, offset: offsetOf(row), scrolled: scroller.scrollTop };
        return;
      }
  };
  const sizes = new ResizeObserver(() => {
    const scroller = projectScroller();
    // Another keeper brings its own row back (`keepShown`).
    if (
      scroller &&
      anchor &&
      list.dataset.keeping === undefined &&
      isRendered(list) &&
      isRendered(anchor.row)
    ) {
      const moved = offsetOf(anchor.row) - anchor.offset;
      // From where it stood: a browser that has already moved it is not doubled.
      if (Math.abs(moved) >= 1) scroller.scrollTop = anchor.scrolled + moved;
    }
    look();
  });
  sizes.observe(list);
  window.addEventListener("scroll", look, { capture: true, passive: true });
  return () => {
    sizes.disconnect();
    window.removeEventListener("scroll", look, true);
  };
}
