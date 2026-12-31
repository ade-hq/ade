// ADE-1217: the counts of the unsaved changes kept the number format of the language the page
// loaded in.
import { flush } from "solid-js";
import { expect, test } from "vitest";
import { language, setLanguage } from "../strings";
import { folderText } from "./folder-changes-text";

const counts = (language: "ru" | "en") => {
  setLanguage(language);
  flush();
  const text = folderText();
  return [
    text.folder(12345),
    text.cutList(12345, 67890),
    text.commits.count(12345),
  ];
};

const ru = [
  "Новая папка, файлов: 12\u00a0345. Список не показан.",
  "Показано файлов: 12\u00a0345 из 67\u00a0890. Остальные смотрите в папке на компьютере.",
  "Коммитов: 12\u00a0345",
];

test("the counts of unsaved changes follow a change of language", () => {
  const before = language();
  try {
    expect(counts("ru")).toEqual(ru);
    expect(counts("en")).toEqual([
      "New folder, files: 12,345. The list is not shown.",
      "Files shown: 12,345 of 67,890. See the rest in the folder on the computer.",
      "Commits: 12,345",
    ]);
    expect(counts("ru")).toEqual(ru);
  } finally {
    setLanguage(before);
    flush();
  }
});
