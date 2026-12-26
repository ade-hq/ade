import type { Worktree } from "./data/projects-source";
import { appName } from "./i18n/app-name";
import { strings } from "./strings";

const graphemes = new Intl.Segmenter(strings.locale, {
  granularity: "grapheme",
});

/** The first user-perceived character, so an emoji or a CJK name keeps its whole first glyph. */
export function initial(name: string): string {
  const first = graphemes.segment(name.trim())[Symbol.iterator]().next();
  return first.done
    ? "?"
    : first.value.segment.toLocaleUpperCase(strings.locale);
}

/**
 * Words of ours that stand alone, as a row of a journal does. The product's name
 * is written small everywhere, at the start of a sentence too.
 */
export function sentence(words: string): string {
  return words.startsWith(appName)
    ? words
    : `${initial(words)}${words.slice(1)}`;
}

/** The folder a worktree lives in: its task folder, or the last path segment. */
export function folderName(worktree: Worktree): string {
  return worktree.task || lastSegment(worktree.path);
}

export function lastSegment(path: string): string {
  return (
    path
      .split(/[\\/]+/)
      .filter(Boolean)
      .at(-1) ?? path
  );
}

/** Whether the element takes part in layout (not `display: none`, not detached). */
export function isRendered(element: Element): boolean {
  return element.isConnected && element.getClientRects().length > 0;
}
