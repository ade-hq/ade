// «Ресурсы» shows models and machine load. «Расход» details keep their own
// address under «Лимиты», with the selected project, period and breakdown.
import { Match, Show, Switch, createSignal, useContext } from "solid-js";
import { MachineBreakdown } from "../overview/LoadBreakdown";
import { MachineMeters } from "../overview/LoadCard";
import { OverviewSourceContext } from "../overview/overview-source";
import { NoData } from "../overview/parts";
import { strings } from "../strings";
import { followInApp } from "../shell/section-list";
import { dimensionsIn, periods, usageHref, type UsagePlace } from "./address";
import { ModelsView } from "./ModelsView";
import { Choice, ResourceChoice, ScopeBar, createTableWidth } from "./parts";
import { SpendView } from "./SpendView";
import { SpendPeriods } from "./SpendPeriods";

const text = strings.usage;

/** The computer's load, as the overview's «Нагрузка ПК» shows it. */
function MachineLoad() {
  const machine = useContext(OverviewSourceContext).watchMachine?.(() => true);
  const ready = () => {
    const load = machine?.();
    return load?.state === "ready" ? load : undefined;
  };
  return (
    <div class="usage-load">
      {machine ? (
        <>
          <MachineMeters machine={machine()} />
          <Show when={ready()}>
            {(load) => <MachineBreakdown attribution={load().attribution} />}
          </Show>
        </>
      ) : (
        <NoData text={strings.overview.load.noDataText} />
      )}
    </div>
  );
}

export function ResourcesView(props: {
  title: string;
  place: UsagePlace;
  scopeName: string | null;
  onChange: (next: Partial<UsagePlace>) => void;
}) {
  const wide = createTableWidth();
  const part = () => (props.place.part === "load" ? "load" : "models");
  return (
    <div class="usage" data-usage={part()}>
      <div class="usage-head">
        <h2 id="section-title" tabindex="-1">
          {props.title}
        </h2>
        <Show when={props.scopeName}>
          {(name) => (
            <ScopeBar section="resources" part={part()} name={name()} />
          )}
        </Show>
      </div>
      <div class="usage-controls">
        <ResourceChoice
          value={part()}
          onChange={(part) => props.onChange({ part })}
        />
        <Show when={part() === "models"}>
          <Choice
            label={text.periodLabel}
            options={periods.map((id) => ({ id, label: text.periods[id] }))}
            value={props.place.period}
            onChange={(period) => props.onChange({ period, month: undefined })}
          />
        </Show>
      </div>
      <Switch>
        <Match when={part() === "models"}>
          <ModelsView
            scope={props.place.scope}
            period={props.place.period}
            wide={wide()}
          />
        </Match>
        <Match when={part() === "load"}>
          <MachineLoad />
        </Match>
      </Switch>
    </div>
  );
}

export function UsageSpendDetails(props: {
  place: UsagePlace;
  scopeName: string | null;
  single: boolean;
  onChange: (next: Partial<UsagePlace>) => void;
}) {
  const wide = createTableWidth();
  const [months, setMonths] = createSignal<readonly string[]>([]);
  const split = () => dimensionsIn(props.place.scope, props.single);
  const by = () => {
    const { offered, initial } = split();
    const selected = props.place.by;
    return selected === "task-kind"
      ? selected
      : (offered.find((id) => id === selected) ?? initial);
  };
  const limitsHref = () => usageHref("limits", { ...props.place, by: null });
  const modelsHref = () =>
    usageHref("resources", {
      scope: props.place.scope,
      part: "models",
      period: props.place.period,
    });
  return (
    <div class="usage" data-usage="spend">
      <div class="usage-head">
        <h2 id="section-title" tabindex="-1">
          {text.parts.spend}
        </h2>
        <Show when={props.scopeName}>
          {(name) => (
            <ScopeBar section="limits" name={name()} place={props.place} />
          )}
        </Show>
      </div>
      <div class="usage-controls">
        <a
          class="ov-link"
          href={limitsHref()}
          onClick={(event) => followInApp(event, limitsHref())}
        >
          {strings.usage.matrix.title}
        </a>
        <a
          class="ov-link"
          href={modelsHref()}
          onClick={(event) => followInApp(event, modelsHref())}
        >
          {text.parts.models}
        </a>
      </div>
      <Show when={by() !== "task-kind"}>
        <SpendPeriods
          place={props.place}
          months={months()}
          onChange={props.onChange}
        />
      </Show>
      <SpendView
        scope={props.place.scope}
        period={props.place.month ?? props.place.period}
        by={by()}
        offered={split().offered}
        onBy={(next) => props.onChange({ by: next })}
        onMonths={setMonths}
        wide={wide()}
      />
    </div>
  );
}
