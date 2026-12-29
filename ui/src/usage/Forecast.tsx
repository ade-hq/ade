import { Show } from "solid-js";
import type { Common_UsageForecast } from "../ipc/wire.generated";
import { strings } from "../strings";
import "./usage.css";

const text = strings.usage.limits.forecast;
type Estimate = Exclude<Common_UsageForecast, { verdict: "not_enough_data" }>;

function verdict(forecast: Common_UsageForecast, resetsAt?: string | null) {
  return forecast.verdict === "runs_out_before_reset" && forecast.runs_out_at
    ? text.runsOutAt(forecast.runs_out_at, resetsAt)
    : text[forecast.verdict];
}

function pace(estimate: Estimate) {
  return text.pace(
    estimate.rate_pp_per_hour,
    Math.round(estimate.sample_span_ms / 60_000),
  );
}

/** The ring uses this line only when the current window is projected to run out. */
export function riskForecastDetail(
  forecast: Estimate,
  resetsAt: string | null,
) {
  return strings.usage.list([
    verdict(forecast, resetsAt),
    pace(forecast),
    text[forecast.uncertainty],
    ...(forecast.boundary ? [text[forecast.boundary]] : []),
  ]);
}

export function RiskForecast(props: {
  forecast: Estimate;
  description: string;
}) {
  return (
    <span
      class="ov-limit-note"
      data-forecast={props.forecast.verdict}
      title={props.description}
    >
      <span aria-hidden="true">
        {text.riskShort(props.forecast.runs_out_at)}
      </span>
    </span>
  );
}

export function Forecast(props: {
  forecast: Common_UsageForecast | undefined;
  resetsAt?: string | null;
  unreportedPercent?: boolean;
  summary?: boolean;
  noEstimateText?: string;
}) {
  const visibleNote = (forecast: Common_UsageForecast) => {
    if (forecast.verdict === "not_enough_data")
      return forecast.boundary ? text[forecast.boundary] : null;
    return forecast.uncertainty === "variable" ? text.variable : null;
  };
  const notes = (forecast: Common_UsageForecast) =>
    strings.usage.list(
      [
        forecast.verdict === "not_enough_data"
          ? null
          : text[forecast.uncertainty],
        forecast.boundary ? text[forecast.boundary] : null,
      ].filter(
        (part): part is string =>
          part !== null && part !== visibleNote(forecast),
      ),
    );
  return (
    <Show when={props.forecast}>
      {(forecast) => {
        const estimate = () => {
          const current = forecast();
          return current.verdict === "not_enough_data" ? undefined : current;
        };
        return (
          <span
            class="usage-forecast"
            data-forecast={forecast().verdict}
            data-summary={props.summary ? "" : undefined}
            title={props.summary ? undefined : notes(forecast()) || undefined}
          >
            <span class="usage-forecast-full">
              {props.unreportedPercent
                ? strings.usage.limits.noPercent
                : forecast().verdict === "not_enough_data" &&
                    props.noEstimateText
                  ? props.noEstimateText
                  : verdict(forecast(), props.resetsAt)}
            </span>
            <Show when={props.summary && !props.unreportedPercent}>
              <span class="usage-forecast-short">
                {text.short[forecast().verdict]}
              </span>
            </Show>
            <Show when={estimate()}>
              {(sample) => (
                <span class="muted usage-forecast-context">
                  {pace(sample())}
                </span>
              )}
            </Show>
            <Show when={visibleNote(forecast())}>
              {(detail) => (
                <span class="muted usage-forecast-context">{detail()}</span>
              )}
            </Show>
            <Show when={notes(forecast())}>
              {(details) => (
                <span class="visually-hidden usage-forecast-context">
                  {details()}
                </span>
              )}
            </Show>
          </span>
        );
      }}
    </Show>
  );
}
