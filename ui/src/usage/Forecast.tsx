import { Show } from "solid-js";
import type { Common_UsageForecast } from "../ipc/wire.generated";
import { strings } from "../strings";
import "./usage.css";

export function Forecast(props: {
  forecast: Common_UsageForecast | undefined;
  compact?: boolean;
  resetsAt?: string | null;
  unreportedPercent?: boolean;
}) {
  const text = strings.usage.limits.forecast;
  const verdict = (forecast: Common_UsageForecast) => {
    if (props.unreportedPercent) return strings.usage.limits.noPercent;
    if (forecast.verdict === "runs_out_before_reset" && forecast.runs_out_at)
      return text.runsOutAt(forecast.runs_out_at, props.resetsAt);
    return text[forecast.verdict];
  };
  const compact = (forecast: Common_UsageForecast) =>
    forecast.verdict === "runs_out_before_reset"
      ? text.riskShort(forecast.runs_out_at)
      : verdict(forecast);
  const pace = (forecast: Common_UsageForecast) =>
    forecast.verdict === "not_enough_data"
      ? null
      : text.pace(
          forecast.rate_pp_per_hour,
          Math.round(forecast.sample_span_ms / 60_000),
        );
  const visibleNote = (forecast: Common_UsageForecast) => {
    if (props.compact) return null;
    if (forecast.verdict === "not_enough_data")
      return forecast.boundary ? text[forecast.boundary] : null;
    return forecast.uncertainty === "variable" ? text.variable : null;
  };
  const notes = (forecast: Common_UsageForecast) =>
    [
      forecast.verdict === "not_enough_data"
        ? null
        : text[forecast.uncertainty],
      forecast.boundary ? text[forecast.boundary] : null,
      props.compact &&
      props.resetsAt &&
      forecast.verdict !== "runs_out_before_reset"
        ? strings.usage.limits.resets(props.resetsAt)
        : null,
    ].filter(
      (part): part is string => part !== null && part !== visibleNote(forecast),
    );
  return (
    <Show when={props.forecast}>
      {(forecast) => (
        <span
          class={props.compact ? "ov-limit-note" : "usage-forecast"}
          data-forecast={forecast().verdict}
          title={
            props.compact
              ? strings.usage.list(
                  [
                    verdict(forecast()),
                    pace(forecast()),
                    ...notes(forecast()),
                  ].filter((part) => part !== null),
                )
              : strings.usage.list(notes(forecast())) || undefined
          }
        >
          <Show when={props.compact}>
            <span aria-hidden="true">{compact(forecast())}</span>
          </Show>
          <span class={props.compact ? "visually-hidden" : undefined}>
            {verdict(forecast())}
          </span>
          <Show when={pace(forecast())}>
            {(detail) => (
              <span class={props.compact ? "visually-hidden" : "muted"}>
                {detail()}
              </span>
            )}
          </Show>
          <Show when={visibleNote(forecast())}>
            {(detail) => <span class="muted">{detail()}</span>}
          </Show>
          <Show when={notes(forecast()).length > 0}>
            <span class="visually-hidden">
              {strings.usage.list(notes(forecast()))}
            </span>
          </Show>
        </span>
      )}
    </Show>
  );
}
