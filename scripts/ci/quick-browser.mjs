#!/usr/bin/env node
// Chooses the browser spec files that a branch's quick run starts: those under
// ui/e2e that are new or changed against the merge base with main. Writes the
// matrix of quick.yml's `browser` job to GITHUB_OUTPUT and what was chosen, and
// what was not, to the run's summary.
import { execFileSync } from "node:child_process";
import {
  appendFileSync,
  mkdirSync,
  readFileSync,
  writeFileSync,
} from "node:fs";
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
const parallelLimit = (engine) =>
  Math.ceil(parallelSeconds / secondsPerCase[engine]) - 1;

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
    const limit = parallelLimit(engine);
    return busy.every(({ cases }) => cases <= limit);
  }
  const limit = Math.floor(stepSeconds / secondsPerCase[engine]);
  return busy.every(({ cases, files }) => files < 2 || cases <= limit);
}

function partsOf(file, engine) {
  if (
    engine !== "webkit" ||
    !file.parallel ||
    file.cases <= workers * parallelLimit(engine)
  )
    return [file];
  const half = Math.ceil(file.cases / 2);
  return [
    { ...file, cases: half, offset: 0, total: file.cases },
    { ...file, cases: file.cases - half, offset: half, total: file.cases },
  ];
}

/**
 * Splits files over as few jobs as fit the limit. In a job without a parallel
 * file, only a worker with a single file may pass it: such a file is still
 * tried, and nothing waits behind it. Both slices of a parallel file must fit
 * or the whole file is reported in `left`.
 */
export function splitFiles(files, engine) {
  const order = files.toSorted(
    (a, b) => b.cases - a.cases || (a.path < b.path ? -1 : 1),
  );
  for (let count = 1; ; count++) {
    const jobs = Array.from({ length: count }, () => []);
    const left = [];
    for (const file of order) {
      const placed = [];
      const parts = partsOf(file, engine);
      for (const part of parts) {
        const [best] = jobs
          .filter(
            (job) => !placed.includes(job) && fits([...job, part], engine),
          )
          .map((job) => ({
            job,
            length: Math.max(
              ...spread([...job, part]).map(({ cases }) => cases),
            ),
          }))
          .sort((a, b) => a.length - b.length || a.job.length - b.job.length);
        if (!best) break;
        best.job.push(part);
        placed.push(best.job);
      }
      if (placed.length !== parts.length) {
        for (const job of placed) job.pop();
        left.push(file);
      }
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
      const slices = job
        .filter(({ offset }) => offset !== undefined)
        .map(({ path, cases, offset, total }) => ({
          path,
          cases,
          offset,
          total,
        }));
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
        ...(slices.length ? { slices } : {}),
      });
    }
    left[engine] = split.left.map(({ path }) => path).sort();
  }
  return { rows, left };
}

function casesIn(report, path, engine) {
  const visit = (suite, parents) => [
    ...(suite.specs ?? [])
      .filter(
        ({ tests, tags = [] }) =>
          tests.some(({ projectName }) => projectName === engine) &&
          (engine !== "webkit" || !tags.includes(nightTag.slice(1))),
      )
      .map(({ title, id }) => ({ titles: [...parents, title], id })),
    ...(suite.suites ?? []).flatMap((inner) =>
      visit(inner, inner.title ? [...parents, inner.title] : parents),
    ),
  ];
  return report.suites
    .filter(({ file }) => `ui/e2e/${file}` === path)
    .flatMap((suite) => visit(suite, []));
}

/**
 * The specs that have cases in each engine, with the number of those cases, from
 * the report of `playwright test --list`. A tag leaves a case out of one engine,
 * or out of WebKit until the night run; a file without a case in any engine is
 * broken.
 */
export function countCases(report, specs) {
  const counted = Object.fromEntries(
    Object.keys(engines).map((engine) => [
      engine,
      specs
        .map((path) => ({
          path,
          cases: casesIn(report, path, engine).length,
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
      throw new Error(
        `Playwright lists no case in ${spec} (0 in either engine)`,
      );
  return counted;
}

export function browserOmissions(counted, left) {
  return Object.entries(left).flatMap(([engine, paths]) =>
    paths.map((path) => {
      const { cases } = counted[engine].find((file) => file.path === path);
      return `- **Not run in ${engines[engine]}**: \`${path}\` has ${cases} cases omitted (0 scheduled). The file did not fit in ${mostJobs} quick jobs.`;
    }),
  );
}

export function summary({ counted, helpers, rows, left }) {
  const list = (paths) => paths.map((path) => `- \`${path}\``);
  const lines = ["### Changed browser files", ""];
  const omitted = browserOmissions(counted, left);
  if (rows.length) {
    lines.push("| Job | Files | Cases |", "| --- | --- | --- |");
    for (const row of rows) {
      let cases = 0;
      const names = row.files.split(" ").map((path) => {
        const slice = row.slices?.find((part) => part.path === path);
        cases +=
          slice?.cases ??
          counted[row.engine].find((file) => file.path === path).cases;
        return slice
          ? `\`${path}\` (cases ${slice.offset + 1} to ${slice.offset + slice.cases} of ${slice.total})`
          : `\`${path}\``;
      });
      lines.push(`| ${row.name} | ${names.join("<br>")} | ${cases} |`);
    }
  } else if (omitted.length)
    lines.push("No changed spec fits the quick job budget.");
  else lines.push("No spec file under `ui/e2e` is new or changed.");
  if (omitted.length) lines.push("", ...omitted);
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
function listCases(specs, options = []) {
  return JSON.parse(
    execFileSync(
      "bun",
      [
        "run",
        "--silent",
        "e2e:browser",
        "--list",
        "--reporter=json",
        ...options,
        ...specs,
      ],
      {
        encoding: "utf8",
        maxBuffer: 64 * 1024 * 1024,
        stdio: ["ignore", "pipe", "inherit"],
      },
    ),
  );
}

/** Playwright's test-list format uses paths relative to its test root. */
export function sliceSelection(report, engine, files, slices) {
  const lines = [];
  const ids = [];
  for (const path of files) {
    const all = casesIn(report, path, engine);
    const part = slices.find((slice) => slice.path === path);
    const prefix = `[${engine}] › ${path.slice("ui/e2e/".length)}`;
    const selected = part
      ? all.slice(part.offset, part.offset + part.cases)
      : all;
    if (
      !selected.length ||
      (part && (all.length !== part.total || selected.length !== part.cases))
    )
      throw new Error(`The planned case count changed for ${path}`);
    if (part) {
      for (const { titles } of selected) {
        if (
          titles.some(
            (title) =>
              !title || title !== title.trim() || /[›\r\n]/.test(title),
          )
        )
          throw new Error(
            `Cannot put a title from ${path} in a Playwright test list`,
          );
        lines.push([prefix, ...titles].join(" › "));
      }
    } else lines.push(prefix);
    ids.push(...selected.map(({ id }) => id));
  }
  return { list: `${lines.join("\n")}\n`, ids };
}

function prepareSelection(target) {
  const engine = process.env.PLAYWRIGHT_PROJECT;
  const files = process.env.FILES.split(" ");
  const slices = JSON.parse(process.env.BROWSER_SLICES);
  const options = [`--project=${engine}`];
  const expected = sliceSelection(
    listCases(files, options),
    engine,
    files,
    slices,
  );
  mkdirSync("artifacts", { recursive: true });
  writeFileSync(target, expected.list);
  const selected = listCases(files, [...options, `--test-list=${target}`]);
  const actual = files.flatMap((path) =>
    casesIn(selected, path, engine).map(({ id }) => id),
  );
  if (
    !expected.ids.every(Boolean) ||
    new Set(expected.ids).size !== expected.ids.length ||
    JSON.stringify(actual.sort()) !== JSON.stringify(expected.ids.sort())
  )
    throw new Error(
      "Playwright did not select the planned quick browser cases",
    );
  writeFileSync(
    "artifacts/quick-browser-selection.json",
    JSON.stringify({ engine, slices, selected: actual }),
  );
}

function plan() {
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
      `browser=${rows.length > 0}\nbrowser-jobs=${JSON.stringify(rows)}\nbrowser-omissions=${JSON.stringify(browserOmissions(counted, left))}\n`,
    );
}

if (
  process.argv[1] &&
  import.meta.url === pathToFileURL(process.argv[1]).href
) {
  if (process.argv[2] === "selection") prepareSelection(process.argv[3]);
  else plan();
}
