#!/usr/bin/env node
// Chooses the browser spec files that a branch's quick run starts: those under
// ui/e2e that are new or changed against the merge base with main. Writes the
// matrix of quick.yml's `browser` job to GITHUB_OUTPUT and what was chosen, and
// what was not, to the run's summary.
import { execFileSync } from "node:child_process";
import { appendFileSync, readFileSync } from "node:fs";
import { pathToFileURL } from "node:url";
import { nightTag } from "./browser-shards.mjs";

const engines = { webkit: "WebKit", chromium: "Chromium" };
export const mostJobs = 3;

// The split goes by the number of cases, which a new file has too, unlike a time
// from an earlier run. A job lasts as long as its busiest worker. Playwright
// keeps a file on one worker, unless the file sets mode "parallel": then each of
// its cases goes to a free worker. The seconds are those of the dearest large
// file on the slowest runner of a full run; the limit is that of the job's test
// step. With a parallel file all workers are busy, so such a job is counted to
// end a minute earlier.
const workers = 4;
const secondsPerCase = { webkit: 6, chromium: 2.7 };
const stepSeconds = 9 * 60;
const parallelSeconds = 8 * 60;

/** Sorts the changed paths of ui/e2e into specs to run and other files. */
export function chooseFiles(changes) {
  const specs = [];
  const helpers = [];
  for (const { status, path } of changes) {
    if (!path.startsWith("ui/e2e/")) continue;
    if (!path.endsWith(".spec.ts")) helpers.push(path);
    else if (status !== "D") specs.push(path);
  }
  return { specs: specs.sort(), helpers: helpers.sort() };
}

/** Whether the spec sets mode "parallel" for the whole file, outside any group. */
export function isParallel(source) {
  return /^test\.describe\.configure\(\{[^}]*\bmode:\s*"parallel"/m.test(
    source,
  );
}

/**
 * The cases of a job by worker: each free worker takes the next file, or the
 * next case of a parallel file.
 */
function spread(files) {
  const busy = Array.from({ length: workers }, () => ({ cases: 0, files: 0 }));
  for (const { cases, parallel } of files.toSorted((a, b) =>
    a.path < b.path ? -1 : 1,
  )) {
    for (let taken = 0; taken < cases;) {
      const free = busy.reduce((a, b) => (b.cases < a.cases ? b : a));
      const next = parallel ? 1 : cases;
      free.cases += next;
      free.files += 1;
      taken += next;
    }
  }
  return busy;
}

/** Whether the count lets these files share one job. */
function fits(files, engine) {
  const busy = spread(files);
  if (files.some(({ parallel }) => parallel)) {
    // Under the shorter time, not equal to it.
    const limit = Math.ceil(parallelSeconds / secondsPerCase[engine]) - 1;
    return busy.every(({ cases }) => cases <= limit);
  }
  const limit = Math.floor(stepSeconds / secondsPerCase[engine]);
  return busy.every(({ cases, files }) => files < 2 || cases <= limit);
}

/**
 * Splits files over as few jobs as fit the limit. In a job without a parallel
 * file, only a worker with a single file may pass it: such a file is still
 * tried, and nothing waits behind it. `left` holds what does not fit into the
 * last allowed job.
 */
export function splitFiles(files, engine) {
  const order = files.toSorted(
    (a, b) => b.cases - a.cases || (a.path < b.path ? -1 : 1),
  );
  for (let count = 1; ; count++) {
    const jobs = Array.from({ length: count }, () => []);
    const left = [];
    for (const file of order) {
      const [best] = jobs
        .filter((job) => fits([...job, file], engine))
        .map((job) => ({
          job,
          length: Math.max(...spread([...job, file]).map(({ cases }) => cases)),
        }))
        .sort((a, b) => a.length - b.length || a.job.length - b.job.length);
      if (best) best.job.push(file);
      else left.push(file);
    }
    if (!left.length || count === mostJobs)
      return { jobs: jobs.filter((job) => job.length), left };
  }
}

/**
 * The matrix rows of the `browser` job, and what each engine leaves out.
 * `counted` has the files of each engine that have a case there.
 */
export function planJobs(counted) {
  const rows = [];
  const left = {};
  for (const [engine, title] of Object.entries(engines)) {
    const split = splitFiles(counted[engine], engine);
    for (const [index, job] of split.jobs.entries()) {
      const several = split.jobs.length > 1;
      rows.push({
        engine,
        name: several
          ? `${title}, part ${index + 1} of ${split.jobs.length}`
          : title,
        part: several ? `-${index + 1}` : "",
        files: job
          .map(({ path }) => path)
          .sort()
          .join(" "),
      });
    }
    left[engine] = split.left.map(({ path }) => path).sort();
  }
  return { rows, left };
}

/**
 * The specs that have cases in each engine, with the number of those cases, from
 * the report of `playwright test --list`. A tag leaves a case out of one engine,
 * or out of WebKit until the night run; a file without a case in any engine is
 * broken.
 */
export function countCases(report, specs) {
  // The report writes a tag without its @.
  const waits = (tags = [], engine) =>
    engine === "webkit" && tags.some((tag) => `@${tag}` === nightTag);
  const count = (suite, engine) =>
    (suite.specs ?? []).filter(
      ({ tests, tags }) =>
        !waits(tags, engine) &&
        tests.some(({ projectName }) => projectName === engine),
    ).length +
    (suite.suites ?? []).reduce((sum, inner) => sum + count(inner, engine), 0);
  const counted = Object.fromEntries(
    Object.keys(engines).map((engine) => [
      engine,
      specs
        .map((path) => ({
          path,
          cases: report.suites
            .filter(({ file }) => `ui/e2e/${file}` === path)
            .reduce((sum, suite) => sum + count(suite, engine), 0),
        }))
        .filter(({ cases }) => cases),
    ]),
  );
  for (const spec of specs)
    if (
      !Object.values(counted).some((files) =>
        files.some(({ path }) => path === spec),
      )
    )
      throw new Error(`Playwright lists no case in ${spec}`);
  return counted;
}

export function summary({ counted, helpers, rows, left }) {
  const list = (paths) => paths.map((path) => `- \`${path}\``);
  const lines = ["### Changed browser files", ""];
  if (rows.length) {
    lines.push("| Job | Files | Cases |", "| --- | --- | --- |");
    for (const row of rows) {
      const paths = row.files.split(" ");
      const cases = counted[row.engine]
        .filter(({ path }) => paths.includes(path))
        .reduce((sum, file) => sum + file.cases, 0);
      lines.push(
        `| ${row.name} | ${paths.map((path) => `\`${path}\``).join("<br>")} | ${cases} |`,
      );
    }
  } else lines.push("No spec file under `ui/e2e` is new or changed.");
  for (const [engine, paths] of Object.entries(left))
    if (paths.length)
      lines.push(
        "",
        `**Not run in ${engines[engine]}**: these do not fit into ${mostJobs} jobs, and only the full run starts them.`,
        "",
        ...list(paths),
      );
  if (helpers.length)
    lines.push(
      "",
      "**Changed helpers**: the spec files that use them were not looked for and not run; the full run shows them.",
      "",
      ...list(helpers),
    );
  return `${lines.join("\n")}\n`;
}

function changesAgainstMain() {
  const git = (...args) => execFileSync("git", args, { encoding: "utf8" });
  const base = git("merge-base", "origin/main", "HEAD").trim();
  const fields = git(
    "diff",
    "--name-status",
    "--no-renames",
    "-z",
    base,
    "HEAD",
    "--",
    "ui/e2e",
  ).split("\0");
  const changes = [];
  for (let index = 0; index + 1 < fields.length; index += 2)
    changes.push({ status: fields[index], path: fields[index + 1] });
  return changes;
}

// Lists the cases through the suite's own entry; a list starts no browser.
function listCases(specs) {
  return JSON.parse(
    execFileSync(
      "bun",
      ["run", "--silent", "e2e:browser", "--list", "--reporter=json", ...specs],
      {
        encoding: "utf8",
        maxBuffer: 64 * 1024 * 1024,
        stdio: ["ignore", "pipe", "inherit"],
      },
    ),
  );
}

if (
  process.argv[1] &&
  import.meta.url === pathToFileURL(process.argv[1]).href
) {
  const { specs, helpers } = chooseFiles(changesAgainstMain());
  const counted = countCases(
    specs.length ? listCases(specs) : { suites: [] },
    specs,
  );
  // Playwright's list does not tell the mode, so it is read from the file.
  for (const file of Object.values(counted).flat())
    file.parallel = isParallel(readFileSync(file.path, "utf8"));
  const { rows, left } = planJobs(counted);
  const text = summary({ counted, helpers, rows, left });
  console.log(text);
  for (const [engine, paths] of Object.entries(left))
    if (paths.length)
      console.log(
        `::warning::Not run in ${engines[engine]}: ${paths.join(", ")}`,
      );
  if (process.env.GITHUB_STEP_SUMMARY)
    appendFileSync(process.env.GITHUB_STEP_SUMMARY, text);
  if (process.env.GITHUB_OUTPUT)
    appendFileSync(
      process.env.GITHUB_OUTPUT,
      `browser=${rows.length > 0}\nbrowser-jobs=${JSON.stringify(rows)}\n`,
    );
}
