import assert from "node:assert/strict";
import { execFileSync, spawnSync } from "node:child_process";
import {
  chmodSync,
  copyFileSync,
  mkdirSync,
  mkdtempSync,
  readFileSync,
  rmSync,
  writeFileSync,
} from "node:fs";
import { tmpdir } from "node:os";
import { dirname, join } from "node:path";
import { test } from "node:test";
import { fileURLToPath } from "node:url";
import {
  checkHistory,
  checkPush,
  checkTree,
  hash,
  loadFingerprints,
  proseWords,
  treeTexts,
  words,
} from "./check-public.mjs";

// Synthetic private material only. The public rules must pass ordinary text
// and fail on each kind of planted content without any private file; the
// private rules come from fingerprints the real generator makes outside the
// tree. Strings the real check would flag in this file are assembled at run
// time.
const check = fileURLToPath(new URL("./check-public.mjs", import.meta.url));
const generator = fileURLToPath(
  new URL("./public-fingerprints.mjs", import.meta.url),
);
const hook = fileURLToPath(new URL("../.githooks/pre-push", import.meta.url));
const guard = fileURLToPath(new URL("./merge-guard.mjs", import.meta.url));
const scripts = fileURLToPath(new URL(".", import.meta.url));

const quote = "синий кит молча считает облака";
const paragraph = Array.from(
  { length: 60 },
  (_, i) => `fixture${i % 7} word${i} keeps marching`,
).join(" ");
const skill = ["fixture", "only", "skill"].join("-");
const octets = ["10", "20", "30", "40"];
const address = octets.join(".");
const teamWord = ["blue", "harbour"].join("-");
const noreply = "1+fixture@users.noreply.github.com";
const publicUrl = "https://github.com/ade-hq/ade.git";
const zero = "0".repeat(40);

function gitAs(cwd, email, ...args) {
  return execFileSync(
    "git",
    ["-c", "user.name=ADE Fixture", "-c", `user.email=${email}`, ...args],
    { cwd, encoding: "utf8" },
  ).trim();
}

function git(cwd, ...args) {
  return gitAs(cwd, "fixture@example.invalid", ...args);
}

function repository(path) {
  mkdirSync(path, { recursive: true });
  git(path, "init", "--quiet", "--object-format=sha1");
  return path;
}

function commitFile(cwd, email, file, text, message) {
  writeFileSync(join(cwd, file), `${text}\n`);
  git(cwd, "add", file);
  gitAs(cwd, email, "commit", "--quiet", "-m", message);
  return git(cwd, "rev-parse", "HEAD");
}

test("check-public on synthetic public and private material", async (t) => {
  const directory = mkdtempSync(join(tmpdir(), "ade-check-public-"));
  t.after(() => rmSync(directory, { recursive: true, force: true }));

  // The private history and corpora, outside the public tree.
  const privateRepo = repository(join(directory, "private"));
  const privateId = commitFile(
    privateRepo,
    "fixture@example.invalid",
    "notes.md",
    "private notes",
    "private work",
  );
  const corpus = join(directory, "corpus");
  mkdirSync(join(corpus, "skills", skill), { recursive: true });
  writeFileSync(join(corpus, "words.md"), `The owner said «${quote}».\n`);
  writeFileSync(join(corpus, "skills", skill, "notes.md"), `${paragraph}\n`);
  writeFileSync(join(corpus, "hosts.txt"), `router ${address}\n`);
  writeFileSync(
    join(corpus, "patterns.json"),
    JSON.stringify([
      { source: `\\b${teamWord}\\b`, flags: "i", rule: "a team word" },
    ]),
  );

  // The public tree: ordinary text and the scripts under test.
  const publicRepo = repository(join(directory, "public"));
  mkdirSync(join(publicRepo, "scripts"));
  for (const name of ["check-public.mjs", "public-fingerprints.mjs"])
    copyFileSync(join(scripts, name), join(publicRepo, "scripts", name));
  writeFileSync(join(publicRepo, "README.md"), "A public readme.\n");
  git(publicRepo, "add", ".");
  gitAs(publicRepo, noreply, "commit", "--quiet", "-m", "public start");
  const publicRoot = git(publicRepo, "rev-parse", "HEAD");
  const roots = [publicRoot];

  const rules = join(directory, "private-rules.json");
  writeFileSync(
    rules,
    execFileSync(
      process.execPath,
      [
        generator,
        "--private-git",
        privateRepo,
        "--quotes",
        join(corpus, "words.md"),
        "--prose",
        join(corpus, "skills"),
        "--names",
        join(corpus, "skills"),
        "--terms-from",
        join(corpus, "hosts.txt"),
        "--patterns",
        join(corpus, "patterns.json"),
      ],
      { cwd: publicRepo, encoding: "utf8" },
    ),
  );
  const sets = loadFingerprints(rules);

  const run = (...args) =>
    spawnSync(process.execPath, [check, ...args], {
      cwd: publicRepo,
      encoding: "utf8",
    });
  const plant = (file, text, body) => {
    const path = join(publicRepo, file);
    writeFileSync(path, `${text}\n`);
    try {
      return body();
    } finally {
      rmSync(path);
    }
  };

  await t.test(
    "the clean tree passes, with and without the private rules",
    () => {
      for (const result of [run(), run("--fingerprints", rules)])
        assert.equal(result.status, 0, result.stderr);
    },
  );

  const publicCases = [
    [
      "an address in a private range, with a port",
      `Open http://${address}:8740/ there.`,
      "an address in a private range",
    ],
    [
      "an address in a private range, as numbers",
      `Ipv4Addr::from([${octets.join(", ")}])`,
      "an address in a private range",
    ],
    [
      "a personal e-mail address",
      `Write to someone@${"mail"}.test.`,
      "an e-mail address",
    ],
    [
      "a home directory",
      `See ${["/home", "dx", "notes"].join("/")}.`,
      "a home directory",
    ],
    [
      "a quoted person",
      "As the owner put it: «" + quote + "».",
      "a quoted person",
    ],
    [
      "a dated owner record",
      `(owner ${["2026", "01", "02"].join("-")}) said so.`,
      "a dated record of the owner, PM or lead",
    ],
    [
      "a commit id outside the public history",
      `Fixed in ${privateId}.`,
      "a commit id outside the public history",
    ],
  ];
  for (const [name, text, rule] of publicCases)
    await t.test(`public rule: ${name}`, () =>
      plant("PLANTED.md", text, () => {
        const result = run();
        assert.equal(result.status, 1, result.stderr);
        assert.match(result.stderr, new RegExp(`PLANTED\\.md:1: ${rule}\\n`));
      }),
    );

  await t.test("public rules pass ordinary text", () => {
    const ordinary = [
      "The LAN test uses 192.168.1.20 and [192, 168, 1, 20].",
      "The tab is called «Задачи», and the demo says «нет данных».",
      "Pinned at https://github.com/example/tool/commit/" +
        "0123456789abcdef0123456789abcdef01234567" +
        " and [`0123456`](https://example.com/a/b/tree/" +
        "0123456789abcdef0123456789abcdef01234567).",
      `The first public commit is ${publicRoot}.`,
      "Write to someone@example.com or 1+a@users.noreply.github.com.",
      "Paths such as /home/user/project and C:\\Users\\me are examples.",
    ].join("\n");
    const findings = checkTree(
      [
        ["ORDINARY.md", ordinary],
        // A commit id in data is a value, not prose.
        ["data.ts", `const id = "${privateId}";`],
      ],
      null,
      new Set([publicRoot]),
    );
    assert.deepEqual(findings, []);
  });

  await t.test("findings leave the found text out unless asked", () =>
    plant("PLANTED.md", "As the owner put it: «" + quote + "».", () => {
      const quiet = run();
      assert.equal(quiet.status, 1);
      assert.doesNotMatch(quiet.stderr, new RegExp(quote));
      assert.match(quiet.stderr, /--show-matches prints it/);
      const shown = run("--show-matches");
      assert.equal(shown.status, 1);
      assert.match(shown.stderr, new RegExp(quote));
    }),
  );

  const privateCases = [
    [
      "a private commit id in data",
      "data.ts",
      `const build = "${privateId.slice(0, 7)}";`,
      "a commit id of the private history",
    ],
    [
      "an owner quote without a speaker",
      "data.ts",
      `const text = "${quote}";`,
      "an owner quote",
    ],
    [
      "words of the owner without quotes",
      "notes.md",
      `Then ${quote} once.`,
      "words of the owner",
    ],
    [
      "copied private prose",
      "notes.md",
      paragraph.split(" ").slice(3, 50).join(" "),
      "prose of the private skills or design notes",
    ],
    [
      "a private skill name",
      "notes.md",
      `Load ${skill} first.`,
      "a private term",
    ],
    ["a team pattern", "notes.md", `Ask ${teamWord} first.`, "a team word"],
  ];
  for (const [name, file, text, rule] of privateCases)
    await t.test(`private rule: ${name}`, () =>
      plant(file, text, () => {
        const result = run("--fingerprints", rules);
        assert.equal(result.status, 1, result.stderr);
        assert.match(
          result.stderr,
          new RegExp(`${file.replace(".", "\\.")}:1: ${rule}\\n`),
        );
        assert.match(result.stderr, /with the private rules/);
        // The public rules alone do not know this material.
        if (file === "data.ts") assert.equal(run().status, 0);
      }),
    );

  await t.test(
    "the Git setting ade.privateFingerprints adds the private rules",
    () =>
      plant("notes.md", `Load ${skill} first.`, () => {
        assert.equal(run().status, 0);
        git(publicRepo, "config", "ade.privateFingerprints", rules);
        try {
          const result = run();
          assert.equal(result.status, 1, result.stderr);
          assert.match(result.stderr, /notes\.md:1: a private term\n/);
        } finally {
          git(publicRepo, "config", "--unset", "ade.privateFingerprints");
        }
      }),
  );

  // One commit on the public start per case, for the history and push checks.
  git(publicRepo, "update-ref", "refs/remotes/origin/main", publicRoot);
  const onPublicStart = (email, file, text, message) => {
    git(publicRepo, "checkout", "--quiet", "--detach", publicRoot);
    return commitFile(publicRepo, email, file, text, message);
  };
  const good = onPublicStart(noreply, "good.md", "Fine.", "A fix");
  const personal = onPublicStart(
    `someone@${"mail"}.test`,
    "personal.md",
    "Also fine.",
    `Follow-up to ${privateId}`,
  );
  const leaky = onPublicStart(
    noreply,
    "hosts.md",
    `router at ${address}`,
    "Add the router",
  );
  // Added in one commit and removed in the next: the tip is clean, the first
  // commit is not.
  const addedThenRemoved = onPublicStart(
    noreply,
    "router.md",
    `router at ${address}`,
    "Note the router",
  );
  git(publicRepo, "rm", "--quiet", "router.md");
  gitAs(publicRepo, noreply, "commit", "--quiet", "-m", "Drop the note");
  const removedAgain = git(publicRepo, "rev-parse", "HEAD");
  // A clean file, then renamed to carry a private commit id: the bytes were
  // read under the first name, the new name is published all the same.
  onPublicStart(noreply, "run-note.md", "A clean run note.", "Add a run note");
  const renamedName = `run-${privateId.slice(0, 12)}.md`;
  git(publicRepo, "mv", "run-note.md", renamedName);
  gitAs(publicRepo, noreply, "commit", "--quiet", "-m", "Name the run");
  const renamed = git(publicRepo, "rev-parse", "HEAD");
  // A commit of the private main that has only the public start under it.
  const sidePrivate = onPublicStart(
    noreply,
    "side.md",
    "A private side note.",
    "Private side note",
  );
  git(publicRepo, "branch", "--quiet", "private-main", sidePrivate);
  git(publicRepo, "fetch", "--quiet", privateRepo, "HEAD");
  const short = (id) => id.slice(0, 12);

  await t.test("history: its start, e-mail addresses and messages", () => {
    git(publicRepo, "checkout", "--quiet", "--detach", personal);
    try {
      const lines = checkHistory(sets, publicRepo, roots).map(
        (finding) => `${finding.where}: ${finding.rule}`,
      );
      assert.deepEqual(lines, [
        `commit ${short(personal)}: the author e-mail is not a GitHub noreply address`,
        `commit ${short(personal)}: the committer e-mail is not a GitHub noreply address`,
        `commit ${short(personal)} message: a commit id outside the public history`,
        `commit ${short(personal)} message: a commit id of the private history`,
      ]);
      const real = run("--history");
      assert.equal(real.status, 1);
      assert.match(real.stderr, /history from outside the public repository/);
    } finally {
      git(publicRepo, "checkout", "--quiet", "--detach", publicRoot);
    }
  });

  const push = (sha, url = publicUrl) =>
    checkPush(
      sets,
      publicRepo,
      "origin",
      url,
      `refs/heads/x ${sha} refs/heads/x ${zero}\n`,
      roots,
    ).map((finding) => `${finding.where}: ${finding.rule}`);

  await t.test("push: a public branch with clean commits passes", () => {
    assert.deepEqual(push(good), []);
  });
  await t.test("push: the private history is refused", () => {
    assert.deepEqual(push(privateId), [
      "refs/heads/x: history from outside the public repository",
    ]);
  });
  await t.test("push: a private commit on the public start is refused", () => {
    assert.deepEqual(push(sidePrivate), []);
    git(publicRepo, "config", "ade.privateMain", "refs/heads/private-main");
    try {
      assert.deepEqual(push(sidePrivate), [
        "refs/heads/x: reaches private commits the public main does not have",
      ]);
      assert.deepEqual(push(good), []);
    } finally {
      git(publicRepo, "config", "--unset", "ade.privateMain");
    }
  });
  await t.test("push: new commits and the files they change", () => {
    assert.deepEqual(push(personal), [
      `refs/heads/x: commit ${short(personal)}: the author e-mail is not a GitHub noreply address`,
      `refs/heads/x: commit ${short(personal)}: the committer e-mail is not a GitHub noreply address`,
      `refs/heads/x: commit ${short(personal)} message: a commit id outside the public history`,
      `refs/heads/x: commit ${short(personal)} message: a commit id of the private history`,
    ]);
    assert.deepEqual(push(leaky), [
      `refs/heads/x: commit ${short(leaky)}: hosts.md: an address in a private range`,
      `refs/heads/x: commit ${short(leaky)}: hosts.md: a private term`,
    ]);
  });
  await t.test(
    "push: a clean file renamed to a private commit id is refused",
    () => {
      assert.deepEqual(push(renamed), [
        `refs/heads/x: commit ${short(renamed)}: ${renamedName}: a commit id of the private history in the path`,
      ]);
    },
  );
  await t.test(
    "push: a private line added and removed again is refused",
    () => {
      assert.deepEqual(push(removedAgain), [
        `refs/heads/x: commit ${short(addedThenRemoved)}: router.md: an address in a private range`,
        `refs/heads/x: commit ${short(addedThenRemoved)}: router.md: a private term`,
      ]);
    },
  );
  await t.test(
    "push: elsewhere passes, an unfetched public main does not",
    () => {
      assert.deepEqual(
        push(privateId, "https://github.com/someone/else.git"),
        [],
      );
      git(publicRepo, "update-ref", "-d", "refs/remotes/origin/main");
      try {
        assert.deepEqual(push(good), [
          "push: the public main is not fetched here; fetch it first",
        ]);
      } finally {
        git(publicRepo, "update-ref", "refs/remotes/origin/main", publicRoot);
      }
    },
  );

  const upstreamPath =
    "third-party/notices/speech-runtime/onnxruntime-third-party.txt";
  const upstream = readFileSync(join(scripts, "..", upstreamPath));
  const upstreamRules = {
    ...sets,
    prose: hash(
      "prose",
      words(upstream.toString("utf8")).slice(0, proseWords).join(" "),
    ),
  };
  const expectUpstreamRules = (path, bytes, fingerprints, expected) => {
    const file = join(publicRepo, path);
    git(publicRepo, "checkout", "--quiet", "--detach", publicRoot);
    try {
      mkdirSync(dirname(file), { recursive: true });
      writeFileSync(file, bytes);
      const tree = checkTree(
        treeTexts(publicRepo, [path], true),
        fingerprints,
        new Set([publicRoot]),
      );
      git(publicRepo, "add", path);
      gitAs(
        publicRepo,
        noreply,
        "commit",
        "--quiet",
        "-m",
        "Add upstream fixture",
      );
      const sha = git(publicRepo, "rev-parse", "HEAD");
      const history = checkHistory(fingerprints, publicRepo, roots);
      const outgoing = checkPush(
        fingerprints,
        publicRepo,
        "origin",
        publicUrl,
        `refs/heads/x ${sha} refs/heads/x ${zero}\n`,
        roots,
      );
      for (const [mode, findings] of [
        ["tree", tree],
        ["history", history],
        ["push", outgoing],
      ]) {
        assert.deepEqual(
          new Set(findings.map(({ rule }) => rule)),
          new Set(expected),
          mode,
        );
      }
    } finally {
      git(publicRepo, "checkout", "--quiet", "--detach", publicRoot);
    }
  };
  const flaggedUpstreamRules = [
    "an e-mail address",
    "prose of the private skills or design notes",
  ];

  await t.test("exact upstream notice passes at its pinned path", () =>
    expectUpstreamRules(upstreamPath, upstream, upstreamRules, []),
  );

  await t.test("the upstream notice with one byte changed is refused", () =>
    expectUpstreamRules(
      upstreamPath,
      Buffer.concat([upstream, Buffer.of(0)]),
      upstreamRules,
      flaggedUpstreamRules,
    ),
  );

  await t.test("the same upstream bytes under another path are refused", () =>
    expectUpstreamRules(
      join(dirname(upstreamPath), "unregistered.txt").replaceAll("\\", "/"),
      upstream,
      upstreamRules,
      flaggedUpstreamRules,
    ),
  );

  await t.test("a private term inside the exact upstream file is refused", () =>
    expectUpstreamRules(
      upstreamPath,
      upstream,
      { ...upstreamRules, terms: hash("terms", "microsoft") },
      ["a private term"],
    ),
  );

  await t.test(
    "the pre-push hook as installed in a clone's hooks folder",
    () => {
      const hooks = join(directory, "hooks");
      mkdirSync(hooks);
      copyFileSync(hook, join(hooks, "pre-push"));
      chmodSync(join(hooks, "pre-push"), 0o755);
      copyFileSync(check, join(hooks, "check-public.mjs"));
      copyFileSync(guard, join(hooks, "merge-guard.mjs"));
      const runHook = (url, line) =>
        spawnSync(join(hooks, "pre-push"), ["origin", url], {
          cwd: publicRepo,
          encoding: "utf8",
          input: `${line}\n`,
          env: { ...process.env, ADE_REVIEWED_SHA: "" },
        });
      // Its own public start is not the real one, so the real check refuses.
      const refused = runHook(
        publicUrl,
        `refs/heads/x ${good} refs/heads/x ${zero}`,
      );
      assert.equal(refused.status, 1, refused.stderr);
      assert.match(
        refused.stderr,
        /history from outside the public repository/,
      );
      const elsewhere = runHook(
        "https://github.com/someone/else.git",
        `refs/heads/x ${good} refs/heads/x ${zero}`,
      );
      assert.equal(elsewhere.status, 0, elsewhere.stderr);
      const main = runHook(
        "https://github.com/someone/else.git",
        `refs/heads/main ${good} refs/heads/main ${zero}`,
      );
      assert.equal(main.status, 1);
      assert.match(main.stderr, /ADE_REVIEWED_SHA required/);
    },
  );

  await t.test(
    "the private rules file keeps quotes as fingerprints only",
    () => {
      assert.ok(!readFileSync(rules, "utf8").includes(quote));
    },
  );
});
