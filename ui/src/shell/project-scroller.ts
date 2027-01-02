/**
 * Wide layouts scroll the tab body, tablets scroll the pane, and phones
 * scroll the document.
 */
export function projectScroller() {
  const body = document.querySelector<HTMLElement>(".pane .project-body");
  if (body && getComputedStyle(body).overflowY === "auto") return body;
  const pane = body?.closest(".pane");
  return pane && getComputedStyle(pane).overflowY === "auto"
    ? pane
    : document.scrollingElement;
}
