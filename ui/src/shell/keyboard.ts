function followFocusedField(scroller: HTMLElement, reveal: () => void) {
  const measure = () => {
    const field = document.activeElement;
    if (!field || !scroller.contains(field)) return;
    const box = field.getBoundingClientRect();
    const bounds = scroller.getBoundingClientRect();
    return {
      field,
      position: box.top - bounds.top + scroller.scrollTop,
      height: box.height,
      available: bounds.height,
      visible: box.top >= bounds.top - 0.5 && box.bottom <= bounds.bottom + 0.5,
    };
  };
  type Reading = NonNullable<ReturnType<typeof measure>>;
  const sameLayout = (last: Reading, next: Reading) =>
    last.field === next.field &&
    Math.abs(last.position - next.position) < 1 &&
    last.height === next.height &&
    last.available === next.available;
  let previous = measure();
  const focused = () => {
    previous = measure();
  };
  const scrolled = () => {
    const next = measure();
    // A scroll with the same layout can move away from the field. Leave a
    // layout change to the observer, including any browser scroll anchoring.
    if (!previous || !next || sameLayout(previous, next)) previous = next;
  };
  const observer = new ResizeObserver(() => {
    const next = measure();
    const clipped =
      previous?.visible &&
      next &&
      previous.field === next.field &&
      !next.visible &&
      !sameLayout(previous, next);
    previous = next;
    if (clipped) {
      reveal();
      previous = measure();
    }
  });
  observer.observe(scroller);
  for (const row of scroller.children) observer.observe(row);
  scroller.addEventListener("focusin", focused);
  scroller.addEventListener("scroll", scrolled, { passive: true });
  return () => {
    observer.disconnect();
    scroller.removeEventListener("focusin", focused);
    scroller.removeEventListener("scroll", scrolled);
  };
}

/**
 * Keeps a phone sheet above the on-screen keyboard, which takes the lower part
 * of the screen and leaves the layout as it was. The sheet's styles read the
 * height in view and the height the keyboard covers. Returns the cleanup.
 */
export function aboveKeyboard(
  sheet: () => HTMLElement | undefined,
  resized?: () => void,
): (() => void) | undefined {
  const viewport = window.visualViewport;
  if (!viewport) return;
  let stopFollowing: (() => void) | undefined;
  const place = () => {
    const bottom = Math.max(
      0,
      window.innerHeight - viewport.height - viewport.offsetTop,
    );
    const style = sheet()?.style;
    style?.setProperty("--sheet-viewport", `${viewport.height}px`);
    style?.setProperty("--sheet-keyboard", `${bottom}px`);
  };
  const followLayout = () => {
    stopFollowing?.();
    stopFollowing = undefined;
    if (
      !resized ||
      viewport.scale !== 1 ||
      viewport.height >= window.innerHeight
    )
      return;
    const scroller = sheet()?.querySelector<HTMLElement>("[data-place-scroll]");
    if (scroller) stopFollowing = followFocusedField(scroller, resized);
  };
  const resize = () => {
    place();
    resized?.();
    followLayout();
  };
  place();
  followLayout();
  viewport.addEventListener("resize", resize);
  viewport.addEventListener("scroll", place);
  return () => {
    stopFollowing?.();
    viewport.removeEventListener("resize", resize);
    viewport.removeEventListener("scroll", place);
  };
}
