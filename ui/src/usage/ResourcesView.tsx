// «Ресурсы»: «Расход», «Рейтинг моделей» and «Нагрузка» under one switch
// (docs/contracts/usage.md 6.1, 6.3). The part, the scope, the period and the
// dimension are in the address.
import { Match, Show, Switch, createSignal, useContext } from "solid-js";
import { MachineBreakdown } from "../overview/LoadBreakdown";
import { MachineMeters } from "../overview/LoadCard";
import { OverviewSourceContext } from "../overview/overview-source";
import { NoData } from "../overview/parts";
import { Dropdown } from "../shell/Dropdown";
import { strings } from "../strings";
import { dimensionsIn, periods, type UsagePlace } from "./address";
import { ModelsView } from "./ModelsView";
import { Choice, ResourceChoice, ScopeBar, createTableWidth } from "./parts";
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
  months: readonly string[];
  onChange: (next: Partial<UsagePlace>) => void;
}) {
  const month = () => props.place.month;
  const offered = () => {
    const selected = month();
    return selected && !props.months.includes(selected)
      ? [...props.months, selected]
      : props.months;
  };
  return (
    <div class="usage-spend-periods">
      <Choice<string>
        label={text.periodLabel}
        options={[
          ...periods.map((id) => ({ id, label: text.periods[id] })),
          {
            id: "month",
            label: text.calendarMonth,
            disabled: !month() && props.months.length === 0,
          },
        ]}
        value={month() ? "month" : props.place.period}
        onChange={(period) => {
          if (period === "month")
            props.onChange({ month: month() ?? props.months[0] });
          else {
            const rolling = periods.find((id) => id === period);
            if (rolling) props.onChange({ period: rolling, month: undefined });
          }
        }}
      />
      <Show when={month()}>
        {(selected) => (
          <Dropdown
            class="usage-month-picker"
            label={text.calendarMonth}
            value={selected()}
            options={offered().map((value) => ({
              value,
              label: text.monthName(value),
            }))}
            onChange={(value) => props.onChange({ month: value })}
          />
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
  const [months, setMonths] = createSignal<readonly string[]>([]);
  const split = () => dimensionsIn(props.place.scope, props.single);
  const by = () => {
    const { offered, initial } = split();
    const selected = props.place.by;
    if (
      selected === "task-kind" ||
      (selected === "matrix" && props.place.scope === null)
    )
      return selected;
    return offered.find((item) => item === selected) ?? initial;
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
        <ResourceChoice
          value={props.place.part}
          onChange={(part) => props.onChange({ part })}
        />
        <Show when={props.place.part === "spend" && by() !== "task-kind"}>
          <SpendPeriods
            place={props.place}
            months={months()}
            onChange={props.onChange}
          />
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
            onMonths={setMonths}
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
