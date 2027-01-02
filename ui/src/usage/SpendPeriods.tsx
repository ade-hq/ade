import { Show } from "solid-js";
import { Dropdown } from "../shell/Dropdown";
import { strings } from "../strings";
import { periods, type UsagePlace } from "./address";
import { Choice } from "./parts";

const text = strings.usage;

export function SpendPeriods(props: {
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
