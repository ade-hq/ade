import assert from "node:assert/strict";
import test from "node:test";
import {
  browserOmissions,
  chooseFiles,
  countCases,
  isParallel,
  mostJobs,
  planJobs,
  sliceSelection,
  splitFiles,
  summary,
} from "../quick-browser.mjs";

const spec = (name, cases) => ({ path: `ui/e2e/${name}.spec.ts`, cases });
const paths = (files) => files.map(({ path }) => path).sort();
const parallel = (name, cases) => ({ ...spec(name, cases), parallel: true });
const both = (files) => ({ webkit: files, chromium: files });

test("new and changed specs run, a deleted one and other folders do not", () => {
  assert.deepEqual(
    chooseFiles([
      { status: "M", path: "ui/e2e/team.spec.ts" },
      { status: "A", path: "ui/e2e/new.spec.ts" },
      { status: "D", path: "ui/e2e/old.spec.ts" },
      { status: "M", path: "ui/e2e/support/labels.ts" },
      { status: "M", path: "ui/e2e-lan/lan.spec.ts" },
      { status: "M", path: "ui/src/main.tsx" },
    ]),
    {
      specs: ["ui/e2e/new.spec.ts", "ui/e2e/team.spec.ts"],
      helpers: ["ui/e2e/support/labels.ts"],
    },
  );
});

test("a helper alone starts no job and is named in the summary", () => {
  const { specs, helpers } = chooseFiles([
    { status: "M", path: "ui/e2e/support/labels.ts" },
  ]);
  const plan = planJobs(both(specs));
  assert.deepEqual(plan.rows, []);
  const text = summary({ counted: both([]), helpers, ...plan });
  assert.match(text, /No spec file/);
  assert.match(
    text,
    /not looked for and not run[\s\S]*ui\/e2e\/support\/labels\.ts/,
  );
});

// A spec of Playwright's list names the projects that run it.
const listed = (...projects) => ({
  tests: projects.map((projectName) => ({ projectName })),
});
const everywhere = listed("chromium", "webkit");

test("the cases are counted through nested groups", () => {
  const report = {
    suites: [
      {
        file: "team.spec.ts",
        specs: [everywhere],
        suites: [
          {
            specs: [everywhere, everywhere],
            suites: [{ specs: [everywhere] }],
          },
        ],
      },
    ],
  };
  assert.deepEqual(
    countCases(report, ["ui/e2e/team.spec.ts"]),
    both([spec("team", 4)]),
  );
  assert.throws(
    () => countCases(report, ["ui/e2e/lost.spec.ts"]),
    /lists no case in ui\/e2e\/lost/,
  );
});

test("each engine counts its own cases and leaves out a file without one", () => {
  const report = {
    suites: [
      {
        file: "looks.spec.ts",
        specs: [listed("webkit")],
        suites: [{ specs: [listed("webkit"), listed("webkit")] }],
      },
      {
        file: "mixed.spec.ts",
        specs: [everywhere, listed("webkit"), listed("chromium")],
        suites: [{ specs: [listed("chromium")] }],
      },
    ],
  };
  const counted = countCases(report, [
    "ui/e2e/looks.spec.ts",
    "ui/e2e/mixed.spec.ts",
  ]);
  assert.deepEqual(counted, {
    webkit: [spec("looks", 3), spec("mixed", 2)],
    chromium: [spec("mixed", 3)],
  });
  const plan = planJobs(counted);
  assert.deepEqual(
    plan.rows.map(({ engine, files }) => [engine, files]),
    [
      ["webkit", "ui/e2e/looks.spec.ts ui/e2e/mixed.spec.ts"],
      ["chromium", "ui/e2e/mixed.spec.ts"],
    ],
  );
  const text = summary({ counted, helpers: [], ...plan });
  assert.match(text, /\| WebKit \|.*\| 5 \|/);
  assert.match(text, /\| Chromium \|.*\| 3 \|/);
});

test("a case that WebKit leaves to the night run counts in Chromium alone", () => {
  const atNight = { ...everywhere, tags: ["nightly-webkit"] };
  const report = {
    suites: [
      { file: "mixed.spec.ts", specs: [{ ...everywhere, tags: [] }, atNight] },
      { file: "night.spec.ts", specs: [atNight] },
    ],
  };
  assert.deepEqual(
    countCases(report, ["ui/e2e/mixed.spec.ts", "ui/e2e/night.spec.ts"]),
    {
      webkit: [spec("mixed", 1)],
      chromium: [spec("mixed", 2), spec("night", 1)],
    },
  );
});

test("files of one engine start no job in the other", () => {
  const { rows } = planJobs({ webkit: [spec("looks", 3)], chromium: [] });
  assert.deepEqual(
    rows.map(({ engine }) => engine),
    ["webkit"],
  );
});

test("a file without a case in either engine stops the run", () => {
  const good = { file: "good.spec.ts", specs: [everywhere] };
  const specs = ["ui/e2e/good.spec.ts", "ui/e2e/spoiled.spec.ts"];
  for (const suites of [
    // Playwright leaves out a file whose cases carry the tags of both engines.
    [good],
    [good, { file: "spoiled.spec.ts", specs: [] }],
    [good, { file: "spoiled.spec.ts", specs: [], suites: [{ specs: [] }] }],
    [good, { file: "spoiled.spec.ts", specs: [listed()] }],
  ])
    assert.throws(
      () => countCases({ suites }, specs),
      /lists no case in ui\/e2e\/spoiled/,
    );
});

test("few files take one job in each engine", () => {
  const { rows, left } = planJobs(both([spec("b", 40), spec("a", 9)]));
  assert.deepEqual(rows, [
    {
      engine: "webkit",
      name: "WebKit",
      part: "",
      files: "ui/e2e/a.spec.ts ui/e2e/b.spec.ts",
    },
    {
      engine: "chromium",
      name: "Chromium",
      part: "",
      files: "ui/e2e/a.spec.ts ui/e2e/b.spec.ts",
    },
  ]);
  assert.deepEqual(left, { webkit: [], chromium: [] });
});

test("more cases take more jobs, and every file runs once", () => {
  const files = Array.from({ length: 8 }, (_, i) => spec(`f${i}`, 60));
  const { rows, left } = planJobs(both(files));
  assert.deepEqual(
    rows.map(({ name, part }) => [name, part]),
    [
      ["WebKit, part 1 of 2", "-1"],
      ["WebKit, part 2 of 2", "-2"],
      ["Chromium", ""],
    ],
  );
  assert.deepEqual(left.webkit, []);
  assert.deepEqual(
    rows
      .filter(({ engine }) => engine === "webkit")
      .flatMap((row) => row.files.split(" "))
      .sort(),
    paths(files),
  );
});

test("a file over the limit runs, and small files fill the other workers", () => {
  const files = [spec("large", 150), spec("small", 10)];
  assert.deepEqual(splitFiles(files, "webkit"), { jobs: [files], left: [] });
});

test("no worker passes the limit with a second file", () => {
  // One of the five files has to wait for a worker, and 60 more cases are too many.
  const files = [
    spec("large", 129),
    ...Array.from({ length: 4 }, (_, i) => spec(`f${i}`, 60)),
  ];
  const { jobs, left } = splitFiles(files, "webkit");
  assert.deepEqual(
    jobs.map((job) => job.length),
    [1, 4],
  );
  assert.deepEqual(left, []);
});

test("a file goes to a job with a free worker before it is left out", () => {
  // Eight files at the limit fill two jobs; the last file fits beside the large one.
  const large = spec("a", 150);
  const full = Array.from({ length: 8 }, (_, i) => spec(`b${i}`, 90));
  const { jobs, left } = splitFiles([large, ...full, spec("c", 45)], "webkit");
  assert.equal(jobs.length, mostJobs);
  assert.deepEqual(left, []);
});

test("what does not fit into the last job is named", () => {
  const files = Array.from({ length: 13 }, (_, i) => spec(`f${i + 10}`, 80));
  const plan = planJobs(both(files));
  const webkit = plan.rows.filter(({ engine }) => engine === "webkit");
  assert.equal(webkit.length, mostJobs);
  assert.deepEqual(plan.left.webkit, ["ui/e2e/f22.spec.ts"]);
  assert.deepEqual(plan.left.chromium, []);
  const text = summary({ counted: both(files), helpers: [], ...plan });
  assert.match(text, /Not run in WebKit[\s\S]*ui\/e2e\/f22\.spec\.ts/);
  assert.doesNotMatch(text, /Not run in Chromium/);
});

test("the parallel mode of a whole file is read from its source", () => {
  assert.equal(
    isParallel('import x;\n\ntest.describe.configure({ mode: "parallel" });\n'),
    true,
  );
  assert.equal(
    isParallel(
      'test.describe.configure({\n  timeout: 60_000,\n  mode: "parallel",\n});\n',
    ),
    true,
  );
  for (const source of [
    'test.describe("group", () => {\n  test.describe.configure({ mode: "parallel" });\n});\n',
    '// test.describe.configure({ mode: "parallel" });\n',
    'test.describe.configure({ timeout: 60_000 });\nconst a = { mode: "parallel" };\n',
    'test.describe.configure({ mode: "serial" });\n',
  ])
    assert.equal(isParallel(source), false, source);
});

test("a long parallel file leaves other files only the time that remains", () => {
  const long = parallel("long", 200);
  const others = Array.from({ length: 3 }, (_, i) => spec(`f${i}`, 60));
  const { jobs, left } = splitFiles([long, ...others], "webkit");
  assert.deepEqual(jobs.map(paths), [paths([long]), paths(others)]);
  assert.deepEqual(left, []);
});

test("a long serial file still has a worker to itself", () => {
  const files = [
    spec("serial", 150),
    ...Array.from({ length: 3 }, (_, i) => spec(`f${i}`, 80)),
  ];
  assert.deepEqual(splitFiles(files, "webkit"), { jobs: [files], left: [] });
});

test("a long parallel file and a long serial file take two jobs", () => {
  const long = parallel("long", 200);
  const serial = spec("serial", 150);
  const small = spec("small", 10);
  const { jobs, left } = splitFiles([long, serial, small], "webkit");
  assert.deepEqual(jobs.map(paths), [paths([long, small]), paths([serial])]);
  assert.deepEqual(left, []);
});

test("a parallel WebKit file over the job budget runs in two disjoint slices", () => {
  // Four workers take 79 cases each in WebKit.
  assert.deepEqual(planJobs(both([parallel("long", 316)])).left.webkit, []);
  const file = parallel("long", 317);
  const files = [file];
  const plan = planJobs(both(files));
  assert.deepEqual(plan.left, { webkit: [], chromium: [] });
  const webkit = plan.rows.filter(({ engine }) => engine === "webkit");
  assert.deepEqual(
    webkit.map(({ slices }) => slices),
    [
      [{ path: file.path, offset: 0, cases: 159, total: 317 }],
      [{ path: file.path, offset: 159, cases: 158, total: 317 }],
    ],
  );
  assert.equal(
    plan.rows.find(({ engine }) => engine === "chromium").slices,
    undefined,
  );
  const cases = Array.from({ length: 317 }, (_, index) => ({
    ...everywhere,
    id: `case-${index}`,
    title: `opens at width ${index}`,
  }));
  const report = {
    suites: [
      {
        file: "long.spec.ts",
        suites: [
          {
            title: "nested group",
            specs: [
              {
                ...everywhere,
                id: "night",
                title: "night",
                tags: ["nightly-webkit"],
              },
              ...cases,
            ],
          },
        ],
      },
    ],
  };
  const selected = webkit.map(({ engine, slices }) =>
    sliceSelection(report, engine, [file.path], slices),
  );
  assert.deepEqual(
    selected.flatMap(({ ids }) => ids),
    cases.map(({ id }) => id),
  );
  assert.match(
    selected[0].list,
    /\[webkit\] › long\.spec\.ts › nested group › opens at width 0/,
  );
  assert.match(
    selected[1].list,
    /\[webkit\] › long\.spec\.ts › nested group › opens at width 159/,
  );
  assert.throws(
    () =>
      sliceSelection(
        report,
        "webkit",
        [file.path],
        [{ ...webkit[0].slices[0], total: 318 }],
      ),
    /planned case count changed/,
  );
  const text = summary({ counted: both(files), helpers: [], ...plan });
  assert.match(text, /cases 1 to 159 of 317\) \| 159 \|/);
  assert.match(text, /cases 160 to 317 of 317\) \| 158 \|/);
  assert.match(text, /\| Chromium \| `ui\/e2e\/long\.spec\.ts` \| 317 \|/);
});

test("a WebKit job selects a slice through anonymous groups and a whole file", () => {
  const long = parallel("long", 317);
  const small = spec("small", 2);
  const counted = both([long, small]);
  const plan = planJobs(counted);
  const mixed = plan.rows.find(
    ({ engine, files, slices }) =>
      engine === "webkit" && slices?.length === 1 && files.includes(small.path),
  );
  assert.ok(mixed);
  const [slice] = mixed.slices;
  const ordinary = Array.from({ length: long.cases }, (_, index) => ({
    ...everywhere,
    title: `long case ${index}`,
    id: `long-${index}`,
  }));
  const report = {
    suites: [
      {
        file: "long.spec.ts",
        suites: [
          {
            title: "outer",
            suites: [
              {
                title: "",
                suites: [{ title: "inner", specs: ordinary }],
              },
            ],
          },
        ],
      },
      {
        file: "small.spec.ts",
        specs: [
          { ...everywhere, title: "one", id: "small-1" },
          { ...everywhere, title: "two", id: "small-2" },
          {
            ...everywhere,
            title: "night",
            id: "small-night",
            tags: ["nightly-webkit"],
          },
        ],
      },
    ],
  };
  const end = slice.offset + slice.cases;
  const expected = ordinary.slice(slice.offset, end);
  const selected = sliceSelection(
    report,
    mixed.engine,
    mixed.files.split(" "),
    mixed.slices,
  );
  assert.deepEqual(selected.ids, [
    ...expected.map(({ id }) => id),
    "small-1",
    "small-2",
  ]);
  assert.deepEqual(selected.list.trimEnd().split("\n"), [
    ...expected.map(
      ({ title }) => `[webkit] › long.spec.ts › outer › inner › ${title}`,
    ),
    "[webkit] › small.spec.ts",
  ]);
  const text = summary({ counted, helpers: [], ...plan });
  assert.ok(
    text.includes(
      `| ${mixed.name} | \`${long.path}\` (cases ${slice.offset + 1} to ${end} of ${long.cases})<br>\`${small.path}\` | ${slice.cases + small.cases} |`,
    ),
  );
});

test("a file is reported in full when both WebKit slices cannot fit", () => {
  for (const [files, omitted, count] of [
    [[parallel("too-big", 633)], "too-big", 633],
    [[parallel("a", 401), parallel("b", 401)], "b", 401],
  ]) {
    const counted = both(files);
    const plan = planJobs(counted);
    const path = `ui/e2e/${omitted}.spec.ts`;
    assert.deepEqual(plan.left.webkit, [path]);
    assert.ok(
      plan.rows.every(
        ({ engine, files }) =>
          engine !== "webkit" || !files.split(" ").includes(path),
      ),
    );
    const [omission] = browserOmissions(counted, plan.left);
    assert.ok(
      omission.includes(`${path}\` has ${count} cases omitted (0 scheduled)`),
    );
    assert.ok(summary({ counted, helpers: [], ...plan }).includes(omission));
  }
});

test("a WebKit-only file that cannot run is named even when no job starts", () => {
  const counted = { webkit: [parallel("too-big", 633)], chromium: [] };
  const plan = planJobs(counted);
  assert.deepEqual(plan.rows, []);
  const text = summary({ counted, helpers: [], ...plan });
  assert.match(text, /No changed spec fits the quick job budget/);
  assert.match(
    text,
    /Not run in WebKit.*too-big\.spec\.ts.*633 cases omitted \(0 scheduled\)/,
  );
});
