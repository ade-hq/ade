// Whether the person has had a line before their eyes: a press counts only on
// words that were on the screen (docs/contracts/tasks.md 3.3).

const LOOK_MS = 100;
/** A scroll or a phone's zoom can end within a pixel of the edge. */
const EDGE_PX = 1;

/** All of it is on the screen, and nothing stands before it. */
export function isWhole(line: HTMLElement): boolean {
  const box = line.getBoundingClientRect();
  // A phone's keyboard takes the lower part of the screen and leaves the page as it was.
  const screen = window.visualViewport;
  const top = screen?.offsetTop ?? 0;
  const bottom = top + (screen?.height ?? window.innerHeight);
  if (!box.height || box.top < top - EDGE_PX || box.bottom > bottom + EDGE_PX)
    return false;
  // The message of the window lets a finger through, so no point below finds it.
  const notice = document.querySelector(".notice")?.getBoundingClientRect();
  if (notice && notice.top < box.bottom && notice.bottom > box.top)
    return false;
  // The head of the page stays at the top while the line goes under it.
  return [box.top + 2, box.bottom - 2].every((y) =>
    line.contains(document.elementFromPoint(box.left + 2, y)),
  );
}

/**
 * The line and the button that it stands at come into view together. Only while no
 * finger aims at the button: as the person chooses or types.
 */
export function showWithButton(lineId: string, button: Element | undefined) {
  const line = document.getElementById(lineId);
  if (!line || !button) return;
  const [one, other] = [line, button].map((it) => it.getBoundingClientRect());
  const height =
    Math.max(one!.bottom, other!.bottom) - Math.min(one!.top, other!.top);
  const head = getComputedStyle(document.documentElement).scrollPaddingTop;
  const below = getComputedStyle(line).scrollMarginBottom;
  const room =
    (window.visualViewport?.height ?? window.innerHeight) -
    (Number.parseFloat(head) || 0) -
    (Number.parseFloat(below) || 0);
  // A tall field between them: what the person types stays in sight, and the answer waits.
  if (height > room) return;
  for (const part of [line, button]) part.scrollIntoView({ block: "nearest" });
}

export interface LineView {
  /** Since when all of the line has been on the screen; undefined while it is not. */
  since(): number | undefined;
}

export function watchLine(line: HTMLElement): LineView & { stop(): void } {
  let from: number | undefined;
  const since = () =>
    (from = isWhole(line) ? (from ?? performance.now()) : undefined);
  since();
  const timer = setInterval(since, LOOK_MS);
  return { since, stop: () => clearInterval(timer) };
}
