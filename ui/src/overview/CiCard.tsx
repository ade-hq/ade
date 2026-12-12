// «CI»: one headline, the latest run of the default branch («main #318 · идёт
// · unit, шаг 2 из 4» or its result), and how many other runs are going now.
// The block opens in place to that run's stages and the live runs. Each
// list previews its first five items, and «Все прогоны» opens the «CI» tab.
import { For, Show, createSignal, createUniqueId } from "solid-js";
import {
  ArrowRight,
  BranchIcon,
  ChevronDown,
  OpenIcon,
  StatusGlyph,
} from "../shell/icons";
import { strings } from "../strings";
import type {
  CheckStatus,
  CiReadState,
  CiRun,
  CiStage,
  CiStatus,
} from "./overview-source";
import { ListPreview, NoData, PlaceLink } from "./parts";

const text = strings.overview.ci;

/** Stages the card previews in the strip. */
const stagesShown = 5;

export function CiBadge(props: { status: CiStatus }) {
  return (
    <span class="ov-badge" data-status={props.status}>
      <StatusGlyph status={props.status} />
      {text.status[props.status]}
    </span>
  );
}

function Stage(props: { stage: CiStage }) {
  return (
    <li
      class="ov-stage"
      data-status={props.stage.status}
      aria-label={text.stage(
        props.stage.name,
        text.status[props.stage.status],
        props.stage.detail,
      )}
    >
      <StatusGlyph status={props.stage.status} />
      <span class="ov-stage-name" translate="no">
        {props.stage.name}
      </span>
      <span class="ov-stage-detail" title={props.stage.detail}>
        {props.stage.detail}
      </span>
    </li>
  );
}

function CiStages(props: { stages: readonly CiStage[] }) {
  return (
    <ListPreview count={props.stages.length} initial={stagesShown}>
      {(limit, id) => (
        <ol
          id={id}
          class="ov-stages"
          data-long={limit() > stagesShown ? "" : undefined}
          aria-label={text.stagesLabel}
        >
          <For each={props.stages.slice(0, limit())}>
            {(stage, index) => (
              <>
                <Show when={index() > 0 && limit() <= stagesShown}>
                  <li class="ov-stage-arrow" aria-hidden="true">
                    <ArrowRight />
                  </li>
                </Show>
                <Stage stage={stage} />
              </>
            )}
          </For>
        </ol>
      )}
    </ListPreview>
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

/** The run's stage now («unit, шаг 2 из 4») or how it ended. */
export function runSummary(run: CiRun): string {
  const total = run.stages.length;
  const at = (status: CheckStatus) =>
    run.stages.findIndex((stage) => stage.status === status);
  if (run.status === "running" || run.status === "queued") {
    const index = at("running") >= 0 ? at("running") : at("queued");
    const stage = run.stages[index];
    return stage ? text.step(stage.name, index + 1, total) : "";
  }
  if (run.status === "failed") {
    const stage = run.stages[at("failed")];
    return stage ? text.failedAt(stage.name) : "";
  }
  return run.duration ? text.took(run.duration) : "";
}

/** The run the block heads with: the newest on the default branch. */
export function headlineRun(
  runs: readonly CiRun[],
  branch: string | null,
): CiRun | null {
  return runs.find((run) => run.branch === branch) ?? runs[0] ?? null;
}

export function LiveRun(props: { run: CiRun }) {
  const detail = () =>
    props.run.workflow
      ? `${text.status[props.run.status]} · ${props.run.workflow}`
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

export function CiEmpty(props: { state?: CiReadState }) {
  const message = () => (props.state ? text.empty[props.state] : undefined);
  return (
    <NoData
      title={message()?.title ?? text.none}
      text={message()?.detail ?? text.noneText}
    />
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
              <p class="ov-ci-title">
                <span class="ov-ci-branch" translate="no" title={run.branch}>
                  {text.headline(run.branch, run.run)}
                </span>
                <span class="ov-ci-state" data-status={run.status}>
                  {text.state[run.status]}
                </span>
                <Show when={run.workflow ?? runSummary(run)}>
                  {(summary) => (
                    <span class="ov-ci-summary" title={summary()}>
                      {summary()}
                    </span>
                  )}
                </Show>
              </p>
              <p class="ov-ci-meta">
                <span>{strings.overview.when(run.startedAt)}</span>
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
                <Show when={run.stages.length > 0}>
                  <CiStages stages={run.stages} />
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
