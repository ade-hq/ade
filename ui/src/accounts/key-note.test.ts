// ADE-665: a folder whose client is signed in with a key was told to set the key up.
import { expect, test } from "vitest";
import { en } from "../i18n/en";
import { ru } from "../i18n/ru";
import { strings } from "../strings";
import { keyNoteFor, type AccountFormMode } from "./AccountForm";

const form = strings.accounts.form;
const folder: AccountFormMode = {
  kind: "register",
  path: "/accounts/found",
  generator: null,
};

test("only a folder that has its key says that the key is there", () => {
  const signedIn = { ...folder, signedIn: true };
  for (const client of ["claude_code", "open_code2"] as const)
    expect(keyNoteFor(client, { ...signedIn, keySet: true })).toBe(
      form.keySetNote,
    );
  // Signed in another way: the key that the person chose is still to be set up.
  for (const mode of [folder, signedIn, { kind: "create" }] as const) {
    expect(keyNoteFor("claude_code", mode)).toBe(form.keyNote);
    expect(keyNoteFor("open_code2", mode)).toBe(form.openCodeKeyNote);
  }
});

test("its words", () => {
  expect(ru.accounts.form.keySetNote).toBe(
    "adehq не хранит ключи. Ключ уже настроен в этой папке.",
  );
  expect(en.accounts.form.keySetNote).toBe(
    "adehq keeps no keys. The key is already set up in this folder.",
  );
});
