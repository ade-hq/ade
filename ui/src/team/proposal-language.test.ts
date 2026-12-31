// ADE-1217: the headings of the areas in «Предложения» and «Решения» were copied when the page
// loaded, and kept that language after a change in Settings.
import { flush } from "solid-js";
import { expect, test } from "vitest";
import { language, setLanguage } from "../strings";
import { ownerTopicName } from "./ProposalCard";

const headings = (language: "ru" | "en") => {
  setLanguage(language);
  flush();
  return ["development", "product"].map(ownerTopicName);
};

test("an area's heading follows a change of language", () => {
  const before = language();
  try {
    expect(headings("ru")).toEqual(["Разработка", "Продукт"]);
    expect(headings("en")).toEqual(["Development", "Product"]);
    expect(headings("ru")).toEqual(["Разработка", "Продукт"]);
  } finally {
    setLanguage(before);
    flush();
  }
});
