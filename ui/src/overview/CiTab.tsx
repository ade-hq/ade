// «CI»: the stages of the run that stands for the project one per line, every
// run going now on any branch (the overview lists five at most and sends the
// rest here), then the recent runs of the default branch with their result and
// time.
import { For, Loading, Show, createMemo, useContext } from "solid-js";
import type { Project } from "../data/projects-source";
import { StatusGlyph } from "../shell/icons";
import { strings } from "../strings";
import {
  CiBadge,
  CiEmpty,
  CiJobsEmpty,
  CiRunLine,
  headlineNotes,
  headlineRun,
  LiveRun,
  runMarks,
} from "./CiCard";
import {
  OverviewSourceContext,
  type CiRun,
  type ProjectCi,
} from "./overview-source";
import { TabPanel } from "./TabPanel";

const text = strings.overview.ciTab;
const ci = strings.overview.ci;

function Latest(props: { run: CiRun }) {
  return (
    <section class="ci-latest" aria-label={text.latest}>
      <div class="ci-latest-head">
        <h4>{text.latest}</h4>
        <CiBadge status={props.run.status} />
      </div>
      <CiRunLine run={props.run} />
      <Show when={props.run.workflow}>
        <p class="ci-latest-workflow muted">
          <span translate="no">{props.run.workflow}</span>
          {["", ...headlineNotes(props.run)].join(" · ")}
        </p>
      </Show>
      <Show
        when={props.run.stages?.length ? props.run.stages : null}
        fallback={<CiJobsEmpty available={props.run.stages !== null} />}
      >
        {(stages) => (
          <ul class="ci-steps" aria-label={ci.stagesLabel}>
            <For each={stages()}>
              {(stage) => (
                <li class="ci-step" data-status={stage.status}>
                  <StatusGlyph status={stage.status} />
                  <span class="ci-step-name" translate="no">
                    {stage.name}
                  </span>
                  <span class="ci-step-status">{ci.status[stage.status]}</span>
                  <Show when={stage.detail}>
                    <span class="ci-step-detail">{stage.detail}</span>
                  </Show>
                </li>
              )}
            </For>
          </ul>
        )}
      </Show>
    </section>
  );
}

/** Runs going now on every branch, newest first. */
function Going(props: { runs: readonly CiRun[] }) {
  return (
    <section class="ci-going" aria-label={ci.liveTitle}>
      <h4>{ci.liveTitle}</h4>
      <ul class="ov-live-runs" aria-label={ci.liveTitle}>
        <For each={props.runs}>{(run) => <LiveRun run={run} />}</For>
      </ul>
    </section>
  );
}

/** Newest first, the headline's branch before the other: the core sends the
 * headline run ahead of newer ones. */
function history(runs: readonly CiRun[], branch: string): CiRun[] {
  return [...runs].sort(
    (a, b) =>
      Number(b.branch === branch) - Number(a.branch === branch) ||
      b.startedAt.localeCompare(a.startedAt),
  );
}

function Runs(props: { project: Project; ci?: ProjectCi }) {
  const source = useContext(OverviewSourceContext);
  const overview = createMemo(() => source.getOverview(props.project.id));
  const runs = () => props.ci?.runs ?? overview().runs;
  const going = createMemo(() =>
    [
      ...runs().filter(
        (run) => run.status === "running" || run.status === "queued",
      ),
      ...(props.ci ? [] : overview().live),
    ].sort((a, b) => b.startedAt.localeCompare(a.startedAt)),
  );
  return (
    <Show
      when={headlineRun(runs(), props.project.default_branch)}
      keyed
      fallback={<CiEmpty state={props.ci?.state} />}
    >
      {(latest) => (
        <>
          <Latest run={latest} />
          <Show when={going().length > 0}>
            <Going runs={going()} />
          </Show>
          <section class="ci-history" aria-label={text.history}>
            <h4>{text.history}</h4>
            <ul class="ci-runs">
              <For each={history(runs(), latest.branch)}>
                {(run) => (
                  <li class="ci-run" data-status={run.status}>
                    <CiBadge status={run.status} />
                    <span class="ci-run-number" translate="no">
                      {run.run}
                    </span>
                    <span
                      class="ci-run-branch"
                      translate="no"
                      title={run.workflow ?? run.branch}
                    >
                      {[
                        run.branch,
                        ...runMarks(run),
                        ...(run.workflow ? [run.workflow] : []),
                      ].join(" · ")}
                    </span>
                    <span class="ci-run-when">
                      {strings.overview.when(run.startedAt)}
                    </span>
                    <span class="ci-run-duration">
                      {text.duration(run.duration)}
                    </span>
                  </li>
                )}
              </For>
            </ul>
          </section>
        </>
      )}
    </Show>
  );
}

export function CiTab(props: { project: Project; ci?: ProjectCi }) {
  return (
    <TabPanel title={text.title}>
      <Loading
        fallback={
          <p class="muted" role="status">
            {strings.overview.loading}
          </p>
        }
      >
        <Runs project={props.project} ci={props.ci} />
      </Loading>
    </TabPanel>
  );
}
