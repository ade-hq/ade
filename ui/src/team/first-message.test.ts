// The first message of a role that a person adds (projects.md 1.1): a wrong
// answer here throws away what the person wrote, or starts a role on a text
// that they emptied.
import { flush } from "solid-js";
import { afterEach, expect, test } from "vitest";
import {
  catalogs,
  language,
  languages,
  setLanguage,
  type Language,
} from "../strings";
import { addedKinds, firstMessage, shownMessage } from "./first-message";

/** Solid applies a write at its next flush; the window reaches it by itself. */
function use(chosen: Language) {
  setLanguage(chosen);
  flush();
}

const before = language();
afterEach(() => use(before));

test("a text that nobody changed is the one of the kind picked now", () => {
  for (const chosen of languages) {
    use(chosen);
    const texts = catalogs[chosen].wizard.introductions;
    for (const kind of addedKinds) {
      expect(shownMessage(kind, null, true)).toBe(texts[kind]);
      expect(firstMessage(kind, null, true)).toEqual({ prompt: texts[kind] });
    }
  }
});

test("the person's own text stays with every kind", () => {
  for (const kind of addedKinds) {
    expect(shownMessage(kind, " Check the login \n", true)).toBe(
      " Check the login \n",
    );
    expect(firstMessage(kind, " Check the login \n", true)).toEqual({
      prompt: "Check the login",
    });
  }
});

test("an emptied text counts as changed: no kind fills it again, and nothing goes", () => {
  for (const kind of addedKinds)
    for (const emptied of ["", " \n "]) {
      expect(shownMessage(kind, emptied, true)).toBe(emptied);
      expect(firstMessage(kind, emptied, true)).toEqual({});
    }
});

test("without role control only what the person wrote goes", () => {
  for (const kind of addedKinds) {
    expect(shownMessage(kind, null, false)).toBe("");
    expect(firstMessage(kind, null, false)).toEqual({});
    expect(firstMessage(kind, "Check the login", false)).toEqual({
      prompt: "Check the login",
    });
  }
});
