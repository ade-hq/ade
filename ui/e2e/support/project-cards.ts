import type { Locator } from "@playwright/test";

/**
 * The state and the branch of each project's card, as they are drawn. The words
 * are measured letter by letter against every box that clips them: a box that
 * cuts its last letter still has its text. WebKit gives a word behind an
 * ellipsis the box of what is left of it, which leaves nothing, so the ellipsis
 * is off while they are measured: it changes no size.
 */
export function drawnCards(cards: Locator) {
  return cards.evaluateAll((items) =>
    items.map((item) => {
      const line = item.querySelector<HTMLElement>(".project-item-line")!;
      const state = line.querySelector<HTMLElement>(".project-item-state")!;
      const branch = line.querySelector<HTMLElement>(".project-item-branch")!;
      const clipping: HTMLElement[] = [];
      for (
        let box: HTMLElement | null = state;
        box && item.contains(box);
        box = box.parentElement
      )
        if (getComputedStyle(box).overflowX !== "visible") clipping.push(box);
      for (const box of clipping) box.style.textOverflow = "clip";
      const clips = clipping.map((box) => box.getBoundingClientRect());
      let words = "";
      /** What leaves a box that clips it, and what is broken inside a word. */
      const cut: string[] = [];
      const walker = document.createTreeWalker(state, NodeFilter.SHOW_TEXT);
      while (walker.nextNode()) {
        const node = walker.currentNode;
        // The client shows as its mark, and its name is only read.
        if (node.parentElement?.closest(".visually-hidden")) continue;
        words += node.textContent ?? "";
        for (const word of (node.textContent ?? "").matchAll(/\p{L}+/gu)) {
          const range = new Range();
          range.setStart(node, word.index);
          range.setEnd(node, word.index + word[0].length);
          const parts = [...range.getClientRects()];
          if (parts.length !== 1) cut.push(`broken: ${word[0]}`);
          for (const part of parts) {
            for (const clip of clips)
              if (
                part.left < clip.left - 0.5 ||
                part.right > clip.right + 0.5 ||
                part.top < clip.top - 0.5 ||
                part.bottom > clip.bottom + 0.5
              )
                cut.push(
                  `${word[0]}: ${part.right.toFixed(1)} of ${clip.right.toFixed(1)}`,
                );
          }
        }
      }
      for (const box of clipping) box.style.removeProperty("text-overflow");
      const lineBox = line.getBoundingClientRect();
      const branchBox = branch.getBoundingClientRect();
      const inLine = (box: DOMRect) =>
        box.top >= lineBox.top - 0.5 && box.bottom <= lineBox.bottom + 0.5;
      return {
        words: words.trim(),
        cut,
        branch: {
          /** `false`: it left the line. Nothing between the two is right. */
          shown: inLine(branchBox)
            ? true
            : branchBox.top >= lineBox.bottom - 0.5
              ? false
              : "in part",
          whole: branch.scrollWidth <= branch.clientWidth,
        },
      };
    }),
  );
}
