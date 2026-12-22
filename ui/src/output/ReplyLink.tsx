import { invoke } from "@tauri-apps/api/core";
import { Show, createSignal, createUniqueId, onCleanup } from "solid-js";
import type { JSX } from "@solidjs/web";
import { strings } from "../strings";
import { onHost, webTarget, type OutputAction } from "./detect";

const text = strings.terminal.output;

/** A link in an agent's text. A target that is not HTTP(S) stays its source. */
export function ReplyLink(props: {
  item: OutputAction;
  desktop: boolean;
  raw: string;
  /** How the place it stands in shows its words; as they are without it. */
  words?: (text: string) => JSX.Element;
}) {
  const words = (value: string) => props.words?.(value) ?? value;
  const url = webTarget(props.item.value);
  if (!url) return <>{words(props.raw)}</>;

  const hostOnly = !props.desktop && onHost(url);
  const labelled =
    props.item.label !== url.href && props.item.label !== props.item.value;
  const previewId = labelled ? createUniqueId() : undefined;
  const [failed, setFailed] = createSignal(false);
  let trigger!: HTMLElement;
  let press: { x: number; y: number; timer: number } | undefined;
  let held = false;

  function cancelPress() {
    if (press) window.clearTimeout(press.timer);
    press = undefined;
  }
  onCleanup(cancelPress);

  return (
    <>
      <span
        class={labelled ? "dialogue-link-preview" : undefined}
        onPointerDown={(event) => {
          cancelPress();
          held = false;
          if (!labelled || event.pointerType !== "touch") return;
          press = {
            x: event.clientX,
            y: event.clientY,
            timer: window.setTimeout(() => {
              cancelPress();
              held = true;
              trigger.focus({ preventScroll: true });
            }, 500),
          };
        }}
        onPointerMove={(event) => {
          if (
            press &&
            Math.hypot(event.clientX - press.x, event.clientY - press.y) > 10
          )
            cancelPress();
        }}
        onPointerUp={cancelPress}
        onPointerCancel={cancelPress}
        onPointerLeave={cancelPress}
        onContextMenu={(event) => {
          if (press || held) event.preventDefault();
        }}
      >
        <Show
          when={!hostOnly}
          fallback={
            <span
              ref={(element) => (trigger = element)}
              tabindex={labelled ? 0 : undefined}
              aria-describedby={previewId}
            >
              {words(props.item.label ?? "")}
            </span>
          }
        >
          <a
            ref={(element) => (trigger = element)}
            href={url.href}
            target="_blank"
            rel="noopener noreferrer"
            aria-describedby={previewId}
            onClick={(event) => {
              if (held && event.detail !== 0) {
                held = false;
                event.preventDefault();
                return;
              }
              if (!props.desktop) return;
              event.preventDefault();
              setFailed(false);
              void invoke("open_output_url", {
                target: props.item.value,
              }).catch(() => setFailed(true));
            }}
            onAuxClick={(event) => {
              if (props.desktop) event.preventDefault();
            }}
          >
            {words(props.item.label ?? "")}
          </a>
        </Show>
        <Show when={labelled}>
          {" "}
          <bdi class="dialogue-link-target" dir="ltr">
            {words(`(${url.hostname})`)}
          </bdi>
          <span
            id={previewId}
            class="dialogue-link-url"
            role="tooltip"
            dir="ltr"
          >
            {words(url.href)}
          </span>
        </Show>
      </span>
      <Show when={hostOnly}>
        {" "}
        <span class="output-label">{text.hostAddress}</span>
      </Show>
      <span class="output-status" role="status">
        <Show when={failed()}>{text.openFailed}</Show>
      </span>
    </>
  );
}
