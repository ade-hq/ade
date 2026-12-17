import { invoke, isTauri } from "@tauri-apps/api/core";
import {
  For,
  Show,
  createSignal,
  createUniqueId,
  flush,
  onCleanup,
} from "solid-js";
import { CopyIcon } from "../components/icons";
import { strings } from "../strings";
import { createPhone } from "../team/TaskParts";
import { onHost, webTarget, type OutputAction } from "./detect";
import "./output.css";

const text = strings.terminal.output;

function copyLegacy(): boolean {
  try {
    return document.execCommand("copy");
  } catch {
    return false;
  }
}

export function OutputRow(props: {
  item: OutputAction;
  desktop: boolean;
  phone: boolean;
  inline?: boolean;
  current?: (item: OutputAction) => boolean;
}) {
  const item = props.item;
  const url = item.kind === "link" ? webTarget(item.value) : undefined;
  const hostOnly = () => url && !props.desktop && onHost(url);
  const valid = () => props.current?.(item) ?? true;
  const fallbackLabel = createUniqueId();
  const [fallback, setFallback] = createSignal(false);
  const [status, setStatus] = createSignal<"copied" | "openFailed">();
  let field: HTMLTextAreaElement | undefined;
  let button!: HTMLButtonElement;
  let pressed: { x: number; y: number; timer: number } | undefined;

  function cancelPress() {
    if (pressed) window.clearTimeout(pressed.timer);
    pressed = undefined;
  }
  onCleanup(cancelPress);

  function revealChoices() {
    if (!valid()) return;
    button.scrollIntoView({ block: "nearest" });
    button.focus({ preventScroll: true });
  }

  function selectField() {
    setFallback(true);
    // The legacy clipboard call must stay in the tap that mounted this field.
    flush();
    if (!field?.isConnected) return false;
    field.focus({ preventScroll: true });
    field.setSelectionRange(0, field.value.length);
    return true;
  }

  async function copy() {
    if (!valid()) return;
    setStatus(undefined);
    if (navigator.clipboard?.writeText) {
      try {
        await navigator.clipboard.writeText(item.value);
        setFallback(false);
        setStatus("copied");
        return;
      } catch {
        if (!valid() || !button.isConnected) return;
        selectField();
        return;
      }
    }

    // LAN HTTP has no async clipboard API. Use the active tap to attempt
    // the legacy copy, retaining the same field if the browser denies it.
    if (selectField() && copyLegacy()) {
      setFallback(false);
      button.focus({ preventScroll: true });
      setStatus("copied");
    }
  }

  const copyLabel = () => {
    switch (item.kind) {
      case "command":
      case "text":
        return text.copyCommand;
      case "code":
        return props.inline ? text.copyCommand : text.copyCode;
      case "partial":
        return text.copyPartial;
      case "link":
        return text.copyLink;
      case "path":
        return text.copyPath;
    }
  };

  const copyButton = () => (
    <button
      ref={(element) => (button = element)}
      class={props.inline ? "icon-button output-code-copy" : "quiet"}
      type="button"
      title={props.inline ? copyLabel() : undefined}
      aria-label={props.inline ? copyLabel() : undefined}
      onClick={() => void copy()}
    >
      {props.inline ? <CopyIcon /> : copyLabel()}
    </button>
  );

  const label = (
    <Show when={item.label && item.label !== item.value}>
      <span class="output-label" dir="auto">
        {item.label}
      </span>
    </Show>
  );

  const content = (
    <>
      <Show when={props.inline} fallback={label}>
        <div class="output-code-header">
          {label}
          {copyButton()}
        </div>
      </Show>
      <pre
        class="output-value"
        dir={item.kind === "link" || item.kind === "path" ? "ltr" : "auto"}
        onPointerDown={(event) => {
          if (event.pointerType !== "touch") return;
          cancelPress();
          pressed = {
            x: event.clientX,
            y: event.clientY,
            timer: window.setTimeout(() => {
              cancelPress();
              revealChoices();
            }, 500),
          };
        }}
        onPointerMove={(event) => {
          if (
            pressed &&
            Math.hypot(event.clientX - pressed.x, event.clientY - pressed.y) >
              10
          )
            cancelPress();
        }}
        onPointerUp={cancelPress}
        onPointerCancel={cancelPress}
        onPointerLeave={cancelPress}
        onContextMenu={(event) => {
          if (!props.phone) return;
          event.preventDefault();
          revealChoices();
        }}
      >
        {props.inline ? <code>{item.value}</code> : item.value}
      </pre>
      <Show
        when={
          item.kind === "partial" ||
          hostOnly() ||
          (props.phone && item.kind === "path")
        }
      >
        <span class="output-label">
          {item.kind === "partial"
            ? text.partial
            : hostOnly()
              ? text.hostAddress
              : text.hostFile}
        </span>
      </Show>
      <Show when={url && item.label && item.label !== item.value}>
        <span class="output-label" dir="ltr">
          {url?.hostname}
        </span>
      </Show>
      <Show when={!props.inline}>
        <div class="output-buttons">
          {copyButton()}
          <Show when={hostOnly() ? undefined : url}>
            {(target) => (
              <Show
                when={props.desktop || props.phone}
                fallback={
                  <a
                    class="quiet"
                    href={target().href}
                    target="_blank"
                    rel="noopener noreferrer"
                    onClick={(event) => {
                      if (!valid()) event.preventDefault();
                    }}
                  >
                    {text.openBrowser}
                  </a>
                }
              >
                <button
                  class="quiet"
                  type="button"
                  onClick={() => {
                    if (!valid()) return;
                    if (props.desktop) {
                      setStatus(undefined);
                      void invoke("open_output_url", {
                        target: item.value,
                      }).catch(() => setStatus("openFailed"));
                    } else {
                      window.open(
                        target().href,
                        "_blank",
                        "noopener,noreferrer",
                      );
                    }
                  }}
                >
                  {props.desktop ? text.openBrowser : text.openPhone}
                </button>
              </Show>
            )}
          </Show>
        </div>
      </Show>
      <Show when={fallback()}>
        <label id={fallbackLabel} class="output-label">
          {text.manualCopy}
        </label>
        <textarea
          ref={(element) => (field = element)}
          aria-labelledby={fallbackLabel}
          class="output-copy-field"
          rows={2}
          readonly
          value={item.value}
        />
      </Show>
      <span class="output-status" role="status">
        <Show when={status()}>{text[status()!]}</Show>
      </span>
    </>
  );
  return props.inline ? (
    <div class="output-row" data-kind={item.kind}>
      {content}
    </div>
  ) : (
    <li class="output-row" data-kind={item.kind}>
      {content}
    </li>
  );
}

export function OutputActions(props: {
  items: OutputAction[];
  id?: string;
  current?: (item: OutputAction) => boolean;
  close?: () => void;
}) {
  const desktop = isTauri();
  const phone = createPhone();
  const heading = createUniqueId();

  return (
    <section
      class="output-actions"
      id={props.id}
      aria-labelledby={heading}
      onKeyDown={(event) => {
        if (event.key === "Escape" && props.close) {
          event.stopPropagation();
          props.close();
        }
      }}
    >
      <header>
        <h6 id={heading}>{text.title}</h6>
        <Show when={props.close}>
          <button type="button" class="quiet" onClick={props.close}>
            {text.close}
          </button>
        </Show>
      </header>
      <Show
        when={props.items.length}
        fallback={<p class="output-label">{text.empty}</p>}
      >
        <ul class="output-list">
          <For each={props.items}>
            {(item) => (
              <OutputRow
                item={item}
                desktop={desktop}
                phone={!desktop && phone()}
                current={props.current}
              />
            )}
          </For>
        </ul>
      </Show>
    </section>
  );
}
