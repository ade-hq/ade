// The Engines block of Local models (local-engines.md 7, ADE-24): one row for
// each engine and backend core reports, Strata first, then vLLM; Ollama and
// llama-server rows go under «Простые движки». Each row shows its platform, its
// install, its CPU path and its GPU qualification, and offers only the commands
// that can work on this machine (engine-rows.ts).
import { For, Show, createSignal } from "solid-js";
import type { Args } from "../ipc/wire";
import type {
  Local_models_device as Device,
  Local_models_engine as EngineRow,
  Local_models_engine_command as EngineCommand,
  Local_models_engine_placement as EnginePlacement,
  Local_models_managed_failure as Failure,
  Local_models_placement as Placement,
  Local_models_reviewed_model as ReviewedModel,
} from "../ipc/wire.generated";
import { language, strings } from "../strings";
import {
  engineOffer,
  installRunning,
  placementsDiffer,
  servingRows,
  simpleRows,
} from "./engine-rows";
import { formatVramSize } from "./local-model-size";
import "./engines.css";

const text = strings.localModels.engines;
type Action = Args<"local_models.action">;

/** The engine name the reviewed catalogue uses for each serving engine. */
const catalogueEngine = { strata: "Strata", vllm: "vLLM" } as const;

function failureText(failure: Failure, size: (bytes: number) => string) {
  return failure.code === "disk_shortage"
    ? text.diskShortage(size(failure.required), size(failure.available))
    : text.failures[failure.code];
}

function placementText(placement: Placement, devices: readonly Device[]) {
  const cards = placement.devices.map(
    (id) => devices.find((device) => device.id === id)?.name ?? id,
  );
  const where = cards.length ? cards.join(", ") : text.onCpu;
  return placement.tensor_parallel === null
    ? where
    : `${where} · ${text.tensorParallel(placement.tensor_parallel)}`;
}

/** Both placements, when the engine runs elsewhere than asked (local-engines.md 1.4). */
function differing(placement: EnginePlacement) {
  const { requested, effective } = placement;
  return requested && effective && placementsDiffer(placement)
    ? { requested, effective }
    : undefined;
}

function rowId(row: EngineRow) {
  return `engine-${row.engine}-${row.backend ?? "none"}`;
}

function EngineItem(props: {
  row: EngineRow;
  devices: readonly Device[];
  size: (bytes: number) => string;
  models?: readonly ReviewedModel[];
  pending?: boolean;
  act?: (action: Action) => void;
}) {
  const offer = () => engineOffer(props.row);
  const options = () => {
    const engine = props.row.engine;
    const name =
      engine === "strata" || engine === "vllm"
        ? catalogueEngine[engine]
        : undefined;
    return (props.models ?? []).filter((model) => model.engine === name);
  };
  const [chosen, choose] = createSignal<string>();
  const model = () => chosen() ?? props.row.model ?? options()[0]?.name;
  const failure = () =>
    (props.row.install === "staged" ? undefined : props.row.failure) ??
    (props.row.progress?.phase === "failed"
      ? props.row.progress.failure
      : null);
  const command = (next: EngineCommand) => {
    const { engine, backend } = props.row;
    if ((engine === "strata" || engine === "vllm") && backend)
      props.act?.({ action: "engine", engine, backend, command: next });
  };
  // A CPU run is a separate launch with no devices (local-engines.md 1.3);
  // a run on the card uses the saved placement.
  const run = (path: "accelerated" | "cpu") => {
    const name = model();
    if (!name) return;
    command(
      path === "cpu"
        ? {
            kind: "start",
            model: name,
            placement: { devices: [], tensor_parallel: null },
          }
        : { kind: "start", model: name },
    );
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
            {text.names[props.row.engine]}{" "}
            <span class="engines-backend">
              {props.row.backend
                ? text.backends[props.row.backend]
                : text.noBuild}
            </span>
          </strong>
          <p class="local-models-metadata muted">
            <span>{text.platforms[props.row.platform]}</span>
            <span data-install={props.row.install}>
              {text.install[props.row.install]}
            </span>
            <Show when={props.row.version}>
              {(version) => <span>{text.version(version())}</span>}
            </Show>
            <Show
              when={props.row.transition}
              fallback={
                <Show
                  when={
                    props.row.process !== "stopped" ||
                    props.row.version !== null
                  }
                >
                  <span data-process={props.row.process}>
                    {text.process[props.row.process]}
                  </span>
                </Show>
              }
            >
              {(transition) => <span>{text.transitions[transition()]}</span>}
            </Show>
            <Show when={props.row.model}>
              {(name) => <span>{text.model(name())}</span>}
            </Show>
          </p>
          <ul class="engines-facts">
            <li data-cpu-fallback={props.row.cpu_fallback ? "yes" : "no"}>
              {props.row.cpu_fallback ? text.cpuFallback : text.noCpuFallback}
            </li>
            <li data-gpu={props.row.gpu}>{text.gpu[props.row.gpu]}</li>
          </ul>
        </div>
        <Show
          when={
            props.act &&
            (offer().install || offer().cancel || offer().run || offer().stop)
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
            <Show when={offer().install}>
              {(path) => (
                <button
                  class="primary"
                  type="button"
                  disabled={props.pending}
                  onClick={() => command({ kind: "install" })}
                >
                  {path() === "cpu"
                    ? text.install_cpu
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
      <Show when={props.row.refusal}>
        {(refusal) => (
          <p class="engines-refusal" data-refusal={refusal().code}>
            {text.refusals[refusal().code]}
          </p>
        )}
      </Show>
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
      <Show when={props.row.progress}>
        {(progress) => (
          <Show when={progress().phase !== "installed"}>
            <p class="muted" data-phase={progress().phase}>
              {text.phases[progress().phase]}
            </p>
            <Show when={installRunning(progress())}>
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
        )}
      </Show>
      <Show when={failure()}>
        {(shown) => <p role="alert">{failureText(shown(), props.size)}</p>}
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
  act: (action: Action) => void;
  size: (bytes: number) => string;
}) {
  const rows = () => servingRows(props.rows);
  return (
    <Show when={rows().length}>
      <section class="card engines" aria-labelledby="engines-title">
        <h3 id="engines-title">{text.title}</h3>
        <ul class="engines-rows">
          <For each={rows()}>
            {(row) => (
              <EngineItem
                row={row}
                devices={props.devices ?? []}
                size={props.size}
                models={props.models}
                pending={props.pending}
                act={props.act}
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
                  each={devices()}
                  fallback={<li class="muted">{text.noDevices}</li>}
                >
                  {(device) => (
                    <li data-device={device.id}>
                      <span>
                        {text.device(
                          device.name,
                          formatVramSize(device.total_bytes, language()),
                        )}
                      </span>
                      <Show when={device.unified}>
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
 * actions on the page (local-engines.md 4), so the rows only report.
 */
export function SimpleEngines(props: {
  rows: readonly EngineRow[];
  devices: readonly Device[] | undefined;
  size: (bytes: number) => string;
}) {
  const rows = () => simpleRows(props.rows);
  return (
    <Show when={rows().length}>
      <ul class="engines-rows engines-simple">
        <For each={rows()}>
          {(row) => (
            <EngineItem
              row={row}
              devices={props.devices ?? []}
              size={props.size}
            />
          )}
        </For>
      </ul>
    </Show>
  );
}
