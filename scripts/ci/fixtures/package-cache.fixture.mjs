import assert from "node:assert/strict";
import test from "node:test";
import { spawnSync } from "node:child_process";
import { createHash } from "node:crypto";
import {
  chmodSync,
  existsSync,
  mkdirSync,
  mkdtempSync,
  readFileSync,
  readdirSync,
  rmSync,
  writeFileSync,
} from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { fileURLToPath } from "node:url";

// The Ubuntu packages from GitHub's cache in hosted-setup.sh, without network,
// root or apt. The stand-in for apt-get follows apt 2.8 in what matters here:
// it accepts a file in its archives by the size alone, and the install fails
// on a damaged one.
const setup = fileURLToPath(new URL("../hosted-setup.sh", import.meta.url));

const programs = {
  sudo: 'exec env "$@"',
  // Only the runner has apt's source files, which the script prints with grep.
  grep: "exit 0",
  "apt-config": `echo "archives='$APT_ROOT/archives/'"`,
  // A full disk: a part of the copy is there, and the program fails.
  cp: `if [[ $APT_FULL == cache && "\${!#}" == */ade-packages ]]; then
  echo part >"\${!#}/good_1_amd64.deb"
  echo "cp: error writing: No space left on device" >&2
  exit 1
fi
exec /usr/bin/cp "$@"`,
  install: `echo "$*" >>"$APT_ROOT/installed-with"
if [[ $APT_FULL == archives ]]; then
  echo part >"$APT_ROOT/archives/good_1_amd64.deb"
  exit 1
fi
args=()
while [[ $# -gt 0 ]]; do
  case $1 in -o | -g) shift 2 ;; *) args+=("$1") && shift ;; esac
done
exec /usr/bin/install "\${args[@]}"`,
  "apt-get": `[[ " $* " != *" update "* ]] || exit 0
while read -r name size hash; do
  file="$APT_ROOT/archives/$name"
  if [[ " $* " == *" --no-download "* ]]; then
    [[ $(sha256sum <"$file") == "$hash "* ]] || exit 100
    echo "$name" >>"$APT_ROOT/installed"
  elif [[ ! -f $file || $(stat -c %s "$file") != "$size" ]]; then
    if [[ " $* " == *" --print-uris "* ]]; then
      echo "'mirror+file:/etc/apt/apt-mirrors.txt/pool/$name' $name $size SHA256:$hash"
    else
      cp "$APT_ROOT/mirror/$name" "$file"
      echo "$name" >>"$APT_ROOT/downloaded"
    fi
  fi
done <"$APT_ROOT/index"`,
};

const packages = {
  "good_1_amd64.deb": "good package",
  "epoch_1%3a2.0_amd64.deb": "package with an epoch",
  "short_1_amd64.deb": "package that arrives truncated",
  "damaged_1_amd64.deb": "package that arrives damaged",
  "updated_2_amd64.deb": "package with a newer version",
};

function runner(t) {
  const temp = mkdtempSync(join(tmpdir(), "ade-package-cache-"));
  t.after(() => rmSync(temp, { recursive: true, force: true }));
  const apt = join(temp, "apt");
  const bin = join(temp, "programs");
  const cache = join(temp, "ade-packages");
  for (const folder of [
    bin,
    join(apt, "mirror"),
    join(apt, "archives/partial"),
  ])
    mkdirSync(folder, { recursive: true });
  for (const [name, body] of Object.entries(programs)) {
    writeFileSync(join(bin, name), `#!/usr/bin/env bash\n${body}\n`);
    chmodSync(join(bin, name), 0o755);
  }
  writeFileSync(join(apt, "archives/lock"), "");
  let index = "";
  for (const [name, content] of Object.entries(packages)) {
    writeFileSync(join(apt, "mirror", name), content);
    const hash = createHash("sha256").update(content).digest("hex");
    index += `${name} ${content.length} ${hash}\n`;
  }
  writeFileSync(join(apt, "index"), index);
  const output = join(temp, "output");
  let full = "";
  const run = (...steps) => {
    writeFileSync(output, "");
    const result = spawnSync("bash", [setup, ...steps], {
      encoding: "utf8",
      env: {
        ...process.env,
        PATH: `${bin}:${process.env.PATH}`,
        RUNNER_TEMP: temp,
        GITHUB_PATH: join(temp, "path"),
        GITHUB_OUTPUT: output,
        APT_ROOT: apt,
        APT_FULL: full,
      },
    });
    assert.equal(result.status, 0, result.stdout + result.stderr);
    return result.stdout;
  };
  const read = (name) =>
    existsSync(join(apt, name)) ? readFileSync(join(apt, name), "utf8") : "";
  return {
    cache,
    run,
    fill: (where) => (full = where),
    key(...steps) {
      run("package-key", ...steps);
      return Object.fromEntries(
        readFileSync(output, "utf8")
          .trim()
          .split("\n")
          .map((line) => line.split("=")),
      );
    },
    restore(files) {
      mkdirSync(cache);
      for (const [name, content] of Object.entries(files))
        writeFileSync(join(cache, name), content);
    },
    downloaded: () => read("downloaded").trim().split("\n").filter(Boolean),
    installed: () => read("installed").trim().split("\n").filter(Boolean),
    installedWith: () => read("installed-with"),
  };
}

const kept = [...Object.keys(packages), "entry"].sort();
const summary = (log) => log.match(/^Package cache: .*$/gm);

test("an entry belongs to one package list, whatever the order of its steps", (t) => {
  const { key } = runner(t);
  const unit = key("build", "keyring", "sandbox");
  assert.match(unit.list, /^apt-ubuntu-[\d.]+-[0-9a-f]{16}$/);
  assert.match(unit.week, /^\d{4}-W\d{2}$/);
  assert.deepEqual(key("sandbox", "build", "keyring"), unit);
  const lists = [
    unit.list,
    key("build").list,
    key("build", "cross").list,
    key("cross").list,
  ];
  // A fallback is a prefix of the key, so no list may begin with another.
  for (const list of lists)
    assert.deepEqual(
      lists.filter((other) => other.startsWith(list)),
      [list],
    );
});

test("a miss downloads every package and keeps them for the save", (t) => {
  const { cache, run, key, downloaded } = runner(t);
  const { list, week } = key("build");
  const [line, ...more] = summary(run("build"));
  assert.match(
    line,
    /^Package cache: miss, 0 of 5 packages fit \(0 of 0 MB\), restored in \d+ s, checked in \d+ s$/,
  );
  assert.deepEqual(more, []);
  assert.deepEqual(downloaded().sort(), Object.keys(packages).sort());
  assert.deepEqual(readdirSync(cache).sort(), kept);
  assert.equal(readFileSync(join(cache, "entry"), "utf8"), `${list}-${week}\n`);
});

test("a hit downloads nothing", (t) => {
  const { run, key, restore, downloaded, installedWith } = runner(t);
  const { list, week } = key("build");
  restore({ ...packages, entry: `${list}-${week}\n` });
  assert.match(
    summary(run("build")).join(),
    /^Package cache: hit, 5 of 5 packages fit /,
  );
  assert.deepEqual(downloaded(), []);
  assert.match(installedWith(), /^-o root -g root -m 0644 -t /);
});

test("apt downloads what does not fit in an older, damaged entry", (t) => {
  const { cache, run, key, restore, downloaded } = runner(t);
  const { list, week } = key("build");
  const { "updated_2_amd64.deb": updated, ...older } = packages;
  restore({
    ...older,
    "updated_1_amd64.deb": updated,
    "short_1_amd64.deb": packages["short_1_amd64.deb"].slice(0, 9),
    "damaged_1_amd64.deb": packages["damaged_1_amd64.deb"].replace("a", "x"),
    entry: `${list}-2020-W01\n`,
  });
  assert.match(
    summary(run("build")).join(),
    new RegExp(
      `^Package cache: older entry ${list}-2020-W01, 2 of 5 packages fit `,
    ),
  );
  assert.deepEqual(downloaded().sort(), [
    "damaged_1_amd64.deb",
    "short_1_amd64.deb",
    "updated_2_amd64.deb",
  ]);
  // The next entry holds the packages of this run and nothing older.
  assert.deepEqual(readdirSync(cache).sort(), kept);
  assert.equal(readFileSync(join(cache, "entry"), "utf8"), `${list}-${week}\n`);
});

test("a restore that broke off counts as a miss, and its whole files are used", (t) => {
  const { run, key, restore, downloaded } = runner(t);
  key("build");
  restore({ "good_1_amd64.deb": packages["good_1_amd64.deb"] });
  assert.match(
    summary(run("build")).join(),
    /^Package cache: miss, 1 of 5 packages fit /,
  );
  assert.equal(downloaded().length, 4);
});

test("a failed copy into the cache folder leaves no entry and still installs", (t) => {
  const { cache, run, key, restore, fill, installed } = runner(t);
  const { list } = key("build");
  restore({ ...packages, entry: `${list}-2020-W01\n` });
  fill("cache");
  const lines = summary(run("build"));
  assert.equal(lines.length, 2);
  assert.equal(
    lines[1],
    "Package cache: the entry is not saved: cp: error writing: No space left on device",
  );
  // The save step stores this folder, so neither a part nor the older entry stays.
  assert.equal(existsSync(cache), false);
  assert.deepEqual(installed().sort(), Object.keys(packages).sort());
});

test("a failed copy into apt's archives counts as a miss and still installs", (t) => {
  const { run, key, restore, fill, downloaded, installed } = runner(t);
  const { list, week } = key("build");
  restore({ ...packages, entry: `${list}-${week}\n` });
  fill("archives");
  assert.match(
    summary(run("build")).join(),
    /^Package cache: miss \(the restored packages could not be copied to apt\), 0 of 5 packages fit /,
  );
  assert.deepEqual(downloaded().sort(), Object.keys(packages).sort());
  assert.deepEqual(installed().sort(), Object.keys(packages).sort());
});

test("a job without the cache steps installs as before", (t) => {
  const { cache, run, downloaded } = runner(t);
  assert.equal(summary(run("build")), null);
  assert.equal(downloaded().length, 5);
  assert.equal(existsSync(cache), false);
});
