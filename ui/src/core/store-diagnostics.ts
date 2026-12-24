import { integer } from "../ipc/wire";
import type {
  Common_StoreInfo,
  Session_status_result,
} from "../ipc/wire.generated";

const startingStates = ["opening", "migrating"] as const;
const degradedStates = [
  "store_too_new",
  "migration_failed",
  "foreign",
  "locked",
  "unavailable",
] as const;

type StartingStore = (typeof startingStates)[number];
type DegradedStore = (typeof degradedStates)[number];
type BackupStatus = "missing" | "reported" | "unreported" | "unknown";

export type StoreStartup =
  | { core: "starting"; store: StartingStore | "unknown" }
  | {
      core: "degraded";
      store: DegradedStore | "unknown";
      schemaVersion: number | null;
      backup: BackupStatus;
    };

export type DegradedStoreStartup = Extract<StoreStartup, { core: "degraded" }>;

function backupStatus(store: Common_StoreInfo | undefined): BackupStatus {
  if (store?.last_backup_missing === true) return "missing";
  if (store?.last_backup_missing !== false) return "unknown";
  if (store.last_backup === null) return "unreported";
  return typeof store.last_backup === "string" && store.last_backup.length > 0
    ? "reported"
    : "unknown";
}

/** Project the wire reply onto the status scalars the startup screen can use. */
export function readStoreStartup(
  status: Pick<Session_status_result, "core" | "store">,
): StoreStartup | null {
  const state = status.store?.state;
  if (status.core.state === "starting")
    return {
      core: "starting",
      store: startingStates.find((value) => value === state) ?? "unknown",
    };
  if (status.core.state !== "degraded") return null;
  const version = status.store?.schema_version;
  return {
    core: "degraded",
    store: degradedStates.find((value) => value === state) ?? "unknown",
    schemaVersion: integer(version, 0, 0x7fffffff) ? version : null,
    backup: backupStatus(status.store),
  };
}

/**
 * What the card says about the backup and the schema. A database that another
 * program holds is unharmed, so there these facts would only alarm.
 */
export function storeFacts(
  status: DegradedStoreStartup,
): Pick<DegradedStoreStartup, "backup" | "schemaVersion"> | null {
  if (status.store === "locked") return null;
  return { backup: status.backup, schemaVersion: status.schemaVersion };
}

export function serializeStoreDiagnostics(
  status: DegradedStoreStartup,
): string {
  return (
    JSON.stringify(
      {
        version: 1,
        core_state: status.core,
        store_state: status.store,
        schema_version: status.schemaVersion,
        backup_status: status.backup,
      },
      null,
      2,
    ) + "\n"
  );
}
