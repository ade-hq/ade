// The Engines block of Local models (local-engines.md 7, ADE-24): one row for
// each engine and backend core reports, Strata first, then vLLM; Ollama and
// llama-server rows go under «Простые движки», inside the block that keeps
// their actions when the page shows one. Each row shows its platform, its
// install, its CPU path and its GPU qualification, and offers only the commands
// that can work on this machine (engine-rows.ts).
import type { JSX } from "@solidjs/web";
import { For, Show, createSignal } from "solid-js";
import type { Args } from "../ipc/wire";
import type {
  Local_models_device as Device,
  Local_models_engine as EngineRow,
  Local_models_engine_command as EngineCommand,
  Local_models_engine_id as EngineId,
  Local_models_engine_placement as EnginePlacement,
  Local_models_engine_failure as Failure,
  Local_models_placement as Placement,
  Local_models_reviewed_model as ReviewedModel,
} from "../ipc/wire.generated";
import { language, strings } from "../strings";
import {
  engineOffer,
  firstInstall,
  installRunning,
  otherEngines,
  placementsDiffer,
  servingRows,
  simpleRows,
  updateWaits,
} from "./engine-rows";
import { formatVramSize } from "./local-model-size";
import "./engines.css";

const text = strings.localModels.engines;
type Action = Args<"local_models.action">;

/** The engine name the reviewed catalogue uses for each serving engine. */
const catalogueEngine = { strata: "Strata", vllm: "vLLM" } as const;

/** The device's name when `devices` lists its id, else the id (local-engines.md 11.6). */
function cardName(id: string, devices: readonly Device[]) {
  return devices.find((device) => device.id === id)?.name ?? text.card(id);
}

/**
 * The alert of a row. While the previous version runs after a failed update, it
 * says so, or the cause reads as if the running engine had ended (11.6).
 */
function alertText(
  failure: Failure,
  row: EngineRow,
  size: (bytes: number) => string,
  devices: readonly Device[],
) {
  const cause = failureText(failure, row, size, devices);
  if (
    row.install !== "staged" ||
    row.version === null ||
    row.process !== "running" ||
    row.transition
  )
    return cause;
  // These two name no cause of their own.
  const first =
    failure.code === "readiness" || failure.code === "process"
      ? text.updateNotStarted
      : cause;
  return `${first} ${text.previousRunning(row.version)}`;
}

function failureText(
  failure: Failure,
  row: EngineRow,
  size: (bytes: number) => string,
  devices: readonly Device[],
) {
  const vram = (bytes: number) => formatVramSize(bytes, language());
  switch (failure.code) {
    case "readiness":
      return row.gpu === "verification_pending" &&
        !row.cpu_fallback &&
        row.version === null
        ? text.pendingReadinessFailed
        : text.failures.readiness;
    case "disk_shortage": {
      // The vLLM row says before Install what has to be free, in whole
      // gigabytes rounded up, so its refusal rounds the same way.
      const required =
        row.engine === "vllm"
          ? wholeGigabytes(failure.required)
          : failure.required;
      return text.diskShortage(size(required), size(failure.available));
    }
    // The two memory refusals of a card launch (local-engines.md 11.3, 11.6).
    case "gpu_memory_shortage":
      return text.gpuMemoryShortage({
        card: cardName(failure.device, devices),
        required: vram(failure.required),
        available: vram(failure.available),
        total: vram(failure.total),
        estimate: failure.required_is_estimate,
        aboveTotal: failure.required > failure.total,
      });
    case "gpu_memory_unknown":
      return text.gpuMemoryUnknown(cardName(failure.device, devices));
    default:
      return text.failures[failure.code];
  }
}

/** Equal items once each, in their first order, with every item of the group (ADE-24). */
function grouped<T>(items: readonly T[], key: (item: T) => string) {
  const groups = new Map<string, [T, ...T[]]>();
  for (const item of items) {
    const group = groups.get(key(item));
    if (group) group.push(item);
    else groups.set(key(item), [item]);
  }
  return [...groups.values()];
}

/** Identical cards are counted: «2 × AMD Radeon RX 7900 XTX» (ADE-24). */
function countedName(name: string, count: number) {
  return count > 1 ? text.cards(count, name) : name;
}

function placementText(placement: Placement, devices: readonly Device[]) {
  const cards = grouped(
    placement.devices.map(
      (id) => devices.find((device) => device.id === id)?.name ?? id,
    ),
    (name) => name,
  ).map((group) => countedName(group[0], group.length));
  const where = cards.length ? cards.join(", ") : text.onCpu;
  const parts = placement.tensor_parallel;
  // One part is the whole model on its device, so only the devices show (ADE-24).
  return parts === null || parts <= 1
    ? where
    : `${where} · ${text.tensorParallel(parts)}`;
}

/** Both placements, when the engine runs elsewhere than asked (local-engines.md 1.4). */
function differing(placement: EnginePlacement) {
  const { requested, effective } = placement;
  return requested && effective && placementsDiffer(placement)
    ? { requested, effective }
    : undefined;
}

/**
 * The id of a row's name, and the key of its list item: each poll brings new
 * row objects, and the item keeps the chosen model and focus (ADE-24).
 */
function rowId(row: EngineRow) {
  return `engine-${row.engine}-${row.backend ?? "none"}`;
}

/** The platform, install, process and, unless brief, the version and model of a row. */
function RowMetadata(props: {
  row: EngineRow;
  brief?: boolean;
  /** A staged build of this row is the engine's first installation. */
  first?: boolean;
  /** Core refused the row's last start and the row is as it was then. */
  refused?: boolean;
}) {
  const firstBuild = () => props.first && props.row.install === "staged";
  // After a press that failed, also one refused before the server existed, the
  // row no longer says that the build is ready (local-engines.md 11.6).
  const failedStart = () =>
    firstBuild() &&
    !props.row.transition &&
    (props.refused === true ||
      Boolean(props.row.failure) ||
      props.row.process === "failed");
  const updateFailed = () =>
    updateWaits(props.row) ||
    (props.row.install === "staged" &&
      Boolean(props.row.version) &&
      Boolean(props.row.failure));
  const process = () => (failedStart() ? "failed" : props.row.process);
  return (
    <p class="local-models-metadata muted">
      <span>{text.platforms[props.row.platform]}</span>
      <Show when={!failedStart()}>
        <span data-install={props.row.install}>
          {updateFailed()
            ? text.updateFailed
            : firstBuild()
              ? text.readyToStart
              : text.install[props.row.install]}
        </span>
      </Show>
      <Show when={!props.brief && props.row.version}>
        {(version) => <span data-version="">{text.version(version())}</span>}
      </Show>
      <Show
        when={props.row.transition}
        fallback={
          <Show when={process() !== "stopped" || props.row.version !== null}>
            <span data-process={process()}>{text.process[process()]}</span>
          </Show>
        }
      >
        {(transition) => <span>{text.transitions[transition()]}</span>}
      </Show>
      <Show when={!props.brief && props.row.model}>
        {(name) => <span>{text.model(name())}</span>}
      </Show>
    </p>
  );
}

/**
 * The labels of a row with a build: its CPU path and its GPU state, or one
 * label for a row that runs on the CPU only (ADE-24).
 */
function RowLabels(props: { row: EngineRow }) {
  const cpuOnly = () => props.row.gpu === "none" && props.row.cpu_fallback;
  return (
    <ul class="engines-facts">
      <Show when={!cpuOnly()}>
        <li data-cpu-fallback={props.row.cpu_fallback ? "yes" : "no"}>
          {props.row.cpu_fallback ? text.cpuFallback : text.noCpuFallback}
        </li>
      </Show>
      {/* A card that the engine refuses is not one still to be tested. */}
      <Show when={props.row.refusal?.code !== "unsupported_card"}>
        <li data-gpu={props.row.gpu}>
          {cpuOnly() ? text.cpuOnly : text.gpu[props.row.gpu]}
        </li>
      </Show>
    </ul>
  );
}

function RowRefusal(props: {
  row: EngineRow;
  /** The names of the engines to try instead, for a card that one refuses. */
  others?: readonly string[];
}) {
  const others = () =>
    props.row.refusal?.code === "unsupported_card" && props.others?.length
      ? ` ${text.tryEngines(props.others)}`
      : "";
  return (
    <Show when={props.row.refusal}>
      {(refusal) => (
        <p class="engines-refusal" data-refusal={refusal().code}>
          {text.refusals[refusal().code]}
          {others()}
        </p>
      )}
    </Show>
  );
}

/** Bytes of free disk as whole gigabytes, rounded up. */
function wholeGigabytes(bytes: number) {
  return Math.ceil(bytes / 1e9) * 1e9;
}

/**
 * What Install takes on disk and asks to be free: whole gigabytes, the free
 * space rounded up. The downloads stay until the build is saved.
 */
function installSpace(
  download: NonNullable<EngineRow["download"]>,
  size: (bytes: number) => string,
) {
  return text.installSpace(
    size(Math.round(download.installed_bytes / 1e9) * 1e9),
    size(wholeGigabytes(download.download_bytes + download.installed_bytes)),
  );
}

/**
 * The platform, install, process, labels and refusal of an Ollama or
 * llama-server row, shown inside the block that keeps its actions, so the
 * engine appears once (local-engines.md 4, ADE-24).
 */
export function EngineFacts(props: { row: EngineRow }) {
  return (
    <div
      class="engines-hosted"
      data-engine={props.row.engine}
      data-backend={props.row.backend ?? undefined}
    >
      <Show when={props.row.backend !== null}>
        <RowMetadata row={props.row} brief />
        <RowLabels row={props.row} />
      </Show>
      <RowRefusal row={props.row} />
    </div>
  );
}

function EngineItem(props: {
  row: EngineRow;
  devices: readonly Device[];
  size: (bytes: number) => string;
  models?: readonly ReviewedModel[];
  pending?: boolean;
  act?: (action: Action, control: string) => void;
  /** No row of this engine has a version yet. */
  first?: boolean;
  /** The names of the other engines that this computer offers. */
  others?: readonly string[];
  /** Why the press in the row `control` started nothing. */
  refusal?: (control: string) => JSX.Element;
  /** Whether core refused the last press in the row `control`. */
  refused?: (control: string) => boolean;
}) {
  // The state of the row when its last command was a start (local-engines.md
  // 11.6). Each poll brings a new row object, so the state is compared.
  const state = () => {
    const { install, process, version, failure } = props.row;
    return JSON.stringify([install, process, version, failure]);
  };
  const [startedFrom, setStartedFrom] = createSignal<string>();
  const startRefused = () =>
    startedFrom() === state() && props.refused?.(rowId(props.row)) === true;
  const offer = () => engineOffer(props.row);
  // What Install takes, while the row offers it.
  const download = () => (offer().install ? props.row.download : undefined);
  const spaceId = () => `${rowId(props.row)}-space`;
  const unpacking = () =>
    props.row.engine === "vllm" && props.row.progress?.phase === "extracting";
  // The retry takes the path of Run, with the same model.
  const retry = () => (updateWaits(props.row) ? offer().run : null);
  const options = () => {
    const engine = props.row.engine;
    const name =
      engine === "strata" || engine === "vllm"
        ? catalogueEngine[engine]
        : undefined;
    // Core names the models on the disk that a start would take; an older core
    // names none, and every catalogue model of the engine is offered.
    const startable = props.row.startable_models;
    return (props.models ?? []).filter(
      (model) =>
        model.engine === name &&
        (startable === undefined || startable.includes(model.name)),
    );
  };
  const [chosen, choose] = createSignal<string>();
  const model = () => {
    const offered = (name: string | null | undefined) =>
      options().some((option) => option.name === name) ? name : undefined;
    return props.row.startable_models === undefined
      ? (chosen() ?? props.row.model ?? options()[0]?.name)
      : (offered(chosen()) ?? offered(props.row.model) ?? options()[0]?.name);
  };
  // Run has nothing to start: no model of this engine is on the disk.
  const noModel = () =>
    props.row.startable_models !== undefined && options().length === 0;
  const failure = () =>
    props.row.failure ??
    (props.row.progress?.phase === "failed"
      ? props.row.progress.failure
      : null);
  const command = (next: EngineCommand) => {
    const { engine, backend } = props.row;
    if (!((engine === "strata" || engine === "vllm") && backend)) return;
    setStartedFrom(next.kind === "start" ? state() : undefined);
    props.act?.(
      { action: "engine", engine, backend, command: next },
      rowId(props.row),
    );
  };
  // A CPU run is a separate launch with no devices (local-engines.md 1.3);
  // a run on the card uses the saved placement.
  const run = (path: "accelerated" | "cpu", retryFailed = false) => {
    const name = model();
    if (!name) return;
    command({
      kind: "start",
      model: name,
      ...(path === "cpu"
        ? { placement: { devices: [], tensor_parallel: null } }
        : {}),
      ...(retryFailed ? { retry_failed: true } : {}),
    });
  };

  return (
    <li
      class="engines-row"
      aria-labelledby={rowId(props.row)}
      data-engine={props.row.engine}
      data-backend={props.row.backend ?? undefined}
    >
      <div class="local-models-line">
        <div class="local-models-name">
          <strong id={rowId(props.row)}>
            {text.names[props.row.engine]}
            <Show when={props.row.backend}>
              {(backend) => (
                <>
                  {" "}
                  <span class="engines-backend">
                    {text.backends[backend()]}
                  </span>
                </>
              )}
            </Show>
          </strong>
          {/* A row without a build shows only its refusal (ADE-24). */}
          <Show when={props.row.backend !== null}>
            <RowMetadata
              row={props.row}
              first={props.first}
              refused={startRefused()}
            />
            <RowLabels row={props.row} />
          </Show>
        </div>
        <Show
          when={
            props.act &&
            (offer().install ||
              offer().cancel ||
              (offer().run && !noModel()) ||
              offer().stop)
          }
        >
          <div class="local-models-actions">
            <Show when={offer().run && options().length > 1}>
              <select
                aria-label={text.modelLabel}
                value={model()}
                onChange={(event) => choose(event.currentTarget.value)}
              >
                <For each={options()}>
                  {(option) => (
                    <option value={option.name}>{option.name}</option>
                  )}
                </For>
              </select>
            </Show>
            {/* One model leaves no list: the row still says what Run starts. */}
            <Show
              when={
                offer().run &&
                props.row.startable_models &&
                options().length === 1
              }
            >
              <span class="engines-model">
                <span class="visually-hidden">{text.modelLabel}: </span>
                {model()}
              </span>
            </Show>
            <Show when={offer().install}>
              {(path) => (
                <button
                  class="primary"
                  type="button"
                  disabled={props.pending}
                  aria-describedby={download() ? spaceId() : undefined}
                  onClick={() => command({ kind: "install" })}
                >
                  {path() === "cpu"
                    ? text.install_cpu
                    : download()
                      ? text.installSized(
                          props.size(download()?.download_bytes ?? 0),
                        )
                      : text.install_accelerated}
                </button>
              )}
            </Show>
            <Show when={offer().run && model()}>
              <button
                class="primary"
                type="button"
                disabled={props.pending}
                onClick={() => {
                  const path = offer().run;
                  if (path) run(path);
                }}
              >
                {offer().run === "cpu" ? text.run_cpu : text.run_accelerated}
              </button>
            </Show>
            <Show when={model() ? retry() : null}>
              {(path) => (
                <button
                  type="button"
                  disabled={props.pending}
                  onClick={() => run(path(), true)}
                >
                  {text.retryUpdate}
                </button>
              )}
            </Show>
            <Show when={offer().stop}>
              <button
                type="button"
                disabled={props.pending}
                onClick={() => command({ kind: "stop" })}
              >
                {text.stop}
              </button>
            </Show>
            <Show when={offer().cancel}>
              <button
                type="button"
                disabled={props.pending}
                onClick={() => command({ kind: "cancel_install" })}
              >
                {text.cancel}
              </button>
            </Show>
          </div>
        </Show>
      </div>
      <Show when={props.act && offer().run && noModel() && !noModel()}>
        <p class="muted engines-no-model">{text.noModelOnDisk}</p>
      </Show>
      <Show when={props.act ? download() : undefined}>
        {(shown) => (
          <p class="muted engines-space" id={spaceId()}>
            {installSpace(shown(), props.size)}
          </p>
        )}
      </Show>
      <RowRefusal row={props.row} others={props.others} />
      <Show when={props.row.placement}>
        {(placement) => (
          <>
            <Show
              when={differing(placement())}
              fallback={
                <Show when={placement().effective ?? placement().requested}>
                  {(shown) => (
                    <p class="muted" data-placement="single">
                      {text.placement(placementText(shown(), props.devices))}
                    </p>
                  )}
                </Show>
              }
            >
              {(both) => (
                <p class="engines-placements">
                  <span data-placement="requested">
                    {text.requested(
                      placementText(both().requested, props.devices),
                    )}
                  </span>
                  <span data-placement="effective">
                    {text.effective(
                      placementText(both().effective, props.devices),
                    )}
                  </span>
                </p>
              )}
            </Show>
            <Show when={placement().refusal}>
              {(refusal) => (
                <p
                  class="engines-refusal"
                  data-placement-refusal={refusal().code}
                >
                  {text.placementRefusals[refusal().code]}
                </p>
              )}
            </Show>
          </>
        )}
      </Show>
      {props.refusal?.(rowId(props.row))}
      <Show when={props.row.progress}>
        {(progress) => (
          <Show when={progress().phase !== "installed"}>
            <p class="muted" data-phase={progress().phase}>
              {text.phases[progress().phase]}
            </p>
            <Show when={installRunning(progress())}>
              {/* Unpacking vLLM's many files counts no bytes: the bar has no
                  value there, so that it does not stand full and look stuck. */}
              <Show
                when={!unpacking()}
                fallback={<progress aria-labelledby={rowId(props.row)} />}
              >
                <progress
                  aria-labelledby={rowId(props.row)}
                  max={Math.max(1, progress().total_bytes)}
                  value={progress().downloaded_bytes}
                />
                <p class="muted">
                  {strings.localModels.progress(
                    props.size(progress().downloaded_bytes),
                    props.size(progress().total_bytes),
                  )}
                </p>
              </Show>
            </Show>
          </Show>
        )}
      </Show>
      <Show when={failure()}>
        {(shown) => (
          <p role="alert">
            {alertText(shown(), props.row, props.size, props.devices)}
          </p>
        )}
      </Show>
    </li>
  );
}

/** The Strata and vLLM rows and the GPUs core reports, as their own card. */
export function Engines(props: {
  rows: readonly EngineRow[];
  devices: readonly Device[] | undefined;
  models: readonly ReviewedModel[];
  pending: boolean;
  act: (action: Action, control: string) => void;
  refusal: (control: string) => JSX.Element;
  refused: (control: string) => boolean;
  size: (bytes: number) => string;
}) {
  const rows = () => servingRows(props.rows);
  const others = () =>
    otherEngines(props.rows).map((engine) => text.names[engine]);
  return (
    <Show when={rows().length}>
      <section class="card engines" aria-labelledby="engines-title">
        <h3 id="engines-title">{text.title}</h3>
        <p class="muted engines-intro">{text.intro}</p>
        <ul class="engines-rows">
          <For each={rows()} keyed={rowId}>
            {(row) => (
              <EngineItem
                row={row()}
                devices={props.devices ?? []}
                size={props.size}
                models={props.models}
                pending={props.pending}
                act={props.act}
                refusal={props.refusal}
                refused={props.refused}
                first={firstInstall(row(), props.rows)}
                others={others()}
              />
            )}
          </For>
        </ul>
        <Show when={props.devices}>
          {(devices) => (
            <section
              class="engines-devices"
              aria-labelledby="engines-devices-title"
            >
              <h4 id="engines-devices-title">{text.devices}</h4>
              <ul>
                <For
                  each={grouped(
                    devices(),
                    (device) =>
                      `${device.name} ${device.total_bytes} ${device.unified}`,
                  )}
                  fallback={<li class="muted">{text.noDevices}</li>}
                >
                  {(group) => (
                    <li data-device={group.map(({ id }) => id).join(" ")}>
                      <span>
                        {text.device(
                          countedName(group[0].name, group.length),
                          formatVramSize(group[0].total_bytes, language()),
                        )}
                      </span>
                      <Show when={group[0].unified}>
                        <span class="muted">{text.unified}</span>
                      </Show>
                    </li>
                  )}
                </For>
              </ul>
            </section>
          )}
        </Show>
      </section>
    </Show>
  );
}

/**
 * The Ollama and llama-server rows for «Простые движки». They keep their own
 * actions on the page (local-engines.md 4), so the rows only report. An
 * engine in `hosted` shows its row inside its own block (`EngineFacts`), so
 * it gets no second row here (ADE-24).
 */
export function SimpleEngines(props: {
  rows: readonly EngineRow[];
  hosted: readonly EngineId[];
  devices: readonly Device[] | undefined;
  size: (bytes: number) => string;
}) {
  const rows = () =>
    simpleRows(props.rows).filter((row) => !props.hosted.includes(row.engine));
  return (
    <Show when={rows().length}>
      <ul class="engines-rows engines-simple">
        <For each={rows()} keyed={rowId}>
          {(row) => (
            <EngineItem
              row={row()}
              devices={props.devices ?? []}
              size={props.size}
            />
          )}
        </For>
      </ul>
    </Show>
  );
}
