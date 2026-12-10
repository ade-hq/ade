// ADE-73: «⋯», a button and the actions under it. The panel opens under the
// button and closes on a choice, Escape (focus back on the button), a press
// outside it, or when focus leaves it.
import { createEffect, createSignal, createUniqueId } from "solid-js";
import type { JSX } from "@solidjs/web";
import { InfoIcon, MoreIcon } from "./icons";
import "./menus.css";

/** Closes `open` on a press outside `root` while it is open. */
function closeOutside(
  open: () => boolean,
  close: () => void,
  root: () => HTMLElement | undefined,
) {
  createEffect(open, (shown) => {
    if (!shown) return;
    const outside = (event: PointerEvent) => {
      const element = root();
      if (
        element &&
        event.target instanceof Node &&
        element.contains(event.target)
      )
        return;
      close();
    };
    document.addEventListener("pointerdown", outside);
    return () => document.removeEventListener("pointerdown", outside);
  });
}

export function MoreMenu(props: {
  /** The button's name: what the actions are for. */
  label: string;
  class?: string;
  children: JSX.Element;
}) {
  const id = createUniqueId();
  const [open, setOpen] = createSignal(false);
  let root: HTMLDivElement | undefined;
  let toggle: HTMLButtonElement | undefined;
  closeOutside(
    open,
    () => setOpen(false),
    () => root,
  );
  return (
    <div
      class={props.class ? `more-menu ${props.class}` : "more-menu"}
      ref={(element) => (root = element)}
      onKeyDown={(event) => {
        if (event.key !== "Escape" || !open()) return;
        event.preventDefault();
        event.stopPropagation();
        setOpen(false);
        toggle?.focus();
      }}
      onFocusOut={(event) => {
        const next = event.relatedTarget;
        if (open() && next instanceof Node && root && !root.contains(next))
          setOpen(false);
      }}
    >
      <button
        type="button"
        class="icon-button more-menu-toggle"
        aria-label={props.label}
        title={props.label}
        aria-expanded={open() ? "true" : "false"}
        aria-controls={id}
        ref={(element) => (toggle = element)}
        onClick={() => setOpen((shown) => !shown)}
      >
        <MoreIcon />
      </button>
      <div
        id={id}
        class="more-menu-list"
        role="group"
        aria-label={props.label}
        hidden={!open()}
        onClick={(event) => {
          // A choice closes it; a field inside it (a dropdown) does not.
          if (
            event.target instanceof Element &&
            event.target.closest(".more-menu-list > button")
          )
            setOpen(false);
        }}
      >
        {props.children}
      </div>
    </div>
  );
}

/**
 * ⓘ: explanations kept off the screen until asked for. The button's tooltip
 * and description carry the text too, so it is read without opening.
 */
export function InfoTip(props: {
  label: string;
  /** The text as one line, for the tooltip and the description. */
  summary: string;
  children: JSX.Element;
}) {
  const id = createUniqueId();
  const described = createUniqueId();
  const [open, setOpen] = createSignal(false);
  let root: HTMLSpanElement | undefined;
  let toggle: HTMLButtonElement | undefined;
  closeOutside(
    open,
    () => setOpen(false),
    () => root,
  );
  return (
    <span
      class="info-tip"
      ref={(element) => (root = element)}
      onKeyDown={(event) => {
        if (event.key !== "Escape" || !open()) return;
        event.preventDefault();
        event.stopPropagation();
        setOpen(false);
        toggle?.focus();
      }}
    >
      <button
        type="button"
        class="icon-button info-tip-toggle"
        aria-label={props.label}
        title={props.summary}
        aria-describedby={described}
        aria-expanded={open() ? "true" : "false"}
        aria-controls={id}
        ref={(element) => (toggle = element)}
        onClick={() => setOpen((shown) => !shown)}
      >
        <InfoIcon />
      </button>
      <span id={described} hidden>
        {props.summary}
      </span>
      <div id={id} class="info-tip-panel" hidden={!open()}>
        {props.children}
      </div>
    </span>
  );
}
