#!/usr/bin/env node
// Makes the private rules file of scripts/check-public.mjs, on a machine of
// the team that has the private material. The file stays with that material,
// outside this tree: it is passed with --fingerprints or named by the Git
// setting ade.privateFingerprints.
//
//   node scripts/public-fingerprints.mjs [options] > <private rules file>
//
//   --private-git <dir>   a Git repository of the private history; every
//                         object in its database counts, unreachable ones too
//   --public-git <dir> --public-ref <ref>
//                         objects reachable from this public ref are not private
//   --quotes <path>       the owner's words: «…» in text files and "quote"
//                         fields of JSON lines, files or folders
//   --prose <path>        private prose (.md and .txt), files or folders
//   --names <dir>         each joined subfolder name (a-b) is a private term
//   --terms-from <path>   IPv4 addresses and UUIDs in these files are private
//   --term <word>         one private term
//   --patterns <file>     the team's own patterns, a JSON list of
//                         {"source", "flags", "rule"}, copied as they are
//   --kept <file>         writes what was left out because the public tree
//                         already has it, for the reviewer
//
// The public tree is the current directory as Git lists it. Anything the tree
// already contains is left out of every set except the ids: a private commit
// id in the tree stops the run instead.
import { execFileSync } from "node:child_process";
import { readFileSync, readdirSync, statSync, writeFileSync } from "node:fs";
import { extname, join } from "node:path";
import {
  hash,
  hashBytes,
  hexRuns,
  proseWindow,
  proseWords,
  quoteWords,
  quoted,
  shingles,
  terms,
  treeTexts,
  words,
} from "./check-public.mjs";

const args = process.argv.slice(2);
const options = {};
for (let i = 0; i < args.length; i += 2) {
  const [name, value] = [args[i], args[i + 1]];
  if (!name.startsWith("--") || value === undefined)
    throw new Error(`bad argument ${name}`);
  (options[name.slice(2)] ??= []).push(value);
}
const one = (name) => options[name]?.[0];

function files(path, extensions) {
  const stat = statSync(path);
  if (stat.isFile()) return [path];
  const out = [];
  for (const entry of readdirSync(path, { withFileTypes: true })) {
    if (entry.name === ".git" || entry.name === "node_modules") continue;
    const child = join(path, entry.name);
    if (entry.isDirectory()) out.push(...files(child, extensions));
    else if (
      entry.isFile() &&
      (!extensions || extensions.includes(extname(entry.name).toLowerCase()))
    )
      out.push(child);
  }
  return out;
}

function text(file) {
  const contents = readFileSync(file);
  return contents.includes(0) ? "" : contents.toString("utf8");
}

const sets = {
  ids7: new Map(),
  terms: new Map(),
  quotes: new Map(),
  quote3: new Map(),
  quote5: new Map(),
  prose: new Map(),
};
const add = (set, item) => sets[set].set(item, hash(set, item));

// Ids: every object of the private databases, less the public history.
const publicObjects = new Set();
if (one("public-git")) {
  const ref = one("public-ref") ?? "HEAD";
  for (const line of execFileSync(
    "git",
    ["-C", one("public-git"), "rev-list", "--objects", ref],
    { encoding: "utf8", maxBuffer: 1 << 30 },
  ).split("\n"))
    if (line) publicObjects.add(line.slice(0, 40));
}
// The reviewed tree's own objects are public too.
for (const line of execFileSync(
  "git",
  ["ls-tree", "-r", "-t", "--format=%(objectname)", "HEAD"],
  { encoding: "utf8", maxBuffer: 1 << 30 },
).split("\n"))
  if (line) publicObjects.add(line);
publicObjects.add(
  execFileSync("git", ["rev-parse", "HEAD^{tree}"], {
    encoding: "utf8",
  }).trim(),
);
for (const repository of options["private-git"] ?? []) {
  for (const id of execFileSync(
    "git",
    [
      "-C",
      repository,
      "cat-file",
      "--batch-all-objects",
      "--batch-check=%(objectname)",
    ],
    { encoding: "utf8", maxBuffer: 1 << 30 },
  ).split("\n")) {
    if (!/^[0-9a-f]{40}$/.test(id) || publicObjects.has(id)) continue;
    add("ids7", id.slice(0, 7));
  }
}

// The owner's words.
for (const path of options.quotes ?? []) {
  for (const file of files(path, [".md", ".txt", ".jsonl", ".json"])) {
    const contents = text(file);
    const found = quoted(contents).filter((quote) => !quote.startsWith("'"));
    if (file.endsWith(".jsonl"))
      for (const line of contents.split("\n")) {
        if (!line.trim()) continue;
        try {
          const record = JSON.parse(line);
          if (typeof record.quote === "string") found.push(record.quote);
        } catch {
          // not a JSON line
        }
      }
    for (const quote of found) {
      // Only «…» and JSON quotes are the owner's; "…" in these files is
      // anyone's, so it adds only whole-quote and long-run fingerprints.
      const list = words(quote);
      if (list.length >= 2) add("quotes", list.join(" "));
      for (const item of shingles(list, 3)) add("quote3", item);
      for (const item of shingles(list, quoteWords)) add("quote5", item);
    }
  }
}

// Private prose: winnowed word runs. In each window of proseWindow runs the
// smallest hash is kept, so a shared run of proseWindow + proseWords - 1 words
// always leaves a fingerprint that the check finds.
for (const path of options.prose ?? []) {
  for (const file of files(path, [".md", ".txt"])) {
    const runs = shingles(words(text(file)), proseWords).map((item) => [
      item,
      hash("prose", item),
    ]);
    if (runs.length <= proseWindow) {
      for (const [item] of runs) add("prose", item);
      continue;
    }
    for (let start = 0; start + proseWindow <= runs.length; start++) {
      let best = start;
      for (let i = start + 1; i < start + proseWindow; i++)
        if (runs[i][1].compare(runs[best][1]) <= 0) best = i;
      add("prose", runs[best][0]);
    }
  }
}

// Private terms.
for (const directory of options.names ?? [])
  for (const entry of readdirSync(directory, { withFileTypes: true }))
    // Only joined names: a one-word name such as a product or a common word
    // would also match ordinary text.
    if (
      entry.isDirectory() &&
      /^[a-z0-9]+(?:[-_][a-z0-9]+)+$/i.test(entry.name)
    )
      add("terms", entry.name.toLowerCase());
for (const path of options["terms-from"] ?? [])
  for (const file of files(path)) {
    const contents = text(file);
    for (const address of contents.match(
      /(?<![\d.])(?:\d{1,3}\.){3}\d{1,3}(?![\d.])/g,
    ) ?? [])
      if (!/^(?:127|0)\./.test(address)) add("terms", address);
    for (const uuid of contents.match(
      /[0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12}/gi,
    ) ?? [])
      add("terms", uuid.toLowerCase());
  }
for (const term of options.term ?? []) add("terms", term.toLowerCase());

// Leave out what the reviewed public tree already holds.
const tree = treeTexts(process.cwd());
const present = {
  terms: new Set(),
  quotes: new Set(),
  quote3: new Set(),
  quote5: new Set(),
  prose: new Set(),
};
const idHits = [];
for (const [file, contents] of tree) {
  for (const term of terms(contents)) present.terms.add(term);
  for (const quote of quoted(contents))
    present.quotes.add(words(quote).join(" "));
  const list = words(contents);
  for (const item of shingles(list, 3)) present.quote3.add(item);
  for (const item of shingles(list, quoteWords)) present.quote5.add(item);
  for (const item of shingles(list, proseWords)) present.prose.add(item);
  for (const run of [...hexRuns(contents), ...hexRuns(file)])
    if (sets.ids7.has(run.slice(0, 7))) idHits.push(`${file}: ${run}`);
}
if (idHits.length) {
  console.error(`private commit ids in the public tree:\n${idHits.join("\n")}`);
  process.exit(1);
}
const kept = [];
for (const [name, seen] of Object.entries(present))
  for (const item of sets[name].keys())
    if (seen.has(item)) {
      sets[name].delete(item);
      kept.push(`${name}\t${item}`);
    }
if (one("kept")) writeFileSync(one("kept"), `${kept.sort().join("\n")}\n`);

const encode = (map) =>
  Buffer.concat(
    [...new Set([...map.values()].map((key) => key.toString("hex")))]
      .sort()
      .map((key) => Buffer.from(key, "hex")),
  ).toString("base64");
const output = {
  version: 1,
  hashBytes,
  proseWords,
  proseWindow,
  quoteWords,
  counts: Object.fromEntries(
    Object.entries(sets).map(([name, map]) => [name, map.size]),
  ),
  sets: Object.fromEntries(
    Object.entries(sets).map(([name, map]) => [name, encode(map)]),
  ),
  patterns: (options.patterns ?? []).flatMap((file) => {
    const list = JSON.parse(readFileSync(file, "utf8"));
    for (const { source, flags, rule } of list) {
      new RegExp(source, flags); // fails here on a pattern that does not compile
      if (typeof rule !== "string" || !rule)
        throw new Error(`${file}: a pattern without a rule`);
    }
    return list.map(({ source, flags, rule }) => ({ source, flags, rule }));
  }),
};
process.stdout.write(`${JSON.stringify(output, null, 2)}\n`);
console.error(
  `fingerprints: ${JSON.stringify(output.counts)}; left out as already public: ${kept.length}`,
);
