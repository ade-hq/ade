import { Show } from "solid-js";
import type { Args } from "../ipc/wire";
import type {
  Local_models_managed as Managed,
  Local_models_managed_failure as Failure,
  Local_models_managed_install as Install,
} from "../ipc/wire.generated";
import { strings } from "../strings";

const text = strings.localModels.managed;
type Action = Args<"local_models.action">;

export function installing(install: Install | null | undefined): boolean {
  return (
    install != null &&
    !["installed", "cancelled", "failed"].includes(install.phase)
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
}) {
  const install = () => props.engine.install;
  const running = () => props.engine.process.state === "running";
  const crashed = () => props.engine.process.state === "crashed";
  const staged = () => props.engine.staged_version;
  const installed = () => props.engine.installed_version;
  const failure = () => {
    const process = props.engine.process;
    return (
      install()?.failure ??
      props.engine.failure ??
      (process.state === "failed" ? process.failure : null)
    );
  };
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
            <p class="muted">{text.updateReady(staged() ?? "")}</p>
          </Show>
        </div>
        <div class="local-models-actions">
          <Show
            when={
              props.engine.can_install &&
              !running() &&
              !crashed() &&
              !installing(install())
            }
          >
            <button
              class="primary"
              type="button"
              disabled={props.disabled}
              onClick={() => props.act({ action: "install_managed" })}
            >
              {text.install(props.size(props.engine.download_bytes))}
            </button>
          </Show>
          <Show when={!running() && (installed() || staged())}>
            <button
              class="primary"
              type="button"
              disabled={props.disabled}
              onClick={() => props.act({ action: "start_managed" })}
            >
              {crashed() ? text.restart : text.start}
            </button>
          </Show>
          <Show when={installed() && staged()}>
            <button
              type="button"
              disabled={props.disabled}
              onClick={() => props.act({ action: "activate_managed" })}
            >
              {text.activate}
            </button>
          </Show>
          <Show when={running() || crashed()}>
            <button
              type="button"
              disabled={props.disabled}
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
      <Show when={failure()}>
        {(current) => <p role="alert">{failureText(current(), props.size)}</p>}
      </Show>
    </section>
  );
}
