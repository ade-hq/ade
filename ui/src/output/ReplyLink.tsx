import { invoke } from "@tauri-apps/api/core";
import {
  Show,
  createEffect,
  createMemo,
  createSignal,
  createUniqueId,
  onCleanup,
} from "solid-js";
import type { JSX } from "@solidjs/web";
import { placeUnder } from "../shell/MoreMenu";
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
  const [hovered, setHovered] = createSignal(false);
  const [focused, setFocused] = createSignal(false);
  const shown = createMemo(() => hovered() || focused());
  let preview!: HTMLElement;
  let trigger!: HTMLElement;
  let address: HTMLElement | undefined;
  let press: { x: number; y: number; timer: number } | undefined;
  let held = false;
  // The focus is what a press on the link left there, not somebody at a key.
  let pressedFocus = false;

  function cancelPress() {
    if (press) window.clearTimeout(press.timer);
    press = undefined;
  }
  onCleanup(cancelPress);

  // The address lies over the page and moves nothing in the text (ADE-726).
  createEffect(shown, (open) => {
    if (!open) return;
    address?.showPopover?.();
    // Heard on the page, as the mouse alone gives the link no focus. The key is
    // taken only from a link with the focus: under the mouse it goes on, since
    // it can be meant to stop the agent in the terminal. The address then waits
    // for the mouse or the focus to come back.
    const escape = (event: KeyboardEvent) => {
      if (event.key !== "Escape") return;
      if (focused()) {
        event.preventDefault();
        event.stopPropagation();
      }
      setHovered(false);
      setFocused(false);
    };
    document.addEventListener("keydown", escape, true);
    return () => {
      document.removeEventListener("keydown", escape, true);
      address?.hidePopover?.();
    };
  });
  placeUnder(
    shown,
    () => preview,
    () => address,
    { fromStart: true },
  );
  // A finger's press or the wheel need not take the focus, and the address
  // would stay over the text that is being read.
  createEffect(focused, (open) => {
    if (!open) return;
    const away = (event: Event) => {
      if (
        event.type === "wheel" ||
        !(event.target instanceof Node && preview.contains(event.target))
      )
        setFocused(false);
    };
    document.addEventListener("pointerdown", away, true);
    document.addEventListener("wheel", away, { capture: true, passive: true });
    return () => {
      document.removeEventListener("pointerdown", away, true);
      document.removeEventListener("wheel", away, true);
    };
  });

  return (
    <>
      <span
        ref={(element) => (preview = element)}
        class={labelled ? "dialogue-link-preview" : undefined}
        onFocusIn={() => {
          if (labelled && !pressedFocus) setFocused(true);
        }}
        onFocusOut={() => {
          setFocused(false);
          // The window's own blur leaves the focus where it was.
          if (document.activeElement !== trigger) pressedFocus = false;
        }}
        onPointerEnter={(event) => {
          if (labelled && event.pointerType !== "touch") setHovered(true);
        }}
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
              pressedFocus = false;
              trigger.focus({ preventScroll: true });
              setFocused(true);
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
        onPointerLeave={() => {
          cancelPress();
          setHovered(false);
        }}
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
              if (event.detail !== 0) {
                pressedFocus = document.activeElement === trigger;
                setFocused(false);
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
            ref={(element) => (address = element)}
            id={previewId}
            class="dialogue-link-url"
            popover="manual"
            role="tooltip"
            dir="ltr"
          >
            {url.href}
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
