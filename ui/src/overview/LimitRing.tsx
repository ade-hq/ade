// One limit window as a ring (ADE-206, the card the owner chose in ADE-201):
// the window's name, a ring with the percent inside coloured by level, and
// under the name the reset countdown, projected exhaustion before reset,
// or the status of a spent window or a window without a percent. The exact
// reset stays in the tooltip and accessible text.
import { Show, createMemo, createSignal, onCleanup } from "solid-js";
import { quotaRemaining } from "../i18n/quota";
import type { Common_UsageForecast } from "../ipc/wire.generated";
import { strings } from "../strings";
import { RiskForecast, riskForecastDetail } from "../usage/Forecast";
import { ringLevel, ringLine, type Ring } from "./limit-rings";
import { noValue } from "./parts";

const minute = 60_000;

/** ADE's own reset mark: a circle that turns back on itself. */
function ResetMark() {
  return (
    <svg
      class="ov-limit-reset-mark"
      viewBox="0 0 16 16"
      aria-hidden="true"
      fill="none"
      stroke="currentColor"
      stroke-width="1.6"
      stroke-linecap="round"
      stroke-linejoin="round"
    >
      <path d="M13 8a5 5 0 1 1-1.46-3.54" />
      <path d="M13 2.5v3h-3" />
    </svg>
  );
}

export function LimitRing(
  props: Ring & {
    forecast?: Common_UsageForecast | undefined;
    separateLabel?: boolean;
  },
) {
  // The time left moves on by the minute while the card is open.
  const [now, setNow] = createSignal(Date.now());
  const timer = setInterval(() => setNow(Date.now()), minute);
  onCleanup(() => clearInterval(timer));
  const filled = () => quotaRemaining(props.percent ?? 100, props.reached);
  const reached = () =>
    props.reached || (props.percent !== null && filled() === 0);
  const note = () =>
    props.note ?? (reached() ? strings.usage.limits.reached : null);
  const spentNote = () => {
    if (!reached()) return null;
    const status = note();
    const words = strings.usage.limits;
    return status === words.reached || status === words.quotaReached
      ? status
      : null;
  };
  const line = createMemo(() => ringLine({ ...props, note: note() }, now()));
  const left = () => {
    const shown = line();
    return shown?.kind === "left" ? shown.text : null;
  };
  const said = () => {
    const shown = line();
    return shown?.kind === "words" ? shown.text : null;
  };
  const risk = createMemo(() => {
    const forecast = props.forecast;
    if (!left() || forecast?.verdict !== "runs_out_before_reset") return;
    return {
      forecast,
      description: riskForecastDetail(forecast, props.resetsAt),
    };
  });
  const amount = () => strings.quota.amount(filled(), "short");
  const label = () =>
    strings.usage.list(
      [
        props.name,
        amount() === null ? null : strings.quota.left(filled()),
        note(),
        props.end,
      ].filter((part) => part !== null),
    );
  const leftLabel = () => (
    <small class="ov-limit-left">{strings.overview.limits.leftLabel}</small>
  );
  return (
    <div
      class="ov-limit-window"
      role="img"
      title={label()}
      aria-description={risk()?.description}
      data-level={ringLevel(reached(), props.percent)}
      data-reached={reached() ? "" : undefined}
    >
      {/* The window is the box the ring measures itself by (overview.css). */}
      <div class="ov-limit-ring" aria-hidden="true">
        <span class="ov-limit-window-caption">
          <span class="ov-limit-window-name">
            {props.name}
            <Show when={amount() && !props.separateLabel}>
              {", "}
              {leftLabel()}
            </Show>
          </span>
          <Show when={amount() && props.separateLabel}>
            {", "}
            {leftLabel()}
          </Show>
        </span>
        <span class="ov-limit-dial">
          <svg viewBox="0 0 44 44" aria-hidden="true">
            <circle class="ov-limit-track" cx="22" cy="22" r="18.5" />
            <circle
              class="ov-limit-fill"
              cx="22"
              cy="22"
              r="18.5"
              pathLength="100"
              stroke-dasharray={`${String(filled())} 100`}
              visibility={filled() > 0 ? undefined : "hidden"}
            />
          </svg>
          <span
            class="ov-limit-value"
            data-full={filled() === 100 || filled() < 1 ? "" : undefined}
          >
            {amount() ?? (reached() ? null : noValue)}
          </span>
        </span>
        <Show
          when={risk()}
          fallback={
            <Show
              when={left()}
              fallback={
                <Show when={said()}>
                  {(text) => (
                    <span class="ov-limit-note">
                      <Show when={spentNote()} fallback={text()}>
                        {(status) => (
                          <>
                            <span class="ov-limit-reached">{status()}</span>
                            <Show when={props.end}>
                              {(end) => strings.usage.list(["", end()])}
                            </Show>
                          </>
                        )}
                      </Show>
                    </span>
                  )}
                </Show>
              }
            >
              {(time) => (
                <span class="ov-limit-reset">
                  <ResetMark />
                  <span>{time()}</span>
                </span>
              )}
            </Show>
          }
        >
          {(forecast) => (
            <RiskForecast
              forecast={forecast().forecast}
              description={forecast().description}
            />
          )}
        </Show>
      </div>
    </div>
  );
}
