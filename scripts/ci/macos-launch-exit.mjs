import { readFile } from "node:fs/promises";

export async function checkCoreAfterAppExit({
  listCore,
  instanceFile,
  coreLog,
  quitStarted,
  until,
}) {
  const pids = await listCore();
  if (!pids.length) return;

  let record;
  let missing = false;
  try {
    record = JSON.parse(await readFile(instanceFile, "utf8"));
  } catch (error) {
    missing = error.code === "ENOENT";
  }
  const ready = record?.shutdown_ready;
  const stoppingAndReady =
    pids.length === 1 &&
    record?.process?.pid === pids[0] &&
    record.phase === "Stopping" &&
    ready &&
    typeof ready === "object" &&
    !Array.isArray(ready);
  if (!missing && !stoppingAndReady) {
    // The core can exit while we read the record.
    if ((await listCore()).length)
      throw new Error("the app ended before its core");
    return;
  }

  let cleanStop = !missing;
  await until("the core stayed after the app", 10_000, async () => {
    if ((await listCore()).length) return false;
    if (missing) {
      // The service writes its result after dropping the instance record and before it exits.
      const output = await readFile(coreLog, "utf8").catch(() => "");
      const stop = [
        ...output.matchAll(
          /^(\S+)\s+(INFO|ERROR) ade_core: core stopped version=[^\r\n]+$/gm,
        ),
      ]
        .filter(([, time]) => Date.parse(time) > quitStarted)
        .at(-1);
      cleanStop = stop?.[2] === "INFO" && !stop[0].includes(" exit_status=");
    }
    return true;
  });
  if (!cleanStop)
    throw new Error("the core did not log an orderly stop after the app");
}
