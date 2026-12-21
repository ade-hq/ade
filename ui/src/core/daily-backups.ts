import { invoke, isTauri } from "@tauri-apps/api/core";
import { createSignal } from "solid-js";

export type DailyCopy = Readonly<{ id: string; date: string; schema: number }>;

type ReadCommand = "status" | "list";
type Operation = ReadCommand | "restore";
export type BackupProblem =
  "unsupported" | "mismatch" | "busy" | "unavailable" | "failed";

type Reply =
  | { status: "ready"; choices: readonly DailyCopy[] }
  | { status: "pending"; choice: DailyCopy }
  | { status: "restored" | "restart_failed" | BackupProblem };

const failed: Reply = { status: "failed" };

function isCopy(value: unknown): value is DailyCopy {
  return (
    typeof value === "object" &&
    value !== null &&
    "id" in value &&
    typeof value.id === "string" &&
    value.id.length > 0 &&
    value.id.length <= 128 &&
    "date" in value &&
    typeof value.date === "string" &&
    /^\d{4}-\d{2}-\d{2}$/.test(value.date) &&
    Number.isFinite(Date.parse(value.date)) &&
    new Date(value.date).toISOString().startsWith(value.date) &&
    "schema" in value &&
    typeof value.schema === "number" &&
    Number.isSafeInteger(value.schema) &&
    value.schema > 0
  );
}

export function readDailyReply(operation: Operation, value: unknown): Reply {
  if (
    typeof value !== "object" ||
    value === null ||
    !("status" in value) ||
    !("choices" in value) ||
    !Array.isArray(value.choices)
  )
    return failed;

  const choices: unknown[] = value.choices;
  switch (value.status) {
    case "ready":
      if (
        operation === "restore" ||
        choices.length > (operation === "status" ? 0 : 7)
      )
        return failed;
      if (
        !choices.every(isCopy) ||
        new Set(choices.map((copy) => copy.id)).size !== choices.length
      )
        return failed;
      return { status: "ready", choices };
    case "pending":
      return operation !== "restore" &&
        choices.length === 1 &&
        isCopy(choices[0])
        ? { status: "pending", choice: choices[0] }
        : failed;
    case "restored":
    case "restart_failed":
      return operation === "restore" && choices.length === 0
        ? { status: value.status }
        : failed;
    case "unsupported":
    case "mismatch":
    case "busy":
    case "unavailable":
    case "failed":
      return choices.length === 0 ? { status: value.status } : failed;
    default:
      return failed;
  }
}

const reads = {
  status: "daily_backup_status",
  list: "daily_backup_list",
} as const;

async function call(operation: ReadCommand | { id: string }): Promise<Reply> {
  if (!isTauri()) return { status: "unavailable" };
  try {
    if (typeof operation === "string") {
      return readDailyReply(operation, await invoke<unknown>(reads[operation]));
    }
    return readDailyReply(
      "restore",
      await invoke<unknown>("daily_backup_restore", { id: operation.id }),
    );
  } catch {
    return failed;
  }
}

type Notice =
  | { kind: "pending"; choice: DailyCopy }
  | { kind: "uncertain"; status: BackupProblem | "ready" }
  | { kind: "blocked"; status: BackupProblem; needsStatus: boolean }
  | { kind: "restored"; previousInstance: string | undefined }
  | { kind: "restart_failed" };

export function createDailyBackups(instance: () => string | undefined) {
  const [activity, showActivity] = createSignal<Operation>();
  const [notice, setNotice] = createSignal<Notice>();
  const [startupProblem, setStartupProblem] = createSignal<BackupProblem>();
  const [revision, invalidateList] = createSignal(0);
  const [unsupported, setUnsupported] = createSignal(false);
  // Solid publishes signal writes in a batch. Claim the operation before a
  // same-turn invocation can start another check or dismiss its notice.
  let inFlight = false;

  function setActivity(next: Operation | undefined) {
    inFlight = next !== undefined;
    showActivity(next);
  }

  async function check(initial = false) {
    if (inFlight || unsupported()) return;
    // Carry the startup context across the await, even if the core opens.
    const startup = initial
      ? "initial"
      : startupProblem()
        ? "recheck"
        : undefined;
    setActivity("status");
    acceptStatus(await call("status"), { startup });
    setActivity(undefined);
  }

  function acceptStatus(
    result: Reply,
    options: { startup?: "initial" | "recheck"; needsStatus?: boolean } = {},
  ) {
    const before = notice();
    if (result.status === "unsupported") setUnsupported(true);
    switch (result.status) {
      case "pending":
        setStartupProblem(undefined);
        invalidateList((value) => value + 1);
        setNotice({ kind: "pending", choice: result.choice });
        break;
      case "ready":
        setStartupProblem(undefined);
        setNotice(
          before?.kind === "uncertain"
            ? { kind: "uncertain", status: "ready" }
            : undefined,
        );
        break;
      case "restored":
      case "restart_failed":
        break;
      default:
        if (before?.kind === "uncertain") {
          setNotice({ kind: "uncertain", status: result.status });
        } else if (options.startup && !before) {
          // Unsupported is shown at startup only after an explicit recheck.
          if (options.startup === "recheck" || result.status !== "unsupported")
            setStartupProblem(result.status);
        } else {
          setNotice({
            kind: "blocked",
            status: result.status,
            needsStatus:
              options.needsStatus === true ||
              before?.kind === "pending" ||
              (before?.kind === "blocked" && before.needsStatus),
          });
        }
    }
  }

  async function list(current: () => boolean) {
    if (!current() || inFlight || notice() || unsupported()) return;
    setActivity("list");
    const result = await call("list");
    if (result.status === "ready" && current()) setStartupProblem(undefined);
    if (result.status === "unsupported") setUnsupported(true);
    if (result.status === "pending" && current()) {
      // The list indicates a marker. The status command owns the retry choice.
      setActivity("status");
      acceptStatus(await call("status"), { needsStatus: true });
      setStartupProblem(undefined);
    }
    setActivity(undefined);
    return current() && result.status !== "pending" ? result : undefined;
  }

  async function restore(
    choice: DailyCopy,
    pending: boolean,
    current: () => boolean,
  ) {
    const before = notice();
    if (
      !current() ||
      inFlight ||
      unsupported() ||
      (pending
        ? before?.kind !== "pending" || before.choice !== choice
        : before)
    )
      return;

    // Check the confirmed identity again before calling the command that can
    // stop the core. Pending retries use the marker even if the list is gone.
    const read = pending ? "status" : "list";
    setActivity(read);
    const checked = await call(read);
    if (!current()) {
      setActivity(undefined);
      return;
    }
    const same = (copy: DailyCopy) =>
      copy.id === choice.id &&
      copy.date === choice.date &&
      copy.schema === choice.schema;
    const matches = pending
      ? checked.status === "pending" && same(checked.choice)
      : checked.status === "ready" && checked.choices.some(same);
    if (!matches) {
      invalidateList((value) => value + 1);
      if (checked.status === "pending") {
        acceptStatus(pending ? checked : await call("status"), {
          needsStatus: true,
        });
      } else if (checked.status === "ready") {
        setNotice({ kind: "blocked", status: "mismatch", needsStatus: false });
      } else {
        acceptStatus(checked);
      }
      setActivity(undefined);
      return;
    }

    const previousInstance = instance();
    setActivity("restore");
    invalidateList((value) => value + 1);
    setNotice(undefined);
    const result = await call({ id: choice.id });
    switch (result.status) {
      case "restored":
        setNotice({ kind: "restored", previousInstance });
        break;
      case "restart_failed":
        setNotice({ kind: "restart_failed" });
        break;
      case "failed":
        setNotice({ kind: "uncertain", status: "failed" });
        break;
      default:
        if (result.status === "unsupported") setUnsupported(true);
        setNotice({
          kind: "blocked",
          needsStatus: pending,
          status:
            result.status === "ready" || result.status === "pending"
              ? "failed"
              : result.status,
        });
    }
    setActivity(undefined);
  }

  function reconnected() {
    const value = notice();
    const connected = instance();
    return (
      value?.kind === "restored" &&
      !!connected &&
      connected !== value.previousInstance
    );
  }

  function canDismiss() {
    const value = notice();
    return (
      reconnected() ||
      startupProblem() === "unsupported" ||
      value?.kind === "restart_failed" ||
      (value?.kind === "uncertain" && value.status === "ready") ||
      (value?.kind === "blocked" &&
        value.status !== "busy" &&
        !value.needsStatus)
    );
  }

  return {
    activity,
    canDismiss,
    check,
    dismiss() {
      if (inFlight || activity() || !canDismiss()) return;
      setNotice(undefined);
      setStartupProblem(undefined);
    },
    list,
    notice,
    reconnected,
    restore,
    revision,
    startupProblem,
    unsupported,
  };
}

export type DailyBackups = ReturnType<typeof createDailyBackups>;
