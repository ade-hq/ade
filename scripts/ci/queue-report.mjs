import { execFileSync } from "node:child_process";
import { pathToFileURL } from "node:url";
import { parseArgs } from "node:util";

function get(path) {
  return JSON.parse(
    execFileSync(
      "gh",
      ["api", "--method", "GET", "repos/ade-hq/ade/actions/" + path],
      { encoding: "utf8", maxBuffer: 32 * 1024 * 1024 },
    ),
  );
}

function* pages(path, key) {
  for (let page = 1; ; page++) {
    const response = get(`${path}&per_page=100&page=${page}`);
    if (key === "workflow_runs" && response.total_count >= 1000)
      throw new Error("Run search may be truncated. Use a smaller window.");
    yield* response[key];
    if (response[key].length < 100) return;
  }
}

function seconds(from, to) {
  const value = (Date.parse(to) - Date.parse(from)) / 1000;
  return value >= 0 ? value : null;
}

function mean(values) {
  return values.length
    ? (values.reduce((a, b) => a + b, 0) / values.length).toFixed(1)
    : "—";
}

export function report(records) {
  const groups = new Map();
  const totals = [];
  const waits = [];
  let count = 0;
  let runtimes = 0;
  for (const { run, jobs } of records) {
    let first = null;
    for (const job of jobs) {
      if (job.conclusion === "skipped") continue;
      const executed = job.runner_id && job.started_at;
      if (executed) {
        const delay = seconds(run.created_at, job.started_at);
        if (delay !== null && (first === null || delay < first)) first = delay;
      }
      // Partial reruns carry unchanged jobs into the new attempt.
      if (job.run_attempt !== run.run_attempt) continue;
      count++;
      const name = job.name.replaceAll("|", "\\|").replaceAll(/[\r\n]/g, " ");
      if (!groups.has(name))
        groups.set(name, { count: 0, queue: [], runtime: [], done: 0, bad: 0 });
      const group = groups.get(name);
      group.count++;
      if (job.status === "completed") {
        group.done++;
        if (["failure", "cancelled"].includes(job.conclusion)) group.bad++;
      }
      // A cancellation before allocation can have synthetic timestamps.
      if (!executed) continue;
      const queue = seconds(job.created_at, job.started_at);
      const runtime = seconds(job.started_at, job.completed_at);
      if (queue !== null) {
        group.queue.push(queue);
        waits.push({ queue, name, id: run.id, runtime });
      }
      if (runtime !== null && job.status === "completed") {
        group.runtime.push(runtime);
        runtimes++;
      }
    }
    const result =
      run.status === "completed"
        ? seconds(run.created_at, run.updated_at)
        : null;
    totals.push(
      `| ${run.id} | ${run.event} | ${run.conclusion ?? run.status} | ${first ?? "—"} | ${result ?? "—"} |`,
    );
  }
  return [
    "Times in seconds. Skipped jobs excluded. Means use available runner timestamps. Failure or cancellation share uses completed jobs.",
    "",
    `Latest attempt per run (final for completed runs). Jobs: ${count}. Valid waits: ${waits.length}. Valid runtimes: ${runtimes}. First start spans all attempts.`,
    "",
    "| Job | Count | Mean wait | Mean runtime | Failed or cancelled | Wait samples | Runtime samples |",
    "| --- | ---: | ---: | ---: | ---: | ---: | ---: |",
    ...Array.from(groups, ([name, g]) => {
      const share = g.done ? ((100 * g.bad) / g.done).toFixed(1) + "%" : "—";
      return `| ${name} | ${g.count} | ${mean(g.queue)} | ${mean(g.runtime)} | ${share} (${g.bad}/${g.done}) | ${g.queue.length} | ${g.runtime.length} |`;
    }),
    "",
    "| Run | Event | Result | Creation to first start | Creation to result |",
    "| --- | --- | --- | ---: | ---: |",
    ...totals,
    "",
    "| Largest waits | Run | Wait | Runtime |",
    "| --- | ---: | ---: | ---: |",
    ...waits
      .sort((a, b) => b.queue - a.queue)
      .slice(0, 3)
      .map((w) => `| ${w.name} | ${w.id} | ${w.queue} | ${w.runtime ?? "—"} |`),
  ].join("\n");
}

function main() {
  const { values } = parseArgs({
    options: {
      from: { type: "string" },
      to: { type: "string" },
      full: { type: "boolean" },
    },
  });
  const end = values.to ? Date.parse(values.to) : Date.now();
  const start = values.from ? Date.parse(values.from) : end - 7 * 86400000;
  if (!(start < end))
    throw new Error("Expected --from before --to (UTC timestamps)");
  const window = [start, end]
    .map((time) => new Date(time).toISOString().split(".")[0] + "Z")
    .join("..");
  const runs = new Map();
  for (const run of pages(
    "workflows/gate.yml/runs?created=" + window,
    "workflow_runs",
  )) {
    if (
      values.full &&
      !(run.event === "push" && run.head_branch?.startsWith("full/"))
    )
      continue;
    runs.set(run.id, run);
  }
  const records = Array.from(runs.values(), (run) => ({
    run,
    jobs: [...pages(`runs/${run.id}/jobs?filter=all`, "jobs")],
  }));
  console.log(
    `# gate.yml ${values.full ? "full pushes" : "all events"} ${window}\n\n${report(records)}`,
  );
}

if (process.argv[1] && import.meta.url === pathToFileURL(process.argv[1]).href)
  main();
// Probe.
