import {
  For,
  Match,
  Show,
  Switch,
  createEffect,
  createMemo,
  createSignal,
  onCleanup,
  untrack,
} from "solid-js";
import { ErrorMessage, useCore } from "../core/parts";
import type { Args, Result } from "../ipc/wire";
import type {
  Local_models_job as Job,
  Local_models_problem as Problem,
} from "../ipc/wire.generated";
import { strings } from "../strings";
import type { UsagePlace } from "./address";
import { ResourceChoice } from "./parts";
import "./local-models.css";

const text = strings.localModels;
type Action = Args<"local_models.action">;
type View = Result<"local_models.get">;
const memoryNumber = new Intl.NumberFormat(strings.locale, {
  maximumFractionDigits: 1,
});

function memorySize(bytes: number | null | undefined): string {
  if (bytes == null) return text.memoryUnknown;
  return text.gib(memoryNumber.format(bytes / 1024 ** 3));
}

function size(bytes: number): string {
  const [value, unit] =
    bytes >= 1e9 ? [bytes / 1e9, "GB"] : [bytes / 1e6, "MB"];
  return new Intl.NumberFormat(strings.locale, {
    style: "unit",
    unit: unit === "GB" ? "gigabyte" : "megabyte",
    unitDisplay: "short",
    maximumFractionDigits: 1,
  }).format(value);
}

function problemText(problem: Problem): string {
  if (problem.code === "disk_shortage")
    return text.diskShortage(size(problem.required), size(problem.available));
  if (problem.code === "store_unreadable")
    return text.storeUnreadable(problem.path);
  return text.problems[problem.code];
}

function jobTitle(job: Job): string {
  switch (job.state) {
    case "running":
      return text.phases[job.kind];
    case "succeeded":
      return job.kind === "pull"
        ? text.phases.downloaded
        : job.kind === "try"
          ? text.phases.generated
          : text.phases.deleted;
    default:
      return text.phases[job.state];
  }
}

function JobCard(props: {
  job: Job;
  disabled: boolean;
  canRetry: boolean;
  cancel: () => void;
  retry: () => void;
}) {
  return (
    <section
      class="card local-models-job"
      data-job={props.job.state}
      aria-labelledby="local-models-job"
    >
      <div class="local-models-line">
        <div class="local-models-name">
          <h3 id="local-models-job" aria-live="polite">
            {jobTitle(props.job)}
          </h3>
          <code title={props.job.tag}>{props.job.tag}</code>
        </div>
        <Show
          when={props.job.state === "running" && props.job.kind !== "delete"}
        >
          <button
            type="button"
            disabled={props.disabled}
            onClick={props.cancel}
          >
            {text.cancel}
          </button>
        </Show>
        <Show when={props.canRetry}>
          <button type="button" disabled={props.disabled} onClick={props.retry}>
            {text.retry}
          </button>
        </Show>
      </div>
      <Show
        when={
          props.job.kind === "pull" &&
          (props.job.state === "running" || props.job.state === "cancelling")
        }
      >
        <progress
          aria-labelledby="local-models-job"
          max={Math.max(1, props.job.total_bytes)}
          value={props.job.completed_bytes || undefined}
        />
        <p class="muted">
          {props.job.completed_bytes
            ? text.progress(
                size(props.job.completed_bytes),
                size(props.job.total_bytes),
              )
            : text.checking}
        </p>
      </Show>
      <Show when={props.job.problem}>
        {(problem) => <p role="alert">{problemText(problem())}</p>}
      </Show>
      <Show when={props.job.reply}>
        <pre class="local-models-reply" tabindex="0">
          {props.job.reply}
        </pre>
      </Show>
    </section>
  );
}

export function LocalModelsPage(props: {
  title: string;
  onChange: (next: Partial<UsagePlace>) => void;
}) {
  const core = useCore();
  const [view, setView] = createSignal<View>();
  const [pending, setPending] = createSignal(false);
  const [actionFailure, setActionFailure] = createSignal<{ cause: unknown }>();
  const [pollFailure, setPollFailure] = createSignal<{ cause: unknown }>();
  const [store, setStore] = createSignal("");
  const [selected, select] = createSignal<string>();
  const [prompt, setPrompt] = createSignal("");
  const [confirm, setConfirm] = createSignal<string>();

  const connected = () => view()?.state === "connected";
  const job = () => view()?.job ?? null;
  const working = createMemo(
    () => job()?.state === "running" || job()?.state === "cancelling",
  );
  const disabled = () => pending() || working();
  const installed = (tag: string) =>
    view()?.models.some((model) => model.tag === tag);
  const tryModel = () => {
    const tag = selected();
    return tag && installed(tag) ? tag : undefined;
  };
  const showStore = () =>
    connected() &&
    (view()?.models.length === 0 ||
      store() !== "" ||
      job()?.problem?.code === "store_unknown" ||
      job()?.problem?.code === "store_unreadable");

  let revision = 0;
  onCleanup(() => revision++);

  async function act(action: Action) {
    if (!core || pending()) return;
    const current = ++revision;
    setPending(true);
    setActionFailure(undefined);
    setPollFailure(undefined);
    try {
      const result = await core.localModelsAction(action);
      if (current === revision) setView(result);
    } catch (cause) {
      if (current === revision) setActionFailure({ cause });
    } finally {
      if (current === revision) setPending(false);
    }
  }

  createEffect(
    () => core?.connection().state === "live",
    (live) => {
      if (live) void untrack(() => act({ action: "refresh" }));
      else {
        revision++;
        setPending(false);
        setView(undefined);
        setActionFailure(undefined);
        setPollFailure(undefined);
      }
    },
  );

  createEffect(working, (running) => {
    if (!core || !running) return;
    let disposed = false;
    let timer: ReturnType<typeof setTimeout>;
    const poll = async () => {
      const current = revision;
      try {
        const result = await core.localModels();
        if (!disposed && current === revision && !pending()) {
          setView(result);
          setPollFailure(undefined);
        }
      } catch (cause) {
        if (!disposed && current === revision && !pending())
          setPollFailure({ cause });
      } finally {
        if (!disposed) timer = setTimeout(() => void poll(), 400);
      }
    };
    timer = setTimeout(() => void poll(), 400);
    return () => {
      disposed = true;
      clearTimeout(timer);
    };
  });

  const download = (tag: string) => {
    const modelStore = store().trim();
    void act({
      action: "pull",
      tag,
      ...(modelStore ? { model_store: modelStore } : {}),
    });
  };

  const runtimeStatus = () => {
    if (!core) return text.demo;
    const state = view()?.state;
    if (state) return text[state];
    return core.connection().state === "live" ? text.unchecked : text.offline;
  };

  return (
    <div class="usage local-models" data-usage="local-models">
      <div class="usage-head">
        <h2 id="section-title" tabindex="-1">
          {props.title}
        </h2>
      </div>
      <div class="usage-controls">
        <ResourceChoice
          value="local-models"
          onChange={(part) => props.onChange({ part })}
        />
      </div>
      <section
        class="card local-models-runtime"
        aria-labelledby="local-models-runtime"
      >
        <div class="local-models-line">
          <div class="local-models-name">
            <h3 id="local-models-runtime">{text.runtimeName}</h3>
            <p role="status" data-connected={connected() ? "" : undefined}>
              {runtimeStatus()}
              <Show when={view()?.version}>
                {(version) => <span class="muted"> · {version()}</span>}
              </Show>
            </p>
          </div>
          <div class="local-models-actions">
            <Switch>
              <Match when={connected()}>
                <button
                  type="button"
                  disabled={disabled()}
                  onClick={() => void act({ action: "refresh" })}
                >
                  {text.refresh}
                </button>
                <button
                  type="button"
                  disabled={disabled()}
                  onClick={() => void act({ action: "disconnect" })}
                >
                  {text.disconnect}
                </button>
              </Match>
              <Match when={view()?.state === "available"}>
                <button
                  class="primary"
                  type="button"
                  disabled={pending()}
                  onClick={() => void act({ action: "connect" })}
                >
                  {text.connect}
                </button>
              </Match>
              <Match
                when={
                  core?.connection().state === "live" &&
                  view()?.state !== "unsupported"
                }
              >
                <button
                  type="button"
                  disabled={pending()}
                  onClick={() => void act({ action: "refresh" })}
                >
                  {text.refresh}
                </button>
              </Match>
            </Switch>
          </div>
        </div>
        <Show when={view()?.state === "unavailable"}>
          <p class="muted">{text.install}</p>
          <a
            href="https://docs.ollama.com/linux"
            target="_blank"
            rel="noopener noreferrer"
          >
            {text.linuxGuide}
          </a>
        </Show>
        <Show when={view()?.problem}>
          {(problem) => <p role="alert">{problemText(problem())}</p>}
        </Show>
        <Show when={actionFailure() ?? pollFailure()}>
          {(problem) => <ErrorMessage error={problem().cause} />}
        </Show>
      </section>

      <Show when={job()}>
        {(current) => (
          <JobCard
            job={current()}
            disabled={pending()}
            canRetry={
              connected() &&
              current().kind === "pull" &&
              (current().state === "failed" ||
                current().state === "cancelled") &&
              !installed(current().tag)
            }
            cancel={() => void act({ action: "cancel", job_id: current().id })}
            retry={() => download(current().tag)}
          />
        )}
      </Show>

      <Show when={connected()}>
        <section
          class="card local-models-list"
          aria-labelledby="local-models-installed"
        >
          <h3 id="local-models-installed">{text.installed}</h3>
          <ul>
            <For
              each={view()?.models}
              fallback={<li class="muted">{text.empty}</li>}
            >
              {(model) => (
                <li>
                  <div class="local-models-line">
                    <div class="local-models-name">
                      <code title={model.tag}>{model.tag}</code>
                      <p class="muted">{size(model.bytes)}</p>
                    </div>
                    <div class="local-models-actions">
                      <button
                        type="button"
                        disabled={disabled()}
                        onClick={() => {
                          select(model.tag);
                          setConfirm(undefined);
                        }}
                      >
                        {text.try}
                      </button>
                      <button
                        type="button"
                        disabled={disabled()}
                        onClick={() => setConfirm(model.tag)}
                      >
                        {text.delete}
                      </button>
                    </div>
                  </div>
                  <Show when={confirm() === model.tag}>
                    <form
                      class="local-models-confirm"
                      onSubmit={(event) => {
                        event.preventDefault();
                        setConfirm(undefined);
                        void act({ action: "delete", tag: model.tag });
                      }}
                    >
                      <p>{text.confirmDelete}</p>
                      <div class="local-models-actions">
                        <button
                          type="button"
                          onClick={() => setConfirm(undefined)}
                        >
                          {text.cancel}
                        </button>
                        <button type="submit" disabled={disabled()}>
                          {text.delete}
                        </button>
                      </div>
                    </form>
                  </Show>
                </li>
              )}
            </For>
          </ul>
          <Show when={tryModel()}>
            {(tag) => (
              <form
                class="local-models-prompt"
                onSubmit={(event) => {
                  event.preventDefault();
                  if (prompt().trim() && !disabled())
                    void act({ action: "try", tag: tag(), prompt: prompt() });
                }}
              >
                <label for="local-models-prompt">
                  {text.prompt} · <code>{tag()}</code>
                </label>
                <textarea
                  id="local-models-prompt"
                  rows={3}
                  maxlength={4096}
                  value={prompt()}
                  onInput={(event) => setPrompt(event.currentTarget.value)}
                />
                <button
                  class="primary"
                  type="submit"
                  disabled={disabled() || !prompt().trim()}
                >
                  {text.send}
                </button>
              </form>
            )}
          </Show>
        </section>
      </Show>

      <Show when={view()?.catalogue.length}>
        <section
          class="card local-models-list"
          aria-labelledby="local-models-catalogue"
        >
          <h3 id="local-models-catalogue">{text.catalogue}</h3>
          <p class="local-models-metadata muted">
            <span>
              {text.availableRam(memorySize(view()?.ram_available_bytes))}
            </span>
            <span>
              {text.availableVram(memorySize(view()?.vram_available_bytes))}
            </span>
          </p>
          <p class="muted">{text.memoryHint}</p>
          <Show when={showStore()}>
            <div class="local-models-store">
              <label for="local-models-store">{text.store}</label>
              <input
                id="local-models-store"
                type="text"
                value={store()}
                maxlength={4096}
                autocomplete="off"
                spellcheck={false}
                aria-describedby="local-models-store-help"
                onInput={(event) => setStore(event.currentTarget.value)}
              />
              <p id="local-models-store-help" class="muted">
                {text.storeHint}
              </p>
            </div>
          </Show>
          <ul>
            <For each={view()?.catalogue}>
              {(model) => (
                <li class="local-models-line">
                  <div class="local-models-name">
                    <a
                      href={model.source}
                      target="_blank"
                      rel="noopener noreferrer"
                    >
                      <code title={model.tag}>{model.tag}</code>
                    </a>
                    <p class="local-models-metadata muted">
                      <span>{model.publisher}</span>
                      <span>{model.licence}</span>
                      <span>{size(model.download_bytes)}</span>
                      <span>
                        {text.context}{" "}
                        {model.context_tokens.toLocaleString(strings.locale)}
                      </span>
                    </p>
                    <p class="muted">
                      <Show when={model.tools_declared} fallback={text.toolsNo}>
                        {model.tools_verified
                          ? text.toolsVerified
                          : text.toolsUnverified}
                      </Show>
                    </p>
                    <p class="local-models-metadata">
                      <strong data-memory-fit={model.fit}>
                        {text.fit[model.fit]}
                      </strong>
                      <span class="muted">
                        {text.memoryNeed(memorySize(model.memory_bytes))}
                      </span>
                    </p>
                  </div>
                  <Show
                    when={!installed(model.tag)}
                    fallback={
                      <span class="muted">{text.catalogueInstalled}</span>
                    }
                  >
                    <Show when={connected()}>
                      <button
                        type="button"
                        disabled={disabled()}
                        onClick={() => download(model.tag)}
                      >
                        {text.download}
                      </button>
                    </Show>
                  </Show>
                </li>
              )}
            </For>
          </ul>
        </section>
      </Show>
    </div>
  );
}
