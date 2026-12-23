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
  const place = () => {
    const bottom = Math.max(
      0,
      window.innerHeight - viewport.height - viewport.offsetTop,
    );
    const style = sheet()?.style;
    style?.setProperty("--sheet-viewport", `${viewport.height}px`);
    style?.setProperty("--sheet-keyboard", `${bottom}px`);
  };
  const resize = () => {
    place();
    resized?.();
  };
  place();
  viewport.addEventListener("resize", resize);
  viewport.addEventListener("scroll", place);
  return () => {
    viewport.removeEventListener("resize", resize);
    viewport.removeEventListener("scroll", place);
  };
}
