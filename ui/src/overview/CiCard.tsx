// «CI»: the run that stands for the project, chosen by the core among the
// latest run of each workflow, and how many other runs are going now. The block
// opens in place to that run's jobs and the live runs. Each list previews its
// first five items, and «Все прогоны» opens the «CI» tab.
import {
  For,
  Show,
  createSignal,
  createUniqueId,
  onCleanup,
  onSettled,
} from "solid-js";
import {
  ArrowRight,
  BranchIcon,
  ChevronDown,
  OpenIcon,
  StatusGlyph,
} from "../shell/icons";
import { useAway } from "../core/parts";
import { strings } from "../strings";
import type { Projects_ci_run } from "../ipc/wire.generated";
import type { CiReadState, CiRun, CiStage, CiStatus } from "./overview-source";
import { ListPreview, NoData, PlaceLink } from "./parts";

const text = strings.overview.ci;

const stagesShown = 5;

export function CiBadge(props: { status: CiStatus }) {
  return (
    <span class="ov-badge" data-status={props.status}>
      <StatusGlyph status={props.status} />
      {text.status[props.status]}
    </span>
  );
}

function Stage(props: {
  stage: CiStage;
  strip?: boolean;
  measuring?: boolean;
}) {
  const status = () => text.status[props.stage.status];
  return (
    <li
      class={props.measuring ? "ov-stage-probe" : "ov-stage"}
      data-status={props.stage.status}
      title={props.strip ? status() : undefined}
    >
      <StatusGlyph status={props.stage.status} />
      <span
        class={props.measuring ? "ov-stage-probe-name" : "ov-stage-name"}
        translate="no"
        title={props.stage.name}
      >
        {props.stage.name}
      </span>
      <span class="ov-stage-result">
        <span
          class={
            props.strip && props.stage.detail ? "visually-hidden" : undefined
          }
        >
          {status()}
        </span>
        <Show when={props.stage.detail}>
          {" "}
          <span
            class={
              props.measuring ? "ov-stage-probe-detail" : "ov-stage-detail"
            }
          >
            {props.stage.detail}
          </span>
        </Show>
      </span>
    </li>
  );
}

function CiStageList(props: { stages: readonly CiStage[] }) {
  return (
    <ListPreview count={props.stages.length} initial={stagesShown}>
      {(limit, id) => (
        <ul id={id} class="ov-stages" aria-label={text.stagesLabel}>
          <For each={props.stages.slice(0, limit())}>
            {(stage) => <Stage stage={stage} />}
          </For>
        </ul>
      )}
    </ListPreview>
  );
}

function CiStages(props: { stages: readonly CiStage[] }) {
  const [fits, setFits] = createSignal(false);
  let slot!: HTMLDivElement;
  let strip!: HTMLUListElement;

  onSettled(() => {
    let frame = 0;
    const measure = () => {
      frame = 0;
      setFits(
        strip.getBoundingClientRect().width <=
          slot.getBoundingClientRect().width,
      );
    };
    const observer = new ResizeObserver(() => {
      if (!frame) frame = requestAnimationFrame(measure);
    });
    observer.observe(slot);
    observer.observe(strip);
    measure();
    onCleanup(() => {
      observer.disconnect();
      if (frame) cancelAnimationFrame(frame);
    });
  });

  return (
    <div class="ov-stage-fit" ref={(element) => (slot = element)}>
      <ul
        ref={(element) => (strip = element)}
        class="ov-stages ov-stages-strip"
        aria-label={text.stagesLabel}
        aria-hidden={fits() ? undefined : "true"}
      >
        <For each={props.stages}>
          {(stage, index) => (
            <>
              <Show when={index() > 0}>
                <li class="ov-stage-arrow" aria-hidden="true">
                  <ArrowRight />
                </li>
              </Show>
              <Stage stage={stage} strip measuring={!fits()} />
            </>
          )}
        </For>
      </ul>
      <Show when={!fits()}>
        <CiStageList stages={props.stages} />
      </Show>
    </div>
  );
}

export function CiJobsEmpty(props: { available: boolean }) {
  return (
    <p class="muted">
      {props.available ? text.jobsEmpty : text.jobsUnavailable}
    </p>
  );
}

export function CiRunLine(props: { run: CiRun }) {
  return (
    <p class="ov-ci-line">
      <BranchIcon />
      <span class="ov-ci-branch" translate="no" title={props.run.branch}>
        {props.run.branch}
      </span>
      <span class="ov-ci-run" translate="no">
        {props.run.run}
      </span>
      <span class="ov-ci-when">
        {strings.overview.when(props.run.startedAt)}
      </span>
    </p>
  );
}

/** Runs shown in each list before «Показать все». */
const liveShown = 5;

/** The demo's scripted progress or the result of a finished run. */
export function runSummary(run: CiRun): string {
  const stages = run.stages ?? [];
  const at = (status: CiStatus) =>
    stages.findIndex((stage) => stage.status === status);
  if (run.status === "running" || run.status === "queued") {
    const running = at("running");
    const index = running >= 0 ? running : at("queued");
    const stage = stages[index];
    return stage ? text.step(stage.name, index + 1, stages.length) : "";
  }
  if (run.status === "failed") {
    const stage = stages[at("failed")];
    return stage ? text.failedAt(stage.name) : "";
  }
  return run.duration ? text.took(run.duration) : "";
}

/**
 * The run that stands for the project's CI everywhere. The core chooses it,
 * because it reads the jobs of that run alone; an older core and the demo
 * leave it to be the first of the default branch.
 */
export function headlineRun<
  Run extends Pick<Projects_ci_run, "branch" | "headline">,
>(runs: readonly Run[], branch: string | null): Run | null {
  return (
    runs.find((run) => run.headline) ??
    runs.find((run) => run.branch === branch) ??
    runs[0] ??
    null
  );
}

/** Why a run in a list does not count for the headline. */
export function runMarks(run: Pick<CiRun, "manual" | "old">): string[] {
  return [...(run.manual ? [text.manual] : []), ...(run.old ? [text.old] : [])];
}

/** What a place that names the headline run says beside its state. */
export function headlineNotes(
  run: Pick<CiRun, "manual" | "old" | "headline">,
): string[] {
  const same = run.headline?.same_state;
  return [...runMarks(run), ...(same ? [text.sameState(same)] : [])];
}

export function LiveRun(props: { run: CiRun }) {
  const detail = () =>
    props.run.workflow
      ? [
          text.status[props.run.status],
          ...runMarks(props.run),
          props.run.workflow,
        ].join(" · ")
      : runSummary(props.run);
  return (
    <li class="ov-live-run" data-status={props.run.status}>
      <StatusGlyph status={props.run.status} />
      <span class="ov-ci-branch" translate="no" title={props.run.branch}>
        {props.run.branch}
      </span>
      <span class="ov-ci-run" translate="no">
        {props.run.run}
      </span>
      <span class="ov-live-stage" title={detail()}>
        {detail()}
      </span>
    </li>
  );
}

function RunPreview(props: { runs?: readonly CiRun[]; title: string }) {
  return (
    <Show when={props.runs?.length}>
      <h4 class="ov-ci-live-title">{props.title}</h4>
      <ListPreview count={props.runs?.length ?? 0} initial={liveShown}>
        {(limit, id) => (
          <ul class="ov-live-runs" id={id} aria-label={props.title}>
            <For each={props.runs?.slice(0, limit())}>
              {(run) => <LiveRun run={run} />}
            </For>
          </ul>
        )}
      </ListPreview>
    </Show>
  );
}

/**
 * GitHub's runs were not read, and without a core nobody asks for them: so GitHub is not the cause
 * (ADE-648), and nothing is loading (ADE-665).
 */
export const ciNotAsked = (away: boolean, state?: CiReadState): boolean =>
  away && (state === "unavailable" || state === "loading");

export function CiEmpty(props: { state?: CiReadState }) {
  const away = useAway();
  const message = () => (props.state ? text.empty[props.state] : undefined);
  return (
    <Show
      when={ciNotAsked(away(), props.state)}
      fallback={
        <NoData
          title={message()?.title ?? text.none}
          text={message()?.detail ?? text.noneText}
        />
      }
    >
      <NoData text={strings.usage.problems.offline} />
    </Show>
  );
}

export function CiCard(props: {
  run: CiRun | null;
  live: readonly CiRun[];
  branchRuns?: readonly CiRun[];
  state?: CiReadState;
  ciHref: string;
  onOpen: () => void;
}) {
  const [open, setOpen] = createSignal(false);
  const titleId = createUniqueId();
  const lineId = createUniqueId();
  const panelId = createUniqueId();
  return (
    <section
      class="ov-card ov-ci ov-disclosure"
      aria-labelledby={titleId}
      data-expanded={open() ? "" : undefined}
    >
      <Show when={props.run}>
        <button
          type="button"
          class="ov-disclosure-hit"
          aria-expanded={open() ? "true" : "false"}
          aria-controls={panelId}
          aria-labelledby={titleId}
          aria-describedby={lineId}
          onClick={() => setOpen((value) => !value)}
        />
      </Show>
      <div class="ov-head">
        <h3 id={titleId}>{text.title}</h3>
        <div class="ov-head-end">
          <Show when={props.run}>
            {(run) => <CiBadge status={run().status} />}
          </Show>
          <PlaceLink
            class="icon-button"
            href={props.ciHref}
            onOpen={props.onOpen}
            label={text.open}
          >
            <OpenIcon />
          </PlaceLink>
        </div>
      </div>
      <Show when={props.run} keyed fallback={<CiEmpty state={props.state} />}>
        {(run) => (
          <>
            <div id={lineId} class="ov-ci-headline">
              <p
                class="ov-ci-title"
                data-workflow={run.workflow ? "" : undefined}
              >
                <span class="ov-ci-branch" translate="no" title={run.branch}>
                  <span class="ov-ci-name">{run.branch}</span>{" "}
                  <span class="ov-ci-number">{run.run}</span>
                </span>
                <span
                  class="ov-ci-state"
                  data-status={run.status}
                  hidden={run.status === "running"}
                >
                  {text.state[run.status]}
                </span>
                <Show when={run.workflow ?? runSummary(run)}>
                  {(summary) => (
                    <span class="ov-ci-summary" title={summary()}>
                      {summary()}
                    </span>
                  )}
                </Show>
                <Show when={run.headline?.same_state}>
                  {(count) => (
                    <span class="ov-ci-same" title={text.sameState(count())}>
                      <span aria-hidden="true">{text.more(count())}</span>
                      <span class="visually-hidden">
                        {text.sameState(count())}
                      </span>
                    </span>
                  )}
                </Show>
              </p>
              <p class="ov-ci-meta">
                <span>
                  {[
                    strings.overview.when(run.startedAt),
                    ...runMarks(run),
                  ].join(" · ")}
                </span>
                <Show when={props.live.length > 0}>
                  <span class="ov-ci-more">
                    {text.moreLive(props.live.length)}
                  </span>
                </Show>
              </p>
              <span class="chevron" aria-hidden="true">
                <ChevronDown />
              </span>
            </div>
            <div id={panelId} class="ov-ci-panel" hidden={!open()}>
              <Show when={open()}>
                <Show
                  when={run.stages?.length ? run.stages : null}
                  fallback={<CiJobsEmpty available={run.stages !== null} />}
                >
                  {(stages) => <CiStages stages={stages()} />}
                </Show>
                <div class="ov-ci-rest">
                  <RunPreview
                    runs={props.branchRuns}
                    title={text.currentBranch}
                  />
                  <RunPreview runs={props.live} title={text.liveTitle} />
                  <PlaceLink
                    class="ov-link"
                    href={props.ciHref}
                    onOpen={props.onOpen}
                  >
                    {text.allRuns}
                    <ArrowRight />
                  </PlaceLink>
                </div>
              </Show>
            </div>
          </>
        )}
      </Show>
    </section>
  );
}
