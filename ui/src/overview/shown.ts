import { createEffect, createSignal, onCleanup } from "solid-js";
import { isRendered } from "../format";

/** Project tabs stay mounted when hidden: true while the element is shown. */
export function createShown(node: () => HTMLElement | undefined) {
  const [shown, setShown] = createSignal(false);
  createEffect(node, (root) => {
    if (!root) return;
    const observer = new ResizeObserver(() =>
      setShown((was) => was || isRendered(root)),
    );
    observer.observe(root);
    onCleanup(() => observer.disconnect());
  });
  return shown;
}
