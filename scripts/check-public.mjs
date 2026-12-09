#!/usr/bin/env node
// Private content in the public tree. Everything committed here is published,
// and so is every CI log, so the check has public rules and private ones.
//
// The public rules need no private material; CI and every clone run them:
// - an IPv4 address in a private range (10/8, 172.16/12, 192.168/16,
//   169.254/16, 100.64/10), dotted or as four numbers in brackets, other than
//   the example addresses below;
// - an e-mail address outside reserved example domains and GitHub noreply;
// - a home directory other than the example ones;
// - a commit id in prose (Markdown files and commit messages) that is not a
//   commit of the public history, unless it belongs to a link;
// - a quoted person: words in «» or “” with Cyrillic letters, on a line that
//   says someone said them;
// - a dated record of what the owner, PM or lead said.
//
// The private rules run before anything is published, on a machine of the
// team: --fingerprints <file>, or the Git setting ade.privateFingerprints,
// names a file kept with the private material. It holds the team's own
// patterns and truncated SHA-256 fingerprints of private commit ids, terms,
// quotes and word runs, made by scripts/public-fingerprints.mjs. It never
// enters this tree: a fingerprint of a 7-digit id or of an address is
// reversed by trying them all.
//
// A finding names the file, the line and the rule, never the text, so a CI
// log does not repeat what was found. --show-matches adds the text, for a
// terminal of the team.
//
//   node scripts/check-public.mjs [--tree <directory>] [--fingerprints <file>] [--show-matches]
//   node scripts/check-public.mjs --history [--fingerprints <file>] [--show-matches]
//   node scripts/check-public.mjs --push <remote> <url>   (the pre-push hook, refs on stdin)
//
// Without --tree it reads the files Git tracks or would add here; the commit
// id rule needs the full history and is skipped in a shallow clone or with
// --tree.
//
// --history checks the commits reachable from HEAD: the history starts at the
// public first commit, every author and committer e-mail is a GitHub noreply
// address, and the messages pass the rules. Names are not checked: a
// fingerprint of a name is confirmed by guessing it.
//
// --push is what .githooks/pre-push runs before a push to the public
// repository; pushes elsewhere pass. For each pushed commit: its history
// starts at the public first commit; with ade.privateMain set (the private
// main, in the team's clone refs/remotes/archive/main), it reaches no commit
// of that history the public main lacks; the commits the public main lacks
// carry noreply e-mails and pass the rules, and so do the files they change.
import { execFileSync } from "node:child_process";
import { createHash } from "node:crypto";
import { readFileSync, readdirSync, statSync } from "node:fs";
import { join, relative, sep } from "node:path";
import { fileURLToPath } from "node:url";

const domain = "ade-public-tree/1";
export const hashBytes = 6;
export const proseWords = 6;
export const proseWindow = 32;
export const quoteWords = 5;
// The first commit of the public repository; history from anywhere else is
// the private one.
export const publicRoots = ["f01b8fcda036aa88800b866995ed009bcbe2002f"];
// The public repository as a remote URL.
export const publicRepository =
  /^(?:https:\/\/github\.com\/|git@github\.com:|ssh:\/\/git@github\.com\/)ade-hq\/ade(?:\.git)?\/?$/i;
// Addresses in private ranges that the tests and contracts use as examples.
const exampleAddresses = new Set([
  "10.0.0.5",
  "100.64.0.9",
  "169.254.10.1",
  "172.16.1.2",
  "192.168.1.20",
]);
// Example home directories: /home/user, C:\Users\me and the like.
const exampleHomes = new Set(["a", "me", "owner", "runner", "user"]);

// Lowercased letter and digit runs; ё and е count as one letter, so a quote
// does not slip through on spelling.
export function words(text) {
  return (
    text
      .toLowerCase()
      .replaceAll("ё", "е")
      .match(/[\p{L}\p{N}]+/gu) ?? []
  );
}

// Names joined by - . _ @ : / such as build-tools, an address or a UUID,
// IPv4 addresses, and plain words, lowercased.
export function terms(text) {
  const lower = text.toLowerCase().replaceAll("ё", "е");
  return [
    ...(lower.match(/[\p{L}\p{N}]+(?:[-._@:/][\p{L}\p{N}]+)+/gu) ?? []),
    // An IPv4 address inside a longer name, such as one with a port.
    ...(lower.match(/(?<![\d.])(?:\d{1,3}\.){3}\d{1,3}(?![\d.])/g) ?? []),
    ...(lower.match(/[\p{L}\p{N}]+/gu) ?? []),
  ];
}

export function hash(set, item) {
  return createHash("sha256")
    .update(`${domain}\0${set}\0${item}`)
    .digest()
    .subarray(0, hashBytes);
}

export function shingles(list, size) {
  const out = [];
  for (let i = 0; i + size <= list.length; i++)
    out.push(list.slice(i, i + size).join(" "));
  return out;
}

// Hex runs of 7 to 40 digits with no hex digit on either side, lowercased,
// as the publish script reads them; longer runs (checksums) are not ids.
export function hexRuns(text) {
  return (text.match(/[0-9A-Fa-f]{7,}/g) ?? [])
    .filter((run) => run.length <= 40)
    .map((run) => run.toLowerCase());
}

// Text between «», “” or "" on one line.
export function quoted(text) {
  return [...text.matchAll(/«([^«»\n]+)»|“([^“”\n]+)”|"([^"\n]+)"/g)].map(
    (match) => match[1] ?? match[2] ?? match[3],
  );
}

function sortedSet(base64) {
  const buffer = Buffer.from(base64 ?? "", "base64");
  if (buffer.length % hashBytes) throw new Error("fingerprint set is cut");
  return buffer;
}

function has(buffer, key) {
  let low = 0;
  let high = buffer.length / hashBytes - 1;
  while (low <= high) {
    const middle = (low + high) >> 1;
    // The middle record against the key: below it, the key lies to the right.
    const order = buffer.compare(
      key,
      0,
      hashBytes,
      middle * hashBytes,
      (middle + 1) * hashBytes,
    );
    if (order === 0) return true;
    if (order < 0) low = middle + 1;
    else high = middle - 1;
  }
  return false;
}

// The private rules: the fingerprint sets and the team's own patterns.
export function loadFingerprints(file) {
  const data = JSON.parse(readFileSync(file, "utf8"));
  if (
    data.version !== 1 ||
    data.hashBytes !== hashBytes ||
    data.proseWords !== proseWords ||
    data.quoteWords !== quoteWords
  )
    throw new Error(`${file}: unknown fingerprint format`);
  const sets = {};
  for (const name of ["ids7", "terms", "quotes", "quote3", "quote5", "prose"])
    sets[name] = sortedSet(data.sets?.[name]);
  sets.patterns = (data.patterns ?? []).map(({ source, flags, rule }) => [
    new RegExp(source, flags),
    rule,
  ]);
  return sets;
}

// Reserved example domains, GitHub noreply addresses and GitHub's own sender.
const reserved =
  /@(?:(?:[a-z0-9-]+\.)*example\.(?:com|org|net|invalid)|users\.noreply\.github\.com)$|^noreply@github\.com$/i;

// Commit identities: a GitHub noreply address, or GitHub's own for commits
// made on github.com.
const githubNoreply =
  /^(?:(?:\d+\+)?[A-Za-z0-9](?:[A-Za-z0-9-]*[A-Za-z0-9])?@users\.noreply\.github\.com|noreply@github\.com)$/;

const publicPatterns = [
  [
    /\b(?:owner|PM|lead)\b[^\n.;|]{0,40}\b20\d{2}-\d{2}-\d{2}\b/i,
    "a dated record of the owner, PM or lead",
  ],
  [
    /\b20\d{2}-\d{2}-\d{2}\b[^\n.;|]{0,12}\((?:owner|PM|lead)\b/i,
    "a dated record of the owner, PM or lead",
  ],
];

// Words that tell who said a quote, as the team's notes put it.
const saidBy =
  /\b(?:said|wrote|asked|answered|replied|put it|verbatim)\b|\b(?:owner|PM|lead)(?:'s)?(?: \([^)]*\))?:\s*[«“]|сказал|написал|ответил|попросил|велел|дословно/i;

function privateRange([a, b, c, d]) {
  if ([a, b, c, d].some((part) => part > 255)) return false;
  return (
    a === 10 ||
    (a === 172 && b >= 16 && b <= 31) ||
    (a === 192 && b === 168) ||
    (a === 169 && b === 254) ||
    (a === 100 && b >= 64 && b <= 127)
  );
}

// Private addresses on a line: dotted, or four numbers in brackets such as
// [192, 168, 1, 20] or new(10, 0, 0, 5).
function privateAddresses(line) {
  const found = [
    ...line.matchAll(
      /(?<![\d.])(\d{1,3})\.(\d{1,3})\.(\d{1,3})\.(\d{1,3})(?!\.?\d)/g,
    ),
    ...line.matchAll(
      /[[(]\s*(\d{1,3}),\s*(\d{1,3}),\s*(\d{1,3}),\s*(\d{1,3})\s*[\])]/g,
    ),
  ];
  return found.filter((match) => {
    const parts = match.slice(1, 5).map(Number);
    return privateRange(parts) && !exampleAddresses.has(parts.join("."));
  });
}

// Lowercase hex runs of 7 to 40 with a digit and a letter, standing alone.
const commitLike =
  /(?<![0-9A-Za-z_#-])(?=[0-9a-f]*[a-f])(?=[0-9a-f]*\d)[0-9a-f]{7,40}(?![0-9A-Za-z_-])/g;

// Commit ids on a line that are not public commits. An id inside a link, or
// the short form of a full id in a link on the same line, names a commit of
// the linked repository.
function commitIds(line, known) {
  const links = [...line.matchAll(/https?:\/\/[^\s<>()[\]"'`]+/g)];
  const linked = links.flatMap((link) => link[0].match(/[0-9a-f]{40}/g) ?? []);
  return [...line.matchAll(commitLike)].filter((match) => {
    const id = match[0];
    if (
      links.some(
        (link) =>
          match.index >= link.index &&
          match.index < link.index + link[0].length,
      ) ||
      linked.some((full) => full.startsWith(id))
    )
      return false;
    for (const commit of known) if (commit.startsWith(id)) return false;
    return true;
  });
}

function trackedFiles(root) {
  return execFileSync(
    "git",
    ["ls-files", "-z", "--cached", "--others", "--exclude-standard"],
    { cwd: root, encoding: "utf8" },
  )
    .split("\0")
    .filter(Boolean);
}

function walk(root, directory = root, out = []) {
  for (const entry of readdirSync(directory, { withFileTypes: true })) {
    const path = join(directory, entry.name);
    if (entry.isDirectory()) {
      if (entry.name !== ".git") walk(root, path, out);
    } else if (entry.isFile())
      out.push(relative(root, path).split(sep).join("/"));
  }
  return out;
}

// Text files of the tree; a file with a NUL byte is binary and skipped, as
// the publish script scans binaries on its own.
export function treeTexts(root, listed) {
  const texts = [];
  for (const file of listed ?? trackedFiles(root)) {
    let contents;
    try {
      if (!statSync(join(root, file)).isFile()) continue;
      contents = readFileSync(join(root, file));
    } catch (error) {
      if (error.code === "ENOENT") continue; // an unstaged deletion
      throw error;
    }
    if (contents.includes(0)) continue;
    texts.push([file, contents.toString("utf8")]);
  }
  return texts;
}

function lineOf(text, index) {
  return text.slice(0, index).split("\n").length;
}

function excerpt(text) {
  const flat = text.replace(/\s+/g, " ").trim();
  return flat.length > 80 ? `${flat.slice(0, 77)}...` : flat;
}

// texts: [name, text] pairs; a name is a file path or "commit <id> message".
// sets: the private rules, or null. known: the public commits, or null where
// they cannot be known (a shallow clone), which skips the commit id rule.
export function checkTree(texts, sets, known) {
  const findings = [];
  const report = (where, line, rule, text) =>
    findings.push({ where, line, rule, text });
  for (const [file, text] of texts) {
    const prose = /\.md$/i.test(file) || file.startsWith("commit ");
    text.split("\n").forEach((line, index) => {
      const at = index + 1;
      for (const [pattern, rule] of [
        ...publicPatterns,
        ...(sets?.patterns ?? []),
      ]) {
        const match = line.match(pattern);
        if (match) report(file, at, rule, match[0]);
      }
      for (const address of line.match(
        /[A-Za-z0-9._%+-]+@[A-Za-z0-9.-]+\.[A-Za-z]{2,}/g,
      ) ?? [])
        if (!reserved.test(address))
          report(file, at, "an e-mail address", address);
      for (const match of privateAddresses(line))
        report(file, at, "an address in a private range", match[0]);
      for (const match of line.matchAll(
        /(?:\/home\/|\/Users\/|[A-Za-z]:\\{1,2}Users\\{1,2})([A-Za-z0-9_.-]+)/g,
      ))
        if (!exampleHomes.has(match[1]))
          report(file, at, "a home directory", match[0]);
      if (prose && known)
        for (const match of commitIds(line, known))
          report(file, at, "a commit id outside the public history", match[0]);
      if (saidBy.test(line))
        for (const match of line.matchAll(/«([^«»\n]+)»|“([^“”\n]+)”/g))
          if (/\p{Script=Cyrillic}/u.test(match[0]))
            report(file, at, "a quoted person", match[0]);
      if (!sets) return;
      // An abbreviated id is 7 digits, so a run is private when its first 7
      // are the start of a private object id.
      for (const run of hexRuns(line))
        if (has(sets.ids7, hash("ids7", run.slice(0, 7))))
          report(file, at, "a commit id of the private history", run);
      for (const term of new Set(terms(line)))
        if (has(sets.terms, hash("terms", term)))
          report(file, at, "a private term", term);
      // An address written as numbers, such as [192, 168, 1, 20] in a test.
      for (const match of line.matchAll(
        /(?<![\d.])(\d{1,3})(?:\.|,\s*)(\d{1,3})(?:\.|,\s*)(\d{1,3})(?:\.|,\s*)(\d{1,3})(?![\d.])/g,
      )) {
        const address = match.slice(1, 5).join(".");
        if (match[0] !== address && has(sets.terms, hash("terms", address)))
          report(file, at, "a private address", match[0]);
      }
      for (const quote of quoted(line)) {
        const list = words(quote);
        if (list.length < 2) continue;
        if (has(sets.quotes, hash("quotes", list.join(" "))))
          report(file, at, "an owner quote", quote);
        else if (
          list.length >= 3 &&
          shingles(list, 3).every((item) =>
            has(sets.quote3, hash("quote3", item)),
          )
        )
          report(file, at, "part of an owner quote", quote);
      }
    });
    if (!sets) continue;
    for (const run of hexRuns(file))
      if (has(sets.ids7, hash("ids7", run.slice(0, 7))))
        report(file, 0, "a commit id of the private history in the path", run);
    // Word runs across lines: a quote or a paragraph may wrap.
    const positions = [];
    const list = [];
    for (const match of text
      .toLowerCase()
      .replaceAll("ё", "е")
      .matchAll(/[\p{L}\p{N}]+/gu)) {
      list.push(match[0]);
      positions.push(match.index);
    }
    let lastProse = -1;
    let lastQuote = -1;
    for (let i = 0; i < list.length; i++) {
      if (
        i + quoteWords <= list.length &&
        i > lastQuote &&
        has(
          sets.quote5,
          hash("quote5", list.slice(i, i + quoteWords).join(" ")),
        )
      ) {
        lastQuote = i + quoteWords;
        report(
          file,
          lineOf(text, positions[i]),
          "words of the owner",
          list.slice(i, i + quoteWords).join(" "),
        );
      }
      if (
        i + proseWords <= list.length &&
        i > lastProse &&
        has(sets.prose, hash("prose", list.slice(i, i + proseWords).join(" ")))
      ) {
        lastProse = i + proseWords;
        report(
          file,
          lineOf(text, positions[i]),
          "prose of the private skills or design notes",
          list.slice(i, i + proseWords).join(" "),
        );
      }
    }
  }
  return findings;
}

function gitIn(root) {
  const git = (...args) =>
    execFileSync("git", args, {
      cwd: root,
      encoding: "utf8",
      maxBuffer: 1 << 30,
      stdio: ["ignore", "pipe", "pipe"],
    });
  const ok = (...args) => {
    try {
      git(...args);
      return true;
    } catch {
      return false;
    }
  };
  const read = (...args) => {
    try {
      return git(...args).trim();
    } catch {
      return "";
    }
  };
  return { git, ok, read };
}

// The commits reachable from <rev> whose whole history is public: a root
// among the public roots, or a commit whose parents all are. Null in a
// shallow clone, whose cut history cannot tell.
export function publicCommits(root, rev = "HEAD", roots = publicRoots) {
  const { git, read } = gitIn(root);
  if (read("rev-parse", "--is-shallow-repository") !== "false") return null;
  const known = new Set();
  for (const line of git(
    "rev-list",
    "--parents",
    "--topo-order",
    "--reverse",
    rev,
  ).split("\n")) {
    const [id, ...parents] = line.split(" ").filter(Boolean);
    if (!id) continue;
    if (
      parents.length
        ? parents.every((parent) => known.has(parent))
        : roots.includes(id)
    )
      known.add(id);
  }
  return known;
}

// The identities and messages of the commits <revs> select.
function checkCommits(git, revs, sets, known) {
  const findings = [];
  const messages = [];
  const log = git("log", "--format=%H%x1f%ae%x1f%ce%x1f%B%x1e", ...revs, "--");
  for (const record of log.split("\x1e")) {
    const [id, authorEmail, committerEmail, message] = record
      .replace(/^\n/, "")
      .split("\x1f");
    if (!id) continue;
    for (const [role, address] of [
      ["author", authorEmail],
      ["committer", committerEmail],
    ])
      if (!githubNoreply.test(address ?? ""))
        findings.push({
          where: `commit ${id.slice(0, 12)}`,
          line: 0,
          rule: `the ${role} e-mail is not a GitHub noreply address`,
        });
    messages.push([`commit ${id.slice(0, 12)} message`, message ?? ""]);
  }
  findings.push(...checkTree(messages, sets, known));
  return findings;
}

// Commits reachable from HEAD: where the history starts, who wrote each
// commit, and what its message says.
export function checkHistory(sets, root = process.cwd(), roots = publicRoots) {
  const { git, read } = gitIn(root);
  if (read("rev-parse", "--is-shallow-repository") !== "false")
    throw new Error("--history needs the full history");
  const findings = [];
  for (const id of git("rev-list", "--max-parents=0", "HEAD").split("\n"))
    if (id && !roots.includes(id))
      findings.push({
        where: `commit ${id.slice(0, 12)}`,
        line: 0,
        rule: "history from outside the public repository",
      });
  findings.push(
    ...checkCommits(git, ["HEAD"], sets, publicCommits(root, "HEAD", roots)),
  );
  return findings;
}

// The pre-push check. input is the hook's stdin, one
// "<local ref> <local sha> <remote ref> <remote sha>" per line.
export function checkPush(sets, root, remote, url, input, roots = publicRoots) {
  if (!publicRepository.test(url ?? "")) return [];
  const { git, ok, read } = gitIn(root);
  const findings = [];
  const refuse = (where, rule) => findings.push({ where, line: 0, rule });
  // A push to a URL rather than a remote name: the remote with that URL.
  let name = remote;
  if (remote === url)
    name =
      read("config", "--get-regexp", "^remote\\..*\\.url$")
        .split("\n")
        .map((line) => line.split(" "))
        .find(([, value]) => publicRepository.test(value ?? ""))?.[0]
        ?.replace(/^remote\.|\.url$/g, "") ?? "";
  const publicMain =
    name &&
    read(
      "rev-parse",
      "--verify",
      "--quiet",
      `refs/remotes/${name}/main^{commit}`,
    );
  if (!publicMain) {
    refuse("push", "the public main is not fetched here; fetch it first");
    return findings;
  }
  const privateRef = read("config", "--get", "ade.privateMain");
  let privateMain = "";
  if (privateRef) {
    privateMain = read(
      "rev-parse",
      "--verify",
      "--quiet",
      `${privateRef}^{commit}`,
    );
    if (!privateMain) {
      refuse("push", "ade.privateMain names a ref that is not here");
      return findings;
    }
  }
  const scoped = (where, list) =>
    list.map((finding) => ({
      ...finding,
      where: `${where}: ${finding.where}`,
    }));
  for (const update of input.split("\n")) {
    const [, local, remoteRef, remoteSha] = update.trim().split(/\s+/);
    if (!local || /^0+$/.test(local)) continue;
    const where = remoteRef ?? "push";
    const starts = git("rev-list", "--max-parents=0", local).split("\n");
    if (starts.some((id) => id && !roots.includes(id))) {
      refuse(where, "history from outside the public repository");
      continue;
    }
    if (
      privateMain &&
      read("merge-base", "--all", local, privateMain)
        .split("\n")
        .some(
          (base) =>
            base && !ok("merge-base", "--is-ancestor", base, publicMain),
        )
    ) {
      refuse(where, "reaches private commits the public main does not have");
      continue;
    }
    const known = publicCommits(root, local, roots) ?? new Set();
    const revs = [local, `^${publicMain}`];
    if (
      remoteSha &&
      !/^0+$/.test(remoteSha) &&
      ok("cat-file", "-e", `${remoteSha}^{commit}`)
    )
      revs.push(`^${remoteSha}`);
    findings.push(...scoped(where, checkCommits(git, revs, sets, known)));
    // Every file each new commit adds or changes, against its first parent:
    // Git publishes each commit, so text added in one and removed in a later
    // one still leaves this machine. A blob is read once, but every path that
    // carries it is checked: a rename publishes the same bytes under a new
    // name. A binary file's bytes are not text; its path still is.
    const blobs = new Map();
    for (const line of git(
      "rev-list",
      "--reverse",
      "--parents",
      ...revs,
      "--",
    ).split("\n")) {
      const [id, parent] = line.split(" ");
      if (!id) continue;
      const texts = [];
      const changes = git(
        "diff-tree",
        "-r",
        "-z",
        "--no-renames",
        "--diff-filter=d",
        ...(parent ? [parent, id] : ["--root", "--no-commit-id", id]),
      ).split("\0");
      for (let index = 0; index + 1 < changes.length; index += 2) {
        const [, mode, , blob] = changes[index].split(" ");
        const file = changes[index + 1];
        if (mode === "160000") continue;
        if (!blobs.has(blob)) {
          const contents = execFileSync("git", ["cat-file", "blob", blob], {
            cwd: root,
            maxBuffer: 1 << 30,
          });
          blobs.set(
            blob,
            contents.includes(0) ? "" : contents.toString("utf8"),
          );
        }
        texts.push([file, blobs.get(blob)]);
      }
      findings.push(
        ...scoped(
          `${where}: commit ${id.slice(0, 12)}`,
          checkTree(texts, sets, known),
        ),
      );
    }
  }
  return findings;
}

export function format(finding, show) {
  const place = finding.line
    ? `${finding.where}:${finding.line}`
    : finding.where;
  const text = show && finding.text ? `: ${excerpt(finding.text)}` : "";
  return `${place}: ${finding.rule}${text}`;
}

function main() {
  const args = process.argv.slice(2);
  const option = (name) => {
    const at = args.indexOf(name);
    if (at < 0) return undefined;
    const value = args[at + 1];
    if (!value) throw new Error(`${name} needs a value`);
    return value;
  };
  const tree = option("--tree");
  const root = tree ?? process.cwd();
  const show = args.includes("--show-matches");
  const { read } = gitIn(root);
  const file =
    option("--fingerprints") ??
    (read("config", "--get", "ade.privateFingerprints") || undefined);
  const sets = file ? loadFingerprints(file) : null;
  let findings;
  if (args.includes("--push")) {
    const at = args.indexOf("--push");
    findings = checkPush(
      sets,
      root,
      args[at + 1],
      args[at + 2],
      readFileSync(0, "utf8"),
    );
  } else if (args.includes("--history")) findings = checkHistory(sets, root);
  else
    findings = checkTree(
      treeTexts(root, tree ? walk(root) : undefined),
      sets,
      !tree && read("rev-parse", "--git-dir") ? publicCommits(root) : null,
    );
  for (const finding of findings) console.error(format(finding, show));
  if (findings.length) {
    const hidden = show
      ? ""
      : "; the found text is left out, --show-matches prints it in a terminal of the team";
    console.error(
      `check-public: ${findings.length} finding(s)${sets ? " with the private rules" : ""}; remove the private content (see the header of scripts/check-public.mjs)${hidden}`,
    );
    process.exitCode = 1;
  }
}

if (process.argv[1] === fileURLToPath(import.meta.url)) main();
