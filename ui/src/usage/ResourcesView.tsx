// «Ресурсы»: «Расход», «Модели» and «Нагрузка» under one switch
// (docs/contracts/usage.md 6.1, 6.3). The part, the scope, the period and the
// dimension are in the address.
import { For, Match, Show, Switch, useContext } from "solid-js";
import { MachineBreakdown } from "../overview/LoadBreakdown";
import { MachineMeters } from "../overview/LoadCard";
import { OverviewSourceContext } from "../overview/overview-source";
import { NoData } from "../overview/parts";
import { strings } from "../strings";
import {
  calendarMonths,
  dimensionsIn,
  periods,
  resourceParts,
  type UsagePlace,
} from "./address";
import { ModelsView } from "./ModelsView";
import { Choice, ScopeBar, createTableWidth } from "./parts";
import { SpendView } from "./SpendView";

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

function SpendPeriods(props: {
  place: UsagePlace;
  onChange: (next: Partial<UsagePlace>) => void;
}) {
  const months = calendarMonths(Date.now());
  const month = () => props.place.month;
  const offered = () => {
    const selected = month();
    return selected && !months.includes(selected)
      ? [...months, selected]
      : months;
  };
  return (
    <div class="usage-spend-periods">
      <Choice<string>
        label={text.periodLabel}
        options={[
          ...periods.map((id) => ({ id, label: text.periods[id] })),
          { id: "month", label: text.calendarMonth },
        ]}
        value={month() ? "month" : props.place.period}
        onChange={(period) => {
          if (period === "month")
            props.onChange({ month: month() ?? months[0] });
          else {
            const rolling = periods.find((id) => id === period);
            if (rolling) props.onChange({ period: rolling, month: undefined });
          }
        }}
      />
      <Show when={month()}>
        {(selected) => (
          <select
            class="ov-button usage-month-select"
            aria-label={text.calendarMonth}
            value={selected()}
            onChange={(event) =>
              props.onChange({ month: event.currentTarget.value })
            }
          >
            <For each={offered()}>
              {(id) => <option value={id}>{text.monthName(id)}</option>}
            </For>
          </select>
        )}
      </Show>
    </div>
  );
}

export function ResourcesView(props: {
  title: string;
  place: UsagePlace;
  scopeName: string | null;
  /** The scope is a project with one agent. */
  single: boolean;
  onChange: (next: Partial<UsagePlace>) => void;
}) {
  const wide = createTableWidth();
  const split = () => dimensionsIn(props.place.scope, props.single);
  const by = () => {
    const { offered, initial } = split();
    return offered.find((item) => item === props.place.by) ?? initial;
  };
  return (
    <div class="usage" data-usage={props.place.part}>
      <div class="usage-head">
        <h2 id="section-title" tabindex="-1">
          {props.title}
        </h2>
        <Show when={props.scopeName}>
          {(name) => (
            <ScopeBar
              section="resources"
              part={props.place.part}
              name={name()}
            />
          )}
        </Show>
      </div>
      <div class="usage-controls">
        <Choice
          label={text.partsLabel}
          options={resourceParts.map((id) => ({ id, label: text.parts[id] }))}
          value={props.place.part}
          onChange={(part) => props.onChange({ part })}
        />
        <Show when={props.place.part === "spend"}>
          <SpendPeriods place={props.place} onChange={props.onChange} />
        </Show>
        <Show when={props.place.part === "models"}>
          <Choice
            label={text.periodLabel}
            options={periods.map((id) => ({ id, label: text.periods[id] }))}
            value={props.place.period}
            onChange={(period) => props.onChange({ period, month: undefined })}
          />
        </Show>
      </div>
      <Switch>
        <Match when={props.place.part === "spend"}>
          <SpendView
            scope={props.place.scope}
            period={props.place.month ?? props.place.period}
            by={by()}
            offered={split().offered}
            onBy={(next) => props.onChange({ by: next })}
            wide={wide()}
          />
        </Match>
        <Match when={props.place.part === "models"}>
          <ModelsView
            scope={props.place.scope}
            period={props.place.period}
            wide={wide()}
          />
        </Match>
        <Match when={props.place.part === "load"}>
          <MachineLoad />
        </Match>
      </Switch>
    </div>
  );
}
