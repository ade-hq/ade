import { Show } from "solid-js";
import type { Common_UsageForecast } from "../ipc/wire.generated";
import { strings } from "../strings";
import "./usage.css";

export function Forecast(props: {
  forecast: Common_UsageForecast | undefined;
  compact?: boolean;
}) {
  const exhaustion = (forecast: Common_UsageForecast) =>
    forecast.verdict === "not_enough_data" ? null : forecast.runs_out_at;
  const description = (forecast: Common_UsageForecast) => {
    const text = strings.usage.limits.forecast;
    const parts =
      forecast.verdict === "not_enough_data"
        ? []
        : [
            text.rate(forecast.rate_pp_per_hour),
            text.span(Math.round(forecast.sample_span_ms / 60_000)),
            forecast.runs_out_at ? text.runsOutAt(forecast.runs_out_at) : "",
            text[forecast.uncertainty],
          ];
    if (forecast.boundary) parts.push(text[forecast.boundary]);
    return strings.usage.list(parts.filter(Boolean));
  };
  return (
    <Show when={props.forecast}>
      {(forecast) => (
        <span
          class="usage-forecast"
          data-forecast={forecast().verdict}
          title={props.compact ? description(forecast()) : undefined}
        >
          <span>{strings.usage.limits.forecast[forecast().verdict]}</span>
          <Show when={props.compact && exhaustion(forecast())}>
            {(time) => (
              <span class="muted" aria-hidden="true">
                {strings.usage.moment(time())}
              </span>
            )}
          </Show>
          <Show when={description(forecast())}>
            {(detail) => (
              <span class={props.compact ? "visually-hidden" : "muted"}>
                {detail()}
              </span>
            )}
          </Show>
        </span>
      )}
    </Show>
  );
}
