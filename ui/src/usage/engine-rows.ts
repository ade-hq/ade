// The pure rules of the Engines block on Local models (local-engines.md 2.1,
// 2.2, 2.3 and 7, ADE-24): the order of the rows, which commands a row offers
// on this machine, when a requested placement differs from the effective one,
// and how a card reads in the GPU list.
import type {
  Local_models_device as Device,
  Local_models_engine as EngineRow,
  Local_models_engine_backend as Backend,
  Local_models_engine_placement as EnginePlacement,
  Local_models_managed_install as Install,
  Local_models_placement as Placement,
  Local_models_serving_engine as ServingEngine,
} from "../ipc/wire.generated";
import { language, strings } from "../strings";
import { formatVramSize } from "./local-model-size";

/** A row of an engine that core starts through the `engine` action (local-engines.md 4). */
export type ServingRow = EngineRow & {
  engine: ServingEngine;
  backend: Backend;
};

/** The serving engines in the order the block lists them: Strata first, then vLLM (ADE-24). */
const servingOrder: readonly ServingEngine[] = ["strata", "vllm"];

/** The path a command uses: the card, or the CPU. */
export type EnginePath = "accelerated" | "cpu";

/** The commands a row offers; null and false mean the row offers none. */
export type EngineOffer = {
  install: EnginePath | null;
  cancel: boolean;
  run: EnginePath | null;
  stop: boolean;
};

const noOffer: EngineOffer = {
  install: null,
  cancel: false,
  run: null,
  stop: false,
};

function serving(row: EngineRow): row is EngineRow & { engine: ServingEngine } {
  return (servingOrder as readonly string[]).includes(row.engine);
}

/** True while the row's install downloads, verifies, unpacks or saves. */
export function installRunning(install: Install | undefined): boolean {
  return (
    install !== undefined &&
    !["installed", "cancelled", "failed"].includes(install.phase)
  );
}

/** The Strata and vLLM rows, Strata first; one engine's backends keep the snapshot order. */
export function servingRows(rows: readonly EngineRow[]) {
  return servingOrder.flatMap((engine) =>
    rows.filter((row) => row.engine === engine),
  );
}

/** The Ollama and llama-server rows, in the snapshot order, for «Простые движки». */
export function simpleRows(rows: readonly EngineRow[]) {
  return rows.filter((row) => !serving(row));
}

/**
 * A marked new version with nothing of the engine running: the row says that
 * it did not start and can offer to try it again (local-engines.md 11.6).
 */
export function updateWaits(row: EngineRow): boolean {
  return (
    row.update_failed === true && row.process !== "running" && !row.transition
  );
}

/**
 * No row of the engine has a version yet, so a staged build of `row` is its
 * first installation (local-engines.md 11.6).
 */
export function firstInstall(row: EngineRow, rows: readonly EngineRow[]) {
  return rows.every(
    (other) => other.engine !== row.engine || other.version === null,
  );
}

/**
 * A compatible GPU build can run before it has live evidence. A row with
 * a CPU path keeps that path until the card is verified (local-engines.md 1.2).
 */
export function engineOffer(row: EngineRow): EngineOffer {
  if (!serving(row) || row.refusal !== null || row.backend === null)
    return noOffer;
  const installs = row.install === "installing" || installRunning(row.progress);
  const busy = installs || row.transition !== undefined;
  const path = (accelerated: boolean): EnginePath | null =>
    accelerated &&
    row.gpu !== "none" &&
    (row.gpu === "verified" || !row.cpu_fallback)
      ? "accelerated"
      : row.cpu_fallback
        ? "cpu"
        : null;
  const built = row.install === "installed" || row.install === "staged";
  const running = row.process === "running";
  return {
    install: row.install === "not_installed" && !busy ? path(true) : null,
    cancel: installs && row.progress?.phase !== "cancelling",
    run: built && !running && !busy ? path(onCard(row.placement)) : null,
    stop: running && !busy,
  };
}

/**
 * True when a run may use the card: no placement refusal, and the saved
 * request is not the CPU. A start on the CPU saves an empty device list, and a
 * run on the card sends no placement, so it would start on the CPU again
 * (local-engines.md 1.3, ADE-24).
 */
function onCard(placement: EnginePlacement | undefined) {
  return !placement?.refusal && placement?.requested?.devices.length !== 0;
}

function samePlacement(first: Placement, second: Placement) {
  return (
    first.tensor_parallel === second.tensor_parallel &&
    first.devices.length === second.devices.length &&
    first.devices.every((device, index) => second.devices[index] === device)
  );
}

/** True when the engine runs on other devices or ranks than were asked (local-engines.md 1.4). */
export function placementsDiffer(placement: EnginePlacement | undefined) {
  const requested = placement?.requested;
  const effective = placement?.effective;
  return Boolean(
    requested && effective && !samePlacement(requested, effective),
  );
}

/** Identical cards are counted: «2 × AMD Radeon RX 7900 XTX» (ADE-24). */
export function countedName(name: string, count: number) {
  return count > 1 ? strings.localModels.engines.cards(count, name) : name;
}

/** A card without a total reading shows its name alone (local-engines.md 2.2). */
export function deviceText(group: readonly [Device, ...Device[]]) {
  const name = countedName(group[0].name, group.length);
  if (group.length > 1) return name;
  return group[0].total_bytes <= 0
    ? strings.localModels.engines.device(
        name,
        formatVramSize(group[0].total_bytes, language()),
      )
    : name;
}
