import { flush } from "solid-js";
import { expect, test } from "vitest";
import { language, setLanguage } from "../strings";
import { startHint, startLine, type Start } from "./StartAccounts";

const cases: { start: Start; en: string; ru: string }[] = [
  {
    start: { kind: "account", label: "Work", by: "project" },
    en: "“Work”, the project's account",
    ru: "«Work», аккаунт проекта",
  },
  {
    start: { kind: "none" },
    en: "No account. The program will use the folder from your environment.",
    ru: "Аккаунта нет. Программа возьмёт папку из вашего окружения.",
  },
  {
    start: { kind: "notInstalled" },
    en: "Not installed.",
    ru: "Программа не установлена.",
  },
  {
    start: { kind: "unusable", label: "Work", reason: "signed_out" },
    en: "The tab will open without the “Work” account. Reason: it is signed out. The program will use the folder from your environment.",
    ru: "Вкладка откроется без аккаунта «Work». Причина: вход не выполнен. Программа возьмёт папку из вашего окружения.",
  },
  {
    start: { kind: "failed" },
    en: "Could not find out the account.",
    ru: "Не удалось узнать аккаунт.",
  },
];

test.each(["en", "ru"] as const)(
  "%s uses dedicated launch hints for all five account outcomes",
  (locale) => {
    const previous = language();
    setLanguage(locale);
    flush();
    try {
      for (const row of cases) {
        const hint = startHint("claude_code", row.start);
        expect(hint).toBe(row[locale]);
        expect(hint).not.toContain("Claude Code");
        expect(hint).not.toBe(startLine("claude_code", row.start));
      }
    } finally {
      setLanguage(previous);
      flush();
    }
  },
);
