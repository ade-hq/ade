const quickWorkflow = ".github/workflows/quick.yml";
const requiredSteps = {
  "Plan and quick checks": ["Format, lint, types and the policy checks"],
  Check: [
    "Run the source checks, the web build and Clippy",
    "Check the built UI as a stand publication would",
  ],
  "Unit tests (core library)": [
    "Build web assets",
    "Run the core library's Rust tests",
  ],
  "Unit tests": [
    "Run Vitest",
    "Build web assets",
    "Run the other Rust workspace tests",
    "Prove the local-test guard",
  ],
  "Unit tests (core library control, rest)": [
    "Build web assets",
    "Run the core library's Rust tests of the rest of control",
  ],
  "Unit tests (core library control, open wait)": [
    "Build web assets",
    "Run the core library's Rust tests of the open wait modules",
  ],
  "Unit tests (core library control, account plan)": [
    "Build web assets",
    "Run the core library's Rust tests of the selected account plan modules",
  ],
  "Unit tests (core library standing)": [
    "Build web assets",
    "Run the core library's Rust tests of standing",
  ],
  "Unit tests (core library standing, stopped work)": [
    "Build web assets",
    "Run the core library's Rust tests of stopped work",
  ],
  "Unit tests (core library, loopback)": [
    "Build web assets",
    "Run the core library's Rust loopback tests",
  ],
  "Unit tests (core library tasks, loopback)": [
    "Build web assets",
    "Run the core library's Rust loopback tests of tasks",
  ],
  "Unit tests (core library open wait, loopback)": [
    "Build web assets",
    "Run the core library's Rust loopback tests of open wait",
  ],
  "Unit tests (core library account plan, loopback)": [
    "Build web assets",
    "Run the core library's Rust loopback tests of the selected account plan modules",
  ],
  "Unit tests (core library standing, loopback)": [
    "Build web assets",
    "Run the core library's Rust loopback tests of standing",
  ],
  "Unit tests (loopback and desktop)": [
    "Build web assets",
    "Run the other Rust loopback tests and the desktop tests",
  ],
  quick: ["Require the quick lane to pass"],
};

// The jobs of the `unit` matrix, under the names a run lists them by.
export const unitJobNames = Object.keys(requiredSteps).filter((name) =>
  name.startsWith("Unit tests"),
);

export function findReusableQuickRun(read, { repository, branch, sha }) {
  const base = `repos/${repository}/actions`;
  const query = `head_sha=${sha}&event=push&status=success&per_page=100`;
  const { workflow_runs: runs } = read(
    `${base}/workflows/quick.yml/runs?${query}`,
  );
  for (const run of runs) {
    if (
      !Number.isSafeInteger(run.id) ||
      run.id < 1 ||
      !Number.isSafeInteger(run.run_attempt) ||
      run.run_attempt < 1 ||
      run.head_sha !== sha ||
      run.head_branch !== branch ||
      run.head_repository?.full_name !== repository ||
      run.path !== quickWorkflow ||
      run.event !== "push" ||
      run.status !== "completed" ||
      run.conclusion !== "success"
    )
      continue;
    const { jobs, total_count: total } = read(
      `${base}/runs/${run.id}/attempts/${run.run_attempt}/jobs?per_page=100`,
    );
    if (jobs.length !== total) continue;
    if (
      Object.entries(requiredSteps).every(([name, expected]) => {
        const matches = jobs.filter((job) => job.name === name);
        if (matches.length !== 1) return false;
        const [job] = matches;
        return (
          job.run_id === run.id &&
          job.run_attempt === run.run_attempt &&
          job.head_sha === sha &&
          job.status === "completed" &&
          job.conclusion === "success" &&
          expected.every((step) =>
            job.steps?.some(
              (actual) =>
                actual.name === step && actual.conclusion === "success",
            ),
          )
        );
      })
    )
      return String(run.id);
  }
  return "";
}
