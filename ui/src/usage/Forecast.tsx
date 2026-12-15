import { Show } from "solid-js";
import type { Common_UsageForecast } from "../ipc/wire.generated";
import { strings } from "../strings";
import "./usage.css";

export function Forecast(props: {
  forecast: Common_UsageForecast | undefined;
  compact?: boolean;
  reset?: string | null;
}) {
  const verdict = (forecast: Common_UsageForecast) =>
    strings.usage.limits.forecast[forecast.verdict];
  const compact = (forecast: Common_UsageForecast) => {
    const text = strings.usage.limits.forecast;
    if (forecast.verdict === "runs_out_before_reset") {
      return text.riskShort(forecast.runs_out_at);
    }
    return forecast.verdict === "lasts_until_reset"
      ? text.lastsShort
      : text.not_enough_data;
  };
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
    if (props.reset) parts.push(props.reset);
    return strings.usage.list(parts.filter(Boolean));
  };
  return (
    <Show when={props.forecast}>
      {(forecast) => (
        <span
          class={props.compact ? "ov-limit-note" : "usage-forecast"}
          data-forecast={forecast().verdict}
          title={
            props.compact
              ? strings.usage.list(
                  [verdict(forecast()), description(forecast())].filter(
                    Boolean,
                  ),
                )
              : undefined
          }
        >
          <Show when={props.compact}>
            <span aria-hidden="true">{compact(forecast())}</span>
          </Show>
          <span class={props.compact ? "visually-hidden" : undefined}>
            {verdict(forecast())}
          </span>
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
