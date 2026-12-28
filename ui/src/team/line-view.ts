// Whether the person has had a line before their eyes: a press counts only on
// words that were on the screen (docs/contracts/tasks.md 3.3).

const LOOK_MS = 100;
/** A scroll or a phone's zoom can end within a pixel of the edge. */
const EDGE_PX = 1;

/** All of it is on the screen, and nothing stands before it. */
export function isWhole(line: HTMLElement): boolean {
  if (document.visibilityState === "hidden") return false;
  const box = line.getBoundingClientRect();
  // A phone's keyboard takes the lower part of the screen and leaves the page as it was, and a
  // page that is zoomed in reaches past the screen on each side.
  const screen = window.visualViewport;
  const top = screen?.offsetTop ?? 0;
  const bottom = top + (screen?.height ?? window.innerHeight);
  const left = screen?.offsetLeft ?? 0;
  const right = left + (screen?.width ?? window.innerWidth);
  if (
    !box.height ||
    !box.width ||
    box.top < top - EDGE_PX ||
    box.bottom > bottom + EDGE_PX ||
    box.left < left - EDGE_PX ||
    box.right > right + EDGE_PX
  )
    return false;
  // The message of the window lets a finger through, so no point below finds it.
  const notice = document.querySelector(".notice")?.getBoundingClientRect();
  if (notice && notice.top < box.bottom && notice.bottom > box.top)
    return false;
  // The head of the page stays at the top while the line goes under it.
  const through = (from: number, to: number) => [
    from + 2,
    (from + to) / 2,
    to - 2,
  ];
  return through(box.top, box.bottom).every((y) =>
    through(box.left, box.right).every((x) =>
      line.contains(document.elementFromPoint(x, y)),
    ),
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
  // The page can be hidden and back between two looks.
  document.addEventListener("visibilitychange", since);
  return {
    since,
    stop() {
      clearInterval(timer);
      document.removeEventListener("visibilitychange", since);
    },
  };
}
