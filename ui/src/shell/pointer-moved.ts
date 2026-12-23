// WebKit repeats the last pointermove after a scroll, so a list that opens under
// a mouse lying still gets one too, and the next arrow would count from the row
// under it. The place is kept for the whole page: a list can come up later than
// the mouse has stopped.
let place: { x: number; y: number } | undefined;
let moved = false;
globalThis.document?.addEventListener(
  "pointermove",
  ({ clientX: x, clientY: y }) => {
    moved = !!place && (place.x !== x || place.y !== y);
    place = { x, y };
  },
  true,
);

/** Whether the `pointermove` being handled comes from a pointer that has moved. */
export const pointerMoved = () => moved;
