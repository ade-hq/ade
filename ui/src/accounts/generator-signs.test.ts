// ADE-728: the signs of Rulesync stood in the core's English on a Russian page.
import { expect, test } from "vitest";
import { en } from "../i18n/en";
import { ru } from "../i18n/ru";
import { strings } from "../strings";
import { signLines } from "./generator-signs";

type Found = Parameters<typeof signLines>[0];

const words = strings.accounts.generator.signs;
const fence = "QWEN.md holds the Rulesync fence line";
const lock = ".rulesync-hooks-lock.json beside settings.json";

test("a sign is told by its kind, and a Rulesync source once", () => {
  expect(
    signLines({
      evidence: [
        "Rulesync source /rules names qwencode rules (global; assumes HOME of ADE)",
        "Rulesync source /rules names qwencode skills (global; assumes HOME of ADE)",
        fence,
        lock,
        "link into the home /fixture/.qwen",
        "link that leaves every known home",
        "Rulesync: /rules",
        "Rulesync: /more-rules",
      ],
      signs: [
        { kind: "source", folder: "/rules" },
        { kind: "source", folder: "/rules" },
        { kind: "fence", file: "QWEN.md" },
        { kind: "hooks_lock", file: "settings.json" },
        { kind: "home_link", folder: "/fixture/.qwen" },
        { kind: "outside_link" },
        { kind: "source", folder: "/rules" },
        { kind: "source", folder: "/more-rules" },
      ],
    }),
  ).toEqual([
    words.source("/rules", undefined),
    words.fence("QWEN.md"),
    words.hooksLock("settings.json"),
    words.homeLink("/fixture/.qwen"),
    words.outsideLink,
    words.source("/more-rules", undefined),
  ]);
});

test("the line of an older core stands as it came", () => {
  expect(signLines({ evidence: [fence, lock] })).toEqual([fence, lock]);
});

test("a kind of a newer core, or one without its name, shows its line", () => {
  const signs = [
    { kind: "fence", file: "QWEN.md" },
    { kind: "marker", file: "QWEN.md" },
    { kind: "hooks_lock" },
  ] as Found["signs"];
  expect(signLines({ evidence: [fence, "a new line", lock], signs })).toEqual([
    words.fence("QWEN.md"),
    "a new line",
    lock,
  ]);
});

test("its words", () => {
  const said = ({ signs }: typeof en.accounts.generator) => [
    signs.source("/rules", undefined),
    signs.fence("QWEN.md"),
    signs.hooksLock("hooks.json"),
    signs.homeLink("/fixture/.qwen"),
    signs.outsideLink,
  ];
  expect(said(ru.accounts.generator)).toEqual([
    "Rulesync настроен обновлять файлы программы. Папка настроек: /rules",
    "В QWEN.md есть строка, которую Rulesync оставляет в своих файлах",
    "Рядом с hooks.json лежит служебный файл Rulesync",
    "Некоторые файлы здесь ведут в папку другого аккаунта: /fixture/.qwen",
    "Некоторые файлы здесь ведут за пределы этой папки",
  ]);
  expect(said(en.accounts.generator)).toEqual([
    "Rulesync is set up to update agent program files. Settings folder: /rules",
    "QWEN.md has a line that Rulesync leaves in its files",
    "Rulesync keeps a file of its own next to hooks.json",
    "Some files here are links into another account's folder: /fixture/.qwen",
    "Some files here are links to files outside this folder",
  ]);
});
