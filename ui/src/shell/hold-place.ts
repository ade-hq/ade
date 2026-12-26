// A list that grows by itself keeps what the person reads where it is: the row
// at the top of the window stays there while rows come in above it (ADE-933).
// On «Worktree» the row that the person pressed comes first: what the core says
// late makes the rows above it higher (ADE-935). Not left to scroll anchoring,
// which not every WebKit has.
import { isRendered } from "../format";
import { projectScroller } from "./project-scroller";

interface Anchor {
  row: Element;
  /**
   * From the list's own top, so what changes above the list does not count. A
   * pressed row's is from the top of all that scrolls, so there it does.
   */
  offset: number;
  scrolled: number;
}

/** A press by hand and one by keyboard; a link leads to a row by its focus. */
const presses = ["click", "focusin"] as const;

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

/** With `page`, the block the list stands in, a pressed row there is held. */
export function holdPlace(
  list: HTMLElement,
  rows: string,
  page?: HTMLElement,
): () => void {
  let anchor: Anchor | undefined;
  let pressed: Element | undefined;
  const offsetOf = (row: Element, scroller: Element) =>
    row.getBoundingClientRect().top +
    (row === pressed ? scroller.scrollTop : -list.getBoundingClientRect().top);
  const look = () => {
    anchor = undefined;
    const scroller = projectScroller();
    if (!scroller || !isRendered(list)) return;
    const top = sightTop(scroller);
    const under = (row: Element) =>
      isRendered(row) && row.getBoundingClientRect().top >= top;
    // Scrolled out of the window, it is no longer what the person looks at.
    if (
      pressed &&
      !(under(pressed) && pressed.getBoundingClientRect().top < innerHeight)
    )
      pressed = undefined;
    const row = pressed ?? [...list.querySelectorAll(rows)].find(under);
    if (row)
      anchor = {
        row,
        offset: offsetOf(row, scroller),
        scrolled: scroller.scrollTop,
      };
  };
  // Whoever goes on elsewhere on the page has left the row.
  const press = (event: Event) => {
    const row =
      event.target instanceof Element ? event.target.closest(rows) : null;
    pressed = row && list.contains(row) ? row : undefined;
    look();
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
      const moved = offsetOf(anchor.row, scroller) - anchor.offset;
      // From where it stood: a browser that has already moved it is not doubled.
      if (Math.abs(moved) >= 1) scroller.scrollTop = anchor.scrolled + moved;
    }
    look();
  });
  sizes.observe(list);
  if (page) {
    sizes.observe(page);
    for (const act of presses) window.addEventListener(act, press, true);
  }
  window.addEventListener("scroll", look, { capture: true, passive: true });
  return () => {
    sizes.disconnect();
    for (const act of presses) window.removeEventListener(act, press, true);
    window.removeEventListener("scroll", look, true);
  };
}
