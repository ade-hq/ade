import { Show } from "solid-js";
import type { Args } from "../ipc/wire";
import type {
  Local_models_engine as EngineRow,
  Local_models_managed as Managed,
  Local_models_managed_failure as Failure,
  Local_models_managed_install as Install,
} from "../ipc/wire.generated";
import { strings } from "../strings";
import { EngineFacts } from "./Engines";

const text = strings.localModels.managed;
type Action = Args<"local_models.action">;

export function installing(install: Install | null | undefined): boolean {
  return (
    install != null &&
    !["installed", "cancelled", "failed"].includes(install.phase)
  );
}

export function managedFailure(engine: Managed | null | undefined) {
  return (
    engine?.install?.failure ??
    engine?.failure ??
    (engine?.process.state === "failed" ? engine.process.failure : null)
  );
}

function failureText(failure: Failure, size: (bytes: number) => string) {
  return failure.code === "disk_shortage"
    ? text.diskShortage(size(failure.required), size(failure.available))
    : text.failures[failure.code];
}

export function ManagedOllama(props: {
  engine: Managed;
  disabled: boolean;
  pending: boolean;
  act: (action: Action) => void;
  size: (bytes: number) => string;
  /** The Ollama row of the Engines snapshot, when core sends one (local-engines.md 2.1). */
  row?: EngineRow;
}) {
  const install = () => props.engine.install;
  // The row carries the package store's state (local-engines.md 2.1): an
  // installed Ollama that is not running, stopped or after a failed start, is
  // offered Start, not Install (ADE-24).
  const installedIdle = () =>
    props.row?.install === "installed" && props.row.process !== "running";
  const running = () => props.engine.process.state === "running";
  const crashed = () => props.engine.process.state === "crashed";
  // A start in progress that Stop can end; an older core never sends it.
  const canStop = () => props.engine.can_stop === true;
  const staged = () => props.engine.staged_version;
  const stagedFailed = () => props.engine.staged_failed === true;
  const installed = () => props.engine.installed_version;
  const status = () => {
    const transition = props.engine.transition;
    if (transition) return text[transition];
    const job = install();
    if (job && job.phase !== "installed") return text.phases[job.phase];
    if (running()) return text.running;
    if (crashed()) return text.crashed;
    return installed() || staged() ? text.ready : text.missing;
  };
  const version = () => {
    const process = props.engine.process;
    return process.state === "running" || process.state === "crashed"
      ? process.version
      : (installed() ?? staged() ?? props.engine.pin_version);
  };
  const canCancel = () => {
    const phase = install()?.phase;
    return (
      phase === "downloading" || phase === "verifying" || phase === "extracting"
    );
  };
  const alert = (failure: Failure) => {
    const process = props.engine.process;
    return stagedFailed() &&
      failure.code === "readiness" &&
      process.state === "running"
      ? text.updateRestored(process.version)
      : failureText(failure, props.size);
  };

  return (
    <section class="local-models-managed" aria-labelledby="managed-ollama">
      <div class="local-models-line">
        <div class="local-models-name">
          <h4 id="managed-ollama">{text.title}</h4>
          <p>
            <span role="status" data-connected={running() ? "" : undefined}>
              {status()}
            </span>
            <span class="muted"> · {version()}</span>
          </p>
          <Show when={installed() && staged()}>
            {(version) => (
              <p class="muted">
                {stagedFailed()
                  ? text.updateFailed(version())
                  : text.updateReady(version())}
              </p>
            )}
          </Show>
          <Show when={props.row}>{(row) => <EngineFacts row={row()} />}</Show>
          <Show when={managedFailure(props.engine)}>
            {(current) => <p role="alert">{alert(current())}</p>}
          </Show>
        </div>
        <div class="local-models-actions">
          <Show
            when={
              props.engine.can_install &&
              !installedIdle() &&
              !running() &&
              !crashed() &&
              !installing(install())
            }
          >
            <button
              type="button"
              disabled={props.disabled}
              onClick={() => props.act({ action: "install_managed" })}
            >
              {text.install(props.size(props.engine.download_bytes))}
            </button>
          </Show>
          <Show
            when={
              !running() &&
              !canStop() &&
              (installed() || staged() || installedIdle())
            }
          >
            <button
              class="primary"
              type="button"
              disabled={props.disabled}
              onClick={() => props.act({ action: "start_managed" })}
            >
              {crashed() ? text.restart : text.start}
            </button>
          </Show>
          <Show when={installed() && staged() && !stagedFailed()}>
            <button
              type="button"
              disabled={props.disabled}
              onClick={() => props.act({ action: "activate_managed" })}
            >
              {text.activate}
            </button>
          </Show>
          <Show when={running() || crashed() || canStop()}>
            <button
              type="button"
              disabled={canStop() ? props.pending : props.disabled}
              onClick={() => props.act({ action: "stop_managed" })}
            >
              {text.stop}
            </button>
          </Show>
          <Show when={props.engine.can_rollback}>
            <button
              type="button"
              disabled={props.disabled}
              onClick={() => props.act({ action: "rollback_managed" })}
            >
              {text.rollback}
            </button>
          </Show>
          <Show when={canCancel()}>
            <button
              type="button"
              disabled={props.pending}
              onClick={() => props.act({ action: "cancel_install" })}
            >
              {strings.localModels.cancel}
            </button>
          </Show>
        </div>
      </div>
      <Show when={installing(install()) && install()}>
        {(progress) => (
          <>
            <progress
              aria-label={text.title}
              max={Math.max(1, progress().total_bytes)}
              value={progress().downloaded_bytes}
            />
            <p class="muted">
              {strings.localModels.progress(
                props.size(progress().downloaded_bytes),
                props.size(progress().total_bytes),
              )}
            </p>
          </>
        )}
      </Show>
      <Show when={props.engine.storage_path}>
        {(path) => (
          <details class="local-models-storage">
            <summary>{text.storage}</summary>
            <p>{text.removeHint}</p>
            <code>{path()}</code>
          </details>
        )}
      </Show>
    </section>
  );
}
