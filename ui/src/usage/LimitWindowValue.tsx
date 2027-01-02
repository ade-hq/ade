import { Show } from "solid-js";
import { quotaTone } from "../i18n/quota";
import { Bar } from "../overview/parts";
import { strings } from "../strings";
import { limitReset, remainingOf } from "./limit-row";
import { windowView, type LimitWindow } from "./texts";

const text = strings.usage.limits;

export function limitWord(remaining: number): string | undefined {
  if (remaining === 0) return text.screen.usedUp;
  const tone = quotaTone(remaining);
  if (tone === "danger") return text.screen.almostUsedUp;
  if (tone === "warn") return text.screen.low;
}

export function LimitWindowValue(props: {
  window: LimitWindow;
  muted?: boolean;
  compact?: boolean;
}) {
  const left = () => remainingOf(props.window);
  const fill = () => left() ?? 0;
  const tone = () => quotaTone(fill());
  const word = () =>
    props.muted && fill() > 0 ? undefined : limitWord(fill());
  const end = () => limitReset(props.window);
  const view = () => windowView(props.window);
  return (
    <span
      class="limits-window-value"
      data-tone={left() === null ? undefined : (tone() ?? "ok")}
      data-muted={props.muted ? "" : undefined}
    >
      <Show
        when={left() !== null}
        fallback={
          <span class="usage-window-text">
            {view().note ?? text.screen.noData}
          </span>
        }
      >
        <span class="limits-window-number">
          <strong class="usage-percent">
            {strings.quota.amount(fill(), "short") ?? strings.percentOf(0)}
          </strong>
          <Show when={word()}>
            {(value) => <span class="usage-window-text">{value()}</span>}
          </Show>
        </span>
        <Show when={!props.compact}>
          <Bar value={fill()} tone={tone()} />
        </Show>
      </Show>
      <Show when={!props.compact && props.window.state === "current" && end()}>
        {(value) => (
          <time
            class="usage-window-text"
            datetime={value()}
            data-reset-by={props.window.ends_by}
          >
            {props.window.ends_by === "length"
              ? text.notLater(value())
              : strings.usage.moment(value())}
          </time>
        )}
      </Show>
    </span>
  );
}
