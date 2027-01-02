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
import type { JSX } from "@solidjs/web";
import { ErrorMessage, createAnswerView, useCore } from "../core/parts";
import type { Args, Result } from "../ipc/wire";
import type {
  Local_models_fit_profile as FitProfile,
  Local_models_job as Job,
  Local_models_licence_exclusion as LicenceExclusion,
  Local_models_llama_command as LlamaCommand,
  Local_models_memory_fit as MemoryFit,
  Local_models_problem as Problem,
  Local_models_reviewed_fit as ReviewedFit,
  Local_models_reviewed_model as ReviewedModel,
} from "../ipc/wire.generated";
import { language, strings } from "../strings";
import { installRunning } from "./engine-rows";
import { EngineFacts, Engines, SimpleEngines } from "./Engines";
import { formatDecimalSize, formatVramSize } from "./local-model-size";
import { collapsedLength, orderModels } from "./model-order";
import { LlamaModelActions, ManagedLlama } from "./ManagedLlama";
import { installing, managedFailure, ManagedOllama } from "./ManagedOllama";
import "./local-models.css";

const text = strings.localModels;
type Action = Args<"local_models.action">;
type View = Result<"local_models.get">;
function decimalSize(bytes: number | null | undefined): string {
  return bytes == null
    ? text.memoryUnknown
    : formatDecimalSize(bytes, language());
}

function vramSize(
  bytes: number | null | undefined,
  minimumFractionDigits = 0,
): string {
  return bytes == null
    ? text.memoryUnknown
    : formatVramSize(bytes, language(), minimumFractionDigits);
}

function fitLabel(profile: FitProfile): string {
  switch (profile.kind) {
    case "gpu": {
      const memory = vramSize(profile.vram_gib * 1024 ** 3);
      return profile.cards === 1
        ? text.oneGpu(memory)
        : text.severalGpus(profile.cards, memory);
    }
    case "ram":
      return text.needsRam(decimalSize(profile.ram_gib * 1024 ** 3));
    case "unified":
      return text.needsUnified(decimalSize(profile.ram_gib * 1024 ** 3));
    case "server":
      return text.serverRam(decimalSize(profile.ram_gib * 1024 ** 3));
  }
}

function packageSize(pack: ReviewedModel["packages"][number]): number {
  return pack.files.reduce((total, file) => total + file.bytes, 0);
}

function requiredModelBytes(model: ReviewedModel): number {
  return model.packages.reduce(
    (total, pack) => total + (pack.optional ? 0 : packageSize(pack)),
    0,
  );
}

function needsVram(model: ReviewedModel): boolean {
  return model.profiles.every((profile) => profile.kind === "gpu");
}

function verdictLabel(fit: MemoryFit, needsVram: boolean) {
  return fit === "insufficient" && !needsVram
    ? text.fit.insufficient
    : text.reviewedFit[fit];
}

function ReviewedModelItem(props: {
  model: ReviewedModel;
  result?: ReviewedFit;
  /** Whether the catalogue order recommends this model for this computer. */
  recommended?: boolean;
  actions?: JSX.Element;
}) {
  const model = () => props.model;
  const verdict = () => props.result?.fit ?? "unknown";
  const primaryFit = () => model().profiles[0];
  return (
    <li>
      <details class="local-models-review">
        <summary>
          <strong>{model().name}</strong>
          <Show when={props.recommended}>
            <span data-recommended>{text.recommended}</span>
          </Show>
          <span class="local-models-metadata muted">
            <span>{model().variant}</span>
            <span>{model().model.licence}</span>
            <span>
              {text.variantSize(decimalSize(requiredModelBytes(model())))}
            </span>
          </span>
          <Show when={primaryFit()}>
            {(fit) => <span>{fitLabel(fit())}</span>}
          </Show>
          <span data-memory-fit={verdict()}>
            {verdictLabel(verdict(), needsVram(model()))}
          </span>
          <Show when={model().engine}>
            {(engine) => (
              <span class="muted">{text.reviewedEngine(engine())}</span>
            )}
          </Show>
        </summary>
        <div class="local-models-review-detail">
          <p>
            {text.maxContext(
              model().context_tokens.toLocaleString(strings.locale),
            )}
          </p>
          <div>
            <strong>
              {text.fitContext((4096).toLocaleString(strings.locale))}
            </strong>
            <For each={model().profiles}>
              {(fit, index) => (
                <>
                  <Show when={index() > 0}>
                    <p class="muted">{text.fitAlternative}</p>
                  </Show>
                  <p>
                    {fitLabel(fit)}
                    <Show when={fit.kind === "gpu" && fit.split_percent}>
                      {(split) => (
                        <>
                          {" · "}
                          <span class="muted">
                            <For each={split()}>
                              {(percent, card) => (
                                <>
                                  {card() > 0 && ", "}
                                  <span class="local-models-nowrap">
                                    {text.gpuSplit(card() + 1, percent)}
                                  </span>
                                </>
                              )}
                            </For>
                          </span>
                        </>
                      )}
                    </Show>
                  </p>
                  <Show when={props.result?.placements[index()]}>
                    {(result) => (
                      <p data-memory-fit={result()}>
                        {verdictLabel(result(), fit.kind === "gpu")}
                      </p>
                    )}
                  </Show>
                </>
              )}
            </For>
          </div>
          <p>
            <a
              href={`https://huggingface.co/${model().model.repository}/blob/${model().model.revision}/README.md`}
              target="_blank"
              rel="noopener noreferrer"
            >
              {text.modelCard}
            </a>
          </p>
          <For each={model().packages}>
            {(pack) => (
              <p>
                <a
                  href={`https://huggingface.co/${pack.repository}/tree/${pack.revision}`}
                  target="_blank"
                  rel="noopener noreferrer"
                >
                  {pack.optional
                    ? text.optionalFiles(decimalSize(packageSize(pack)))
                    : text.pinnedFiles}
                </a>
                {" · "}
                <span class="muted local-models-nowrap">{pack.licence}</span>
              </p>
            )}
          </For>
        </div>
      </details>
      {props.actions}
    </li>
  );
}

function ReviewedCatalogue(props: {
  models: ReviewedModel[];
  fit?: View["reviewed_fit"];
  gpus?: View["gpu_memory"];
  ram?: View["ram_available_bytes"];
  disk?: number;
  exclusions?: LicenceExclusion[];
  modelActions?: (model: ReviewedModel) => JSX.Element;
  additionalCount: number;
  additionalControls: JSX.Element;
  additionalRows: JSX.Element;
}) {
  const [expanded, setExpanded] = createSignal(false);
  // Models that fit this computer come first (local-models.md, Catalogue and
  // hardware fit), and the collapsed catalogue reaches the recommended one.
  const order = createMemo(() => orderModels(props.models, props.fit));
  const shown = () =>
    expanded()
      ? order().models
      : order().models.slice(0, collapsedLength(order()));
  const count = () => props.models.length + props.additionalCount;
  return (
    <section class="card local-models-list" aria-labelledby="reviewed-models">
      <h3 id="reviewed-models">{text.catalogue}</h3>
      <Show when={count()}>
        <p class="muted">{text.fitEstimate}</p>
        <Show when={order().fitting > 0}>
          <p class="muted">{text.fitOrder}</p>
        </Show>
        <Show
          when={props.gpus?.length || props.ram != null || props.disk != null}
        >
          <p class="local-models-metadata muted">
            <For each={props.gpus}>
              {(gpu, index) => (
                <span>
                  {text.gpuMemory(
                    index() + 1,
                    vramSize(gpu.available_bytes, 1),
                    vramSize(gpu.total_bytes),
                  )}
                </span>
              )}
            </For>
            <Show when={props.ram != null}>
              <span>{text.availableRam(decimalSize(props.ram))}</span>
            </Show>
            <Show when={props.disk != null}>
              <span>{text.llama.freeDisk(decimalSize(props.disk))}</span>
            </Show>
          </p>
        </Show>
        <Show when={expanded()}>{props.additionalControls}</Show>
        <ul id="reviewed-model-list">
          <For each={shown()}>
            {(model) => (
              <ReviewedModelItem
                model={model}
                result={props.fit?.[model.name]}
                recommended={order().first === model}
                actions={props.modelActions?.(model)}
              />
            )}
          </For>
          <Show when={expanded()}>{props.additionalRows}</Show>
        </ul>
      </Show>
      <Show
        when={
          props.models.length > collapsedLength(order()) ||
          props.additionalCount
        }
      >
        <button
          type="button"
          aria-expanded={expanded() ? "true" : "false"}
          aria-controls="reviewed-model-list"
          onClick={() => setExpanded(!expanded())}
        >
          {expanded() ? text.catalogueFewer : text.catalogueMore(count())}
        </button>
      </Show>
      <Show when={props.exclusions?.length}>
        <details class="local-models-exclusions">
          <summary>{text.catalogueExcluded}</summary>
          <ul>
            <For each={props.exclusions}>
              {(model) => (
                <li>
                  <strong>{model.name}</strong>
                  <For each={model.sources}>
                    {(source) => (
                      <p>
                        <a
                          href={`https://huggingface.co/${source.repository}/tree/${source.revision}`}
                          target="_blank"
                          rel="noopener noreferrer"
                        >
                          {source.licence}
                        </a>
                      </p>
                    )}
                  </For>
                </li>
              )}
            </For>
          </ul>
        </details>
      </Show>
    </section>
  );
}

function problemText(problem: Problem): string {
  if (problem.code === "disk_shortage")
    return text.diskShortage(
      decimalSize(problem.required),
      decimalSize(problem.available),
    );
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
                decimalSize(props.job.completed_bytes),
                decimalSize(props.job.total_bytes),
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

export function LocalModelsPage(props: { title: string }) {
  const core = useCore();
  const [view, setView] = createSignal<View>();
  const [pending, setPending] = createSignal(false);
  const [actionFailure, setActionFailure] = createSignal<{
    cause: unknown;
    /** What was pressed; none for the page's own reading. */
    control: string | undefined;
  }>();
  const answer = createAnswerView(actionFailure, pending, { marked: true });
  const [pollFailure, setPollFailure] = createSignal<{ cause: unknown }>();
  const [store, setStore] = createSignal("");
  const [selected, select] = createSignal<string>();
  const [prompt, setPrompt] = createSignal("");
  const [confirm, setConfirm] = createSignal<string>();
  const [enginesExpanded, setEnginesExpanded] = createSignal(false);

  const connected = () => view()?.state === "connected";
  const managed = () => view()?.managed;
  const llama = () => view()?.llama;
  const llamaRuntime = () => llama()?.runtime;
  const mergedCatalogue = () => llama() !== undefined;
  const usingManaged = () => view()?.using_managed === true;
  const externalShown = () => !usingManaged();
  // ADE-24: an Ollama or llama-server row shows inside the block that keeps
  // its actions, so each engine appears once; without that block it stays a
  // row under «Простые движки».
  const engineRow = (engine: "ollama" | "llama_server") =>
    view()?.engines?.find((row) => row.engine === engine);
  const ollamaRow = () =>
    managed() || externalShown() ? engineRow("ollama") : undefined;
  const llamaRow = () => (llama() ? engineRow("llama_server") : undefined);
  const hostedEngines = () =>
    [ollamaRow(), llamaRow()].flatMap((row) => (row ? [row.engine] : []));
  const job = () => view()?.job ?? null;
  const ollamaWorking = createMemo(
    () =>
      job()?.state === "running" ||
      job()?.state === "cancelling" ||
      Boolean(managed()?.transition) ||
      installing(managed()?.install),
  );
  const llamaWorking = createMemo(
    () =>
      Boolean(llamaRuntime()?.transition) ||
      installing(llamaRuntime()?.install),
  );
  const working = createMemo(
    () =>
      ollamaWorking() ||
      llamaWorking() ||
      installing(llama()?.download?.progress),
  );
  const enginesNeedAttention = createMemo(() => {
    const engine = managed();
    return Boolean(
      ollamaWorking() ||
      view()?.models.length ||
      view()?.problem ||
      job()?.problem ||
      engine?.staged_version ||
      engine?.process.state === "crashed" ||
      managedFailure(engine) ||
      llamaWorking() ||
      (llamaRuntime()?.staged_version &&
        (llamaRuntime()?.installed_version || llamaRuntime()?.install)) ||
      llamaRuntime()?.process.state === "running" ||
      llamaRuntime()?.process.state === "crashed" ||
      managedFailure(llamaRuntime()),
    );
  });
  // ADE-24: a row that installs, changes state or runs keeps the snapshot
  // fresh, so a Strata or vLLM process that stops is seen like a managed one.
  const enginesWorking = createMemo(() =>
    Boolean(
      view()?.engines?.some(
        (row) =>
          row.install === "installing" ||
          installRunning(row.progress) ||
          row.transition ||
          row.process === "running",
      ),
    ),
  );
  const polling = createMemo(
    () =>
      working() ||
      enginesWorking() ||
      managed()?.process.state === "running" ||
      llama()?.runtime.process.state === "running",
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
    !usingManaged() &&
    (view()?.models.length === 0 ||
      store() !== "" ||
      job()?.problem?.code === "store_unknown" ||
      job()?.problem?.code === "store_unreadable");

  let revision = 0;
  onCleanup(() => revision++);

  function updateView(next: View) {
    setView((current) =>
      current?.reviewed_catalogue || current?.licence_exclusions
        ? {
            ...next,
            reviewed_catalogue:
              current.reviewed_catalogue ?? next.reviewed_catalogue,
            licence_exclusions:
              current.licence_exclusions ?? next.licence_exclusions,
          }
        : next,
    );
  }

  /** `control` names what was pressed; the page's own reading names nothing. */
  async function act(action: Action, control?: string) {
    if (!core || pending()) return;
    if (control) answer.pressed(control);
    const current = ++revision;
    setPending(true);
    setActionFailure(undefined);
    setPollFailure(undefined);
    try {
      const result = await core.localModelsAction(action);
      if (current === revision) updateView(result);
    } catch (cause) {
      if (current === revision) setActionFailure({ cause, control });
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

  createEffect(polling, (running) => {
    if (!core || !running) return;
    let disposed = false;
    let timer: ReturnType<typeof setTimeout>;
    const poll = async () => {
      const current = revision;
      try {
        const result = await core.localModels();
        if (!disposed && current === revision && !pending()) {
          updateView(result);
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

  const download = (tag: string, control: string) => {
    const modelStore = usingManaged() ? "" : store().trim();
    void act(
      {
        action: "pull",
        tag,
        ...(modelStore ? { model_store: modelStore } : {}),
      },
      control,
    );
  };

  const openEngines = () => setEnginesExpanded(true);

  const llamaAction = (control: string) => (command: LlamaCommand) => {
    if (
      command.kind === "start" ||
      command.kind === "activate" ||
      command.kind === "rollback"
    ) {
      openEngines();
    }
    void act({ action: "llama", command }, control);
  };
  const failed = (control?: string) => {
    const failure = actionFailure();
    return failure?.control === control ? failure : undefined;
  };
  const refusal = (control: string) => (
    <Show when={failed(control)}>
      {(problem) => (
        <ErrorMessage error={problem().cause} place={answer.place} />
      )}
    </Show>
  );

  const runtimeStatus = () => {
    if (!core) return text.demo;
    const state = view()?.state;
    // The schema keeps `unsupported` for older cores; this one never sends it.
    if (state) return state === "unsupported" ? text.error : text[state];
    return core.connection().state === "live" ? text.unchecked : text.offline;
  };

  const ollamaControls = (merged: boolean) => (
    <>
      <Show when={!merged}>
        <p class="local-models-metadata muted">
          <span>
            {text.availableRam(decimalSize(view()?.ram_available_bytes))}
          </span>
          <span>
            {text.availableVram(vramSize(view()?.vram_available_bytes, 1))}
          </span>
        </p>
        <p class="muted">{text.memoryHint}</p>
      </Show>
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
    </>
  );

  const ollamaRows = (merged: boolean) => (
    <For each={view()?.catalogue}>
      {(model) => (
        <li class="local-models-line">
          <div class="local-models-name">
            <a href={model.source} target="_blank" rel="noopener noreferrer">
              <code title={model.tag}>{model.tag}</code>
            </a>
            <p class="local-models-metadata muted">
              <Show when={merged}>
                <span>{text.reviewedEngine(text.runtimeName)}</span>
              </Show>
              <span>{model.publisher}</span>
              <span>{model.licence}</span>
              <span>{decimalSize(model.download_bytes)}</span>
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
              <strong data-memory-fit={model.fit}>{text.fit[model.fit]}</strong>
              <span class="muted">
                {text.memoryNeed(
                  decimalSize(model.memory_bytes),
                  vramSize(model.memory_bytes),
                )}
              </span>
            </p>
          </div>
          <Show
            when={!installed(model.tag)}
            fallback={<span class="muted">{text.catalogueInstalled}</span>}
          >
            <Show when={connected()}>
              <button
                type="button"
                disabled={disabled()}
                onClick={() => download(model.tag, `pull:${model.tag}`)}
              >
                {text.download}
              </button>
            </Show>
          </Show>
          {refusal(`pull:${model.tag}`)}
        </li>
      )}
    </For>
  );

  return (
    <div class="usage local-models" data-usage="local-models">
      <div class="usage-head">
        <h2 id="section-title" tabindex="-1">
          {props.title}
        </h2>
      </div>
      <Show when={failed() ?? pollFailure()}>
        {(problem) => <ErrorMessage error={problem().cause} />}
      </Show>
      <Show
        when={
          view()?.reviewed_catalogue?.length ||
          view()?.licence_exclusions?.length ||
          (mergedCatalogue() && view()?.catalogue.length)
        }
      >
        <ReviewedCatalogue
          models={view()?.reviewed_catalogue ?? []}
          fit={view()?.reviewed_fit}
          gpus={view()?.gpu_memory}
          ram={view()?.ram_available_bytes}
          disk={llama()?.disk_available_bytes}
          exclusions={view()?.licence_exclusions}
          modelActions={(model) => (
            <Show
              when={llama()}
              fallback={
                <Show when={mergedCatalogue() && model.engine === "llama.cpp"}>
                  <p class="muted">{text.llama.unavailable}</p>
                </Show>
              }
            >
              {(engine) => (
                <>
                  <LlamaModelActions
                    model={model.name}
                    modelBytes={requiredModelBytes(model)}
                    vramWarning={
                      needsVram(model) &&
                      view()?.reviewed_fit?.[model.name]?.fit === "insufficient"
                    }
                    engine={engine()}
                    disabled={disabled()}
                    pending={pending()}
                    act={llamaAction(`model:${model.name}`)}
                    openEngines={openEngines}
                    size={decimalSize}
                  />
                  {refusal(`model:${model.name}`)}
                </>
              )}
            </Show>
          )}
          additionalCount={
            mergedCatalogue() ? (view()?.catalogue.length ?? 0) : 0
          }
          additionalControls={
            <Show when={mergedCatalogue() && view()?.catalogue.length}>
              {ollamaControls(true)}
            </Show>
          }
          additionalRows={
            <Show when={mergedCatalogue()}>{ollamaRows(true)}</Show>
          }
        />
      </Show>
      <Show when={view()?.engines}>
        {(rows) => (
          <Engines
            rows={rows()}
            devices={view()?.devices}
            keptFree={view()?.gpu_kept_free}
            owner={core?.terminalClient()?.welcome.principal.kind === "owner"}
            models={view()?.reviewed_catalogue ?? []}
            pending={pending()}
            act={(action, control) => void act(action, control)}
            refusal={refusal}
            refused={(control) => Boolean(failed(control))}
            size={decimalSize}
          />
        )}
      </Show>
      <details
        class="card local-models-engines"
        open={enginesNeedAttention() || enginesExpanded()}
      >
        <summary
          id="local-models-runtime"
          aria-disabled={enginesNeedAttention() ? "true" : undefined}
          onClick={(event) => {
            event.preventDefault();
            if (!enginesNeedAttention()) setEnginesExpanded((open) => !open);
          }}
        >
          {text.simpleEngines}
        </summary>
        <div class="local-models-engine-content">
          <section aria-labelledby="local-models-runtime">
            <Show when={view()?.engines}>
              {(rows) => (
                <SimpleEngines
                  rows={rows()}
                  hosted={hostedEngines()}
                  devices={view()?.devices}
                  size={decimalSize}
                />
              )}
            </Show>
            <Show when={llama()}>
              {(engine) => (
                <>
                  <ManagedLlama
                    engine={engine()}
                    disabled={disabled()}
                    pending={pending()}
                    act={llamaAction("llama")}
                    size={decimalSize}
                    row={llamaRow()}
                  />
                  {refusal("llama")}
                </>
              )}
            </Show>
            <Show when={managed()}>
              {(engine) => (
                <>
                  <ManagedOllama
                    engine={engine()}
                    disabled={disabled()}
                    pending={pending()}
                    act={(action) => void act(action, "ollama")}
                    size={decimalSize}
                    row={ollamaRow()}
                  />
                  {refusal("ollama")}
                </>
              )}
            </Show>
            <Show when={externalShown()}>
              <div class="local-models-line">
                <div class="local-models-name">
                  <strong>
                    {managed() ? text.external : text.runtimeName}
                  </strong>
                  <p
                    role="status"
                    data-connected={connected() ? "" : undefined}
                  >
                    {runtimeStatus()}
                    <Show when={view()?.version}>
                      {(version) => <span class="muted"> · {version()}</span>}
                    </Show>
                  </p>
                  <Show when={!managed() && ollamaRow()}>
                    {(row) => <EngineFacts row={row()} />}
                  </Show>
                </div>
                <div class="local-models-actions">
                  <Switch>
                    <Match when={connected()}>
                      <button
                        type="button"
                        disabled={disabled()}
                        onClick={() =>
                          void act({ action: "refresh" }, "runtime")
                        }
                      >
                        {text.refresh}
                      </button>
                      <button
                        type="button"
                        disabled={disabled()}
                        onClick={() =>
                          void act({ action: "disconnect" }, "runtime")
                        }
                      >
                        {text.disconnect}
                      </button>
                    </Match>
                    <Match when={view()?.state === "available"}>
                      <button
                        class="primary"
                        type="button"
                        disabled={disabled()}
                        onClick={() =>
                          void act({ action: "connect" }, "runtime")
                        }
                      >
                        {text.connect}
                      </button>
                    </Match>
                    <Match when={core?.connection().state === "live"}>
                      <button
                        type="button"
                        disabled={pending()}
                        onClick={() =>
                          void act({ action: "refresh" }, "runtime")
                        }
                      >
                        {text.refresh}
                      </button>
                    </Match>
                  </Switch>
                </div>
                {refusal("runtime")}
              </div>
              <Show when={!managed() && view()?.state === "unavailable"}>
                <p class="muted">{text.install}</p>
                <a
                  href="https://docs.ollama.com/linux"
                  target="_blank"
                  rel="noopener noreferrer"
                >
                  {text.linuxGuide}
                </a>
              </Show>
            </Show>
            <Show when={view()?.problem}>
              {(problem) => <p role="alert">{problemText(problem())}</p>}
            </Show>
          </section>

          <Show when={job()}>
            {(current) => (
              <>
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
                  cancel={() =>
                    void act({ action: "cancel", job_id: current().id }, "job")
                  }
                  retry={() => download(current().tag, "job")}
                />
                {refusal("job")}
              </>
            )}
          </Show>

          <Show when={connected()}>
            <section
              class="local-models-list"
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
                          <p class="muted">{decimalSize(model.bytes)}</p>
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
                      {refusal(`delete:${model.tag}`)}
                      <Show when={confirm() === model.tag}>
                        <form
                          class="local-models-confirm"
                          onSubmit={(event) => {
                            event.preventDefault();
                            setConfirm(undefined);
                            void act(
                              { action: "delete", tag: model.tag },
                              `delete:${model.tag}`,
                            );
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
                        void act(
                          {
                            action: "try",
                            tag: tag(),
                            prompt: prompt(),
                          },
                          "try",
                        );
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
                    {refusal("try")}
                  </form>
                )}
              </Show>
            </section>
          </Show>

          <Show when={!mergedCatalogue() && view()?.catalogue.length}>
            <details class="local-models-library">
              <summary id="local-models-catalogue">
                {text.ollamaCatalogue}
              </summary>
              <section
                class="local-models-list"
                aria-labelledby="local-models-catalogue"
              >
                {ollamaControls(false)}
                <ul>{ollamaRows(false)}</ul>
              </section>
            </details>
          </Show>
        </div>
      </details>
    </div>
  );
}
