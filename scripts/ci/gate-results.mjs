import { pathToFileURL } from "node:url";
import { diagnosticJobs, pathMapVersion } from "./lane.mjs";

export function requireGateResults(
  { lane, greenRun, plan, combinedCross },
  results,
) {
  if (results?.plan !== "success") throw new Error("The plan did not pass");
  if (!["full", "docs", "green"].includes(lane))
    throw new Error("Unexpected gate lane");
  if (lane === "green" && !/^[0-9]+$/.test(greenRun))
    throw new Error("Missing exact-head gate run ID");

  const { version, skipped } = plan ?? {};
  if (
    version !== pathMapVersion ||
    !skipped ||
    typeof skipped !== "object" ||
    Array.isArray(skipped) ||
    Object.entries(skipped).some(
      ([job, reason]) =>
        !diagnosticJobs.includes(job) ||
        typeof reason !== "string" ||
        !reason.trim(),
    )
  )
    throw new Error("Missing or invalid job plan");

  for (const job of diagnosticJobs) {
    const reason = skipped[job];
    const expected = reason ? "skipped" : "success";
    const result = results[job];
    if (result !== expected)
      throw new Error(
        `${job}: expected ${expected}, got ${result ?? "missing"}`,
      );
    if (reason) console.log(`${job} skipped: ${reason}`);
  }
  if (lane === "full" && skipped.cross && combinedCross !== "success")
    throw new Error(
      "The combined Check job did not run the cross-target checks",
    );
  if (lane === "full" && skipped.unit) {
    if (!/^[1-9]\d*$/.test(plan.quickRun))
      throw new Error("Missing exact-head quick run ID");
    console.log(
      `Linux source and unit checks passed on this commit in quick run ${plan.quickRun}`,
    );
  }
  if (lane === "green")
    console.log(`The gate already passed on this commit in run ${greenRun}`);
}

if (
  process.argv[1] &&
  import.meta.url === pathToFileURL(process.argv[1]).href
) {
  const {
    GATE_LANE: lane,
    GATE_GREEN_RUN: greenRun,
    GATE_JOB_PLAN: plan,
    GATE_COMBINED_CROSS: combinedCross,
    GATE_JOB_RESULTS: needs,
  } = process.env;
  requireGateResults(
    {
      lane,
      greenRun,
      plan: plan ? JSON.parse(plan) : undefined,
      combinedCross,
    },
    Object.fromEntries(
      Object.entries(JSON.parse(needs)).map(([job, { result }]) => [
        job,
        result,
      ]),
    ),
  );
}
