// The product is adehq in every line that a person reads (ADE-549). The texts
// made by a function are not read here.
import { flush } from "solid-js";
import { afterAll, expect, test } from "vitest";
import { dailyBackupsText } from "../core/daily-backups-copy";
import { catalogs, languages, setLanguage } from "../strings";

afterAll(() => setLanguage("en"));

const former = /[^"]*\bADE\b[^"]*/g;

test.each(languages)("no line has the former name, %s", (language) => {
  setLanguage(language);
  flush();
  const lines = JSON.stringify([catalogs[language], dailyBackupsText()]);
  expect(lines).toContain("adehq");
  expect(lines.match(former) ?? []).toEqual([]);
});
