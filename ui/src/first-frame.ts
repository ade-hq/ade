// Waits for the first frame of a page that may have none. A window that opens
// behind another one or minimized gets no animation frames until it is shown,
// so what the page must do anyway cannot wait for a frame alone
// (platform.md 8).

/** How long a shown page may take to its next frame before the work starts. */
export const FRAME_WAIT_MS = 250;

/** Runs `work` once: at the next frame, or after `FRAME_WAIT_MS` without one. */
export function afterFirstFrame(work: () => void): void {
  let done = false;
  const once = () => {
    if (done) return;
    done = true;
    cancelAnimationFrame(frame);
    clearTimeout(timer);
    work();
  };
  const frame = requestAnimationFrame(once);
  const timer = setTimeout(once, FRAME_WAIT_MS);
}
