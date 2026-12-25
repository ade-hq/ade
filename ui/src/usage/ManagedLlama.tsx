import { Match, Show, Switch, createUniqueId } from "solid-js";
import type {
  Local_models_engine as EngineRow,
  Local_models_llama as Llama,
  Local_models_llama_command as Command,
  Local_models_managed_failure as Failure,
  Local_models_managed_install as Transfer,
} from "../ipc/wire.generated";
import { strings } from "../strings";
import { EngineFacts } from "./Engines";
import { installing, managedFailure } from "./ManagedOllama";

const text = strings.localModels;
const llama = text.llama;
type Actions = {
  engine: Llama;
  act: (command: Command) => void;
  disabled: boolean;
  pending: boolean;
  size: (bytes: number) => string;
};

function failureText(failure: Failure, size: Actions["size"]) {
  if (failure.code === "digest_mismatch") return llama.engineDownloadError;
  return failure.code === "disk_shortage"
    ? text.diskShortage(size(failure.required), size(failure.available))
    : llama.failures[failure.code];
}

function downloadFailure(
  failure: Failure,
  engine: boolean,
  size: Actions["size"],
) {
  if (failure.code === "digest_mismatch")
    return engine ? llama.engineDownloadError : llama.modelDownloadError;
  return llama.partStatus(
    engine ? llama.enginePart : llama.modelPart,
    failureText(failure, size),
  );
}

function TransferProgress(props: {
  transfer: Transfer;
  label: string;
  size: Actions["size"];
}) {
  return (
    <>
      <progress
        aria-label={props.label}
        max={Math.max(1, props.transfer.total_bytes)}
        value={props.transfer.downloaded_bytes}
      />
      <p class="muted">
        {text.progress(
          props.size(props.transfer.downloaded_bytes),
          props.size(props.transfer.total_bytes),
        )}
      </p>
    </>
  );
}

function canCancel(transfer: Transfer | null | undefined) {
  return (
    transfer?.phase === "downloading" ||
    transfer?.phase === "verifying" ||
    transfer?.phase === "extracting"
  );
}

export function ManagedLlama(
  props: Actions & {
    /** The llama-server row of the Engines snapshot, when core sends one (local-engines.md 2.1). */
    row?: EngineRow;
  },
) {
  const runtime = () => props.engine.runtime;
  const process = () => runtime().process;
  const install = () => runtime().install;
  const version = () => runtime().installed_version ?? runtime().staged_version;
  const running = () => process().state === "running";
  const canStop = () => runtime().can_stop === true;
  const failure = () => managedFailure(runtime());
  const status = () => {
    const transition = runtime().transition;
    if (transition) return llama.transitions[transition];
    const transfer = install();
    if (transfer && transfer.phase !== "installed")
      return llama.installPhases[transfer.phase];
    if (running()) return llama.running;
    if (process().state === "crashed") return llama.crashed;
    if (failure()) return llama.failed;
    return version() ? llama.ready : llama.missing;
  };

  return (
    <section class="local-models-managed" aria-labelledby="managed-llama">
      <div class="local-models-line">
        <div class="local-models-name">
          <h4 id="managed-llama">{llama.title}</h4>
          <p>
            <span role="status" data-connected={running() ? "" : undefined}>
              {status()}
            </span>
            <span class="muted"> · {version() ?? runtime().pin_version}</span>
          </p>
          <Show when={running() && props.engine.loaded_model}>
            {(model) => <p class="muted">{model()}</p>}
          </Show>
          <Show when={props.row}>{(row) => <EngineFacts row={row()} />}</Show>
          <Show when={runtime().staged_failed}>
            <p>{text.engines.updateFailed}</p>
          </Show>
          <Show when={failure()}>
            {(problem) => (
              <p role="alert">{failureText(problem(), props.size)}</p>
            )}
          </Show>
        </div>
        <div class="local-models-actions">
          <Show when={runtime().can_install && !installing(install())}>
            <button
              type="button"
              disabled={props.disabled}
              onClick={() => props.act({ kind: "install" })}
            >
              {install()?.phase === "failed"
                ? llama.retryInstall
                : llama.install(props.size(runtime().download_bytes))}
            </button>
          </Show>
          <Show when={canCancel(install())}>
            <button
              type="button"
              disabled={props.pending}
              onClick={() => props.act({ kind: "cancel_install" })}
            >
              {text.cancel}
            </button>
          </Show>
          <Show when={running() || process().state === "crashed" || canStop()}>
            <button
              type="button"
              disabled={canStop() ? props.pending : props.disabled}
              onClick={() => props.act({ kind: "stop" })}
            >
              {llama.stop}
            </button>
          </Show>
        </div>
      </div>
      <Show when={installing(install()) && install()}>
        {(progress) => (
          <TransferProgress
            transfer={progress()}
            label={llama.title}
            size={props.size}
          />
        )}
      </Show>
    </section>
  );
}

export function LlamaModelActions(
  props: Actions & {
    model: string;
    modelBytes: number;
    vramWarning: boolean;
    openEngines: () => void;
  },
) {
  const entry = () =>
    props.engine.models.find(({ name }) => name === props.model);
  const runtime = () => props.engine.runtime;
  const running = () =>
    runtime().process.state === "running" &&
    props.engine.loaded_model === props.model;
  const transition = () =>
    props.engine.starting_model === props.model
      ? runtime().transition
      : undefined;
  const download = () =>
    props.engine.download?.name === props.model
      ? props.engine.download
      : undefined;
  const progress = () => download()?.progress;
  const engineStage = () => download()?.installing_engine === true;
  const part = () => (engineStage() ? llama.enginePart : llama.modelPart);
  const engineMissing = () =>
    !runtime().installed_version && !runtime().staged_version;
  const downloadBytes = () =>
    props.modelBytes + (engineMissing() ? runtime().download_bytes : 0);
  const downloadSize = () => props.size(downloadBytes());
  // Core includes the engine bytes in both counters once the weights start.
  const linkedEngineBytes = () =>
    Math.max(
      0,
      (progress()?.total_bytes ?? props.modelBytes) - props.modelBytes,
    );
  const downloadStatus = (transfer: Transfer) => {
    if (transfer.phase === "cancelling") return text.phases.cancelling;
    if (transfer.phase === "downloading")
      return engineStage() ? llama.installingEngine : llama.downloadingModel;
    return llama.partStatus(
      part(),
      transfer.phase === "installed"
        ? llama.ready
        : llama.installPhases[transfer.phase],
    );
  };
  const placement = (gpus: number[] | undefined) => {
    if (!gpus) return llama.placementUnknown;
    return gpus.length ? gpus.map((id) => `GPU ${id}`).join(" + ") : "CPU";
  };
  let actions: HTMLDivElement | undefined;
  let confirm: HTMLDialogElement | undefined;
  const confirmTitle = createUniqueId();
  const confirmHint = createUniqueId();

  function startDownload() {
    if (props.disabled) return;
    confirm?.close();
    actions?.focus();
    props.act({ kind: "download", model: props.model });
  }

  return (
    <Show when={entry()}>
      {(model) => (
        <div
          class="local-models-llama-actions"
          role="group"
          aria-label={props.model}
          tabindex="-1"
          ref={(element) => (actions = element)}
        >
          <Show when={progress()?.failure}>
            {(problem) => (
              <p role="alert">
                {downloadFailure(problem(), engineStage(), props.size)}
              </p>
            )}
          </Show>
          <div class="local-models-actions">
            <Switch>
              <Match when={running()}>
                <span data-connected="">{llama.running}</span>
                <button
                  type="button"
                  disabled={props.disabled}
                  onClick={() => props.act({ kind: "stop" })}
                >
                  {llama.stopRow}
                </button>
              </Match>
              <Match when={transition()}>
                {(current) => (
                  <>
                    <span role="status">{llama.transitions[current()]}</span>
                    <Show when={runtime().can_stop}>
                      <button
                        type="button"
                        disabled={props.pending}
                        onClick={() => props.act({ kind: "stop" })}
                      >
                        {llama.stopRow}
                      </button>
                    </Show>
                  </>
                )}
              </Match>
              <Match when={installing(progress()) && progress()}>
                {(transfer) => (
                  <>
                    <span role="status">{downloadStatus(transfer())}</span>
                    <Show
                      when={
                        canCancel(transfer()) ||
                        (engineStage() && transfer().phase === "publishing")
                      }
                    >
                      <button
                        type="button"
                        disabled={props.pending}
                        onClick={() => props.act({ kind: "cancel_download" })}
                      >
                        {text.cancel}
                      </button>
                    </Show>
                  </>
                )}
              </Match>
              <Match when={!model().installed}>
                <Show when={progress()?.phase === "cancelled"}>
                  <span class="muted">{text.phases.cancelled}</span>
                </Show>
                <button
                  type="button"
                  class={props.vramWarning ? undefined : "primary"}
                  disabled={props.disabled}
                  aria-haspopup={props.vramWarning ? "dialog" : undefined}
                  onClick={(event) => {
                    if (props.vramWarning) {
                      event.currentTarget.focus();
                      confirm?.showModal();
                    } else startDownload();
                  }}
                >
                  {progress()?.phase === "failed"
                    ? llama.retryInstall
                    : `${text.download} · ${downloadSize()}`}
                </button>
              </Match>
              <Match
                when={runtime().installed_version || runtime().staged_version}
              >
                <button
                  type="button"
                  disabled={props.disabled}
                  onClick={() =>
                    props.act({ kind: "start", model: props.model })
                  }
                >
                  {runtime().process.state === "crashed" &&
                  props.engine.loaded_model === props.model
                    ? llama.restart
                    : llama.start}
                </button>
              </Match>
              <Match when={model().installed}>
                <span class="muted">{text.catalogueInstalled}</span>
                <a href="#managed-llama" onClick={props.openEngines}>
                  {llama.installToRun}
                </a>
              </Match>
            </Switch>
            <Show
              when={
                model().installed &&
                runtime().installed_version &&
                runtime().staged_version
              }
            >
              <button
                type="button"
                disabled={props.disabled}
                onClick={() =>
                  props.act({ kind: "activate", model: props.model })
                }
              >
                {text.managed.activate}
              </button>
            </Show>
            <Show when={model().installed && runtime().can_rollback}>
              <button
                type="button"
                disabled={props.disabled}
                onClick={() =>
                  props.act({ kind: "rollback", model: props.model })
                }
              >
                {text.managed.rollback}
              </button>
            </Show>
          </div>
          <Show when={running() && props.engine.running}>
            {(details) => (
              <p class="local-models-metadata muted">
                <span>{placement(details().gpus)}</span>
                <span>
                  {llama.localAddress} <code>{details().endpoint}</code>
                </span>
              </p>
            )}
          </Show>
          <Show when={installing(progress()) && progress()}>
            {(transfer) => {
              const phaseBytes = () =>
                engineStage() ? linkedEngineBytes() : props.modelBytes;
              const downloaded = () =>
                Math.max(
                  0,
                  transfer().downloaded_bytes -
                    (engineStage() ? 0 : linkedEngineBytes()),
                );
              return (
                <>
                  <progress
                    aria-label={`${props.model} · ${part()}`}
                    max={Math.max(1, phaseBytes())}
                    value={downloaded()}
                  />
                  <p class="muted">
                    {llama.partStatus(
                      part(),
                      text.progress(
                        props.size(downloaded()),
                        props.size(phaseBytes()),
                      ),
                    )}
                    <Show when={engineStage()}>
                      {" · "}
                      {llama.modelNext(props.size(props.modelBytes))}
                    </Show>
                    <Show when={linkedEngineBytes()}>
                      {" · "}
                      {llama.downloadTotal(props.size(transfer().total_bytes))}
                    </Show>
                  </p>
                </>
              );
            }}
          </Show>
          <dialog
            class="core-dialog local-models-download-confirm"
            ref={(element) => (confirm = element)}
            aria-labelledby={confirmTitle}
            aria-describedby={confirmHint}
          >
            <div class="core-form">
              <h2 id={confirmTitle}>{llama.confirmDownload(props.model)}</h2>
              <p id={confirmHint}>{llama.vramConsequence}</p>
              <div class="core-form-actions">
                <button
                  type="button"
                  autofocus
                  onClick={() => confirm?.close()}
                >
                  {text.cancel}
                </button>
                <button
                  type="button"
                  disabled={props.disabled}
                  onClick={startDownload}
                >
                  {llama.downloadAnyway(downloadSize())}
                </button>
              </div>
            </div>
          </dialog>
        </div>
      )}
    </Show>
  );
}
