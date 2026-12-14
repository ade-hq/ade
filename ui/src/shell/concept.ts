// ADE-201: design concepts behind a URL flag, on this task's branch only. A
// concept is a theme of its own (themes.ts) plus a stylesheet whose rules all
// sit under `:root[data-concept="<id>"]`, so without the flag nothing in the
// product looks different. `?concept=stage` turns on «stage».
import { applyTheme, type ThemeId } from "./themes";
import "./concepts/stage.css";

const concepts = { stage: "stage" } as const satisfies Record<string, ThemeId>;

type ConceptId = keyof typeof concepts;

function isConcept(value: string | null): value is ConceptId {
  return value !== null && Object.hasOwn(concepts, value);
}

/** The concept the address names, if it is one we have. */
export function conceptFrom(search: string): ConceptId | null {
  const value = new URLSearchParams(search).get("concept");
  return isConcept(value) ? value : null;
}

/** Puts the concept the address names in force for the whole document. */
export function applyConcept(search: string = location.search): void {
  const id = conceptFrom(search);
  if (!id) return;
  applyTheme(concepts[id]);
  document.documentElement.dataset.concept = id;
}

/** The concept in force for this page, if any (set once at start). */
export function activeConcept(): ConceptId | null {
  const value =
    typeof document === "undefined"
      ? null
      : (document.documentElement.dataset.concept ?? null);
  return isConcept(value) ? value : null;
}
