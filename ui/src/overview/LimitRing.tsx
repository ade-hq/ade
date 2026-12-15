// One limit window as a ring (ADE-206, the card the owner chose in ADE-201):
// the window's name, a ring with the percent inside coloured by level, and
// under the name either the time left to the reset after ADE's own reset
// mark, or, for a window that is spent or has no percent, its words with the
// reset beside them (ringLine). Behind a countdown the exact reset stays in
// the tooltip and is what a screen reader reads.
import { Show, createMemo, createSignal, onCleanup } from "solid-js";
import type { Common_UsageForecast } from "../ipc/wire.generated";
import { strings } from "../strings";
import { Forecast } from "../usage/Forecast";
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
  props: Ring & { forecast?: Common_UsageForecast | undefined },
) {
  // The time left moves on by the minute while the card is open.
  const [now, setNow] = createSignal(Date.now());
  const timer = setInterval(() => setNow(Date.now()), minute);
  onCleanup(() => clearInterval(timer));
  const line = createMemo(() => ringLine(props, now()));
  const left = () => {
    const shown = line();
    return shown?.kind === "left" ? shown.text : null;
  };
  const said = () => {
    const shown = line();
    return shown?.kind === "words" ? shown.text : null;
  };
  const risk = () =>
    left() && props.forecast?.verdict === "runs_out_before_reset"
      ? props.forecast
      : undefined;
  const value = () =>
    props.percent === null ? noValue : strings.percentOf(props.percent);
  const words = (parts: readonly (string | null)[]) =>
    strings.usage.list(parts.filter((part) => part !== null));
  const filled = () => Math.max(0, Math.min(100, props.percent ?? 0));
  return (
    <div
      class="ov-limit-window"
      data-level={ringLevel(props.reached, props.percent)}
      title={words([
        props.name,
        props.percent === null ? null : value(),
        props.note,
        props.end,
      ])}
    >
      {/* The window is the box the ring measures itself by (overview.css). */}
      <div class="ov-limit-ring">
        <span class="ov-limit-window-name">{props.name}</span>
        <span class="ov-limit-dial">
          <svg viewBox="0 0 44 44" aria-hidden="true">
            <circle class="ov-limit-track" cx="22" cy="22" r="18.5" />
            <Show when={filled() > 0}>
              <circle
                class="ov-limit-fill"
                cx="22"
                cy="22"
                r="18.5"
                pathLength="100"
                stroke-dasharray={`${String(filled())} 100`}
              />
            </Show>
          </svg>
          <span
            class="ov-limit-value"
            data-full={(props.percent ?? 0) >= 100 ? "" : undefined}
          >
            {value()}
          </span>
        </span>
        <Show
          when={risk()}
          fallback={
            <Show
              when={left()}
              fallback={
                <Show when={said()}>
                  {(text) => <span class="ov-limit-note">{text()}</span>}
                </Show>
              }
            >
              {(time) => (
                <span class="ov-limit-reset">
                  <ResetMark />
                  <span aria-hidden="true">{time()}</span>
                  <span class="visually-hidden">
                    {words([props.note, props.end])}
                  </span>
                </span>
              )}
            </Show>
          }
        >
          {(forecast) => (
            <Forecast forecast={forecast()} resetsAt={props.resetsAt} compact />
          )}
        </Show>
      </div>
    </div>
  );
}
