// S3-H5: a handover pack's files, read-only, in monospace (handover.md 5.2,
// 5.3). On a phone it is its own screen with «Назад» and the actions in a bar
// at its bottom; on a desktop it opens in place, at most half the window high,
// with its own scroll (5.4).
import { For, Match, Show, Switch, createUniqueId, onSettled } from "solid-js";
import type { JSX } from "@solidjs/web";
import type { Common_AdapterHandoverFile } from "../ipc/wire.generated";
import { ChevronLeft } from "../components/icons";
import { strings } from "../strings";

const text = strings.handover;

export function PackView(props: {
  title: string;
  state: "loading" | "ready" | "failed" | "gone";
  files?: readonly Common_AdapterHandoverFile[];
  /** Lines above the files: where they go, whether they changed. */
  lines?: readonly string[];
  /** The confirmation's buttons. */
  actions?: JSX.Element;
  onBack: () => void;
}) {
  const heading = createUniqueId();
  let back: HTMLButtonElement | undefined;
  let screen: HTMLElement | undefined;
  onSettled(() => back?.focus());
  // Review B3: on a phone the pack covers the page, so Tab and Shift+Tab go
  // round inside it rather than to the controls hidden under it.
  const keepFocus = (event: KeyboardEvent) => {
    if (!screen || getComputedStyle(screen).position !== "fixed") return;
    const stops = Array.from(
      screen.querySelectorAll<HTMLElement>(
        'button:not([disabled]), [href], input:not([disabled]), textarea:not([disabled]), [tabindex]:not([tabindex="-1"])',
      ),
    ).filter((element) => element.getClientRects().length > 0);
    const first = stops[0];
    const last = stops.at(-1);
    if (!first || !last) return;
    const active = document.activeElement;
    if (event.shiftKey && (active === first || !screen.contains(active))) {
      event.preventDefault();
      last.focus();
    } else if (
      !event.shiftKey &&
      (active === last || !screen.contains(active))
    ) {
      event.preventDefault();
      first.focus();
    }
  };
  return (
    <section
      class="handover-pack"
      ref={(element) => (screen = element)}
      aria-labelledby={heading}
      onKeyDown={(event) => {
        if (event.key === "Tab") {
          keepFocus(event);
          return;
        }
        if (event.key !== "Escape" || event.defaultPrevented) return;
        event.preventDefault();
        props.onBack();
      }}
    >
      <div class="handover-pack-head">
        <button
          type="button"
          class="quiet handover-pack-back"
          ref={(element) => (back = element)}
          onClick={() => props.onBack()}
        >
          <ChevronLeft />
          {text.back}
        </button>
        <h6 id={heading}>{props.title}</h6>
      </div>
      <div
        class="handover-pack-body"
        tabindex="0"
        role="group"
        aria-label={props.title}
      >
        <For each={props.lines ?? []}>
          {(line) => <p class="handover-line">{line}</p>}
        </For>
        <Switch>
          <Match when={props.state === "loading"}>
            <p class="handover-why" role="status">
              {text.loading}
            </p>
          </Match>
          <Match when={props.state === "failed"}>
            <p class="handover-line" data-tone="warn">
              {text.packUnreadable}
            </p>
          </Match>
          <Match when={props.state === "gone"}>
            <p class="handover-line">{text.packGone}</p>
          </Match>
          <Match when={props.state === "ready"}>
            <For each={props.files ?? []}>
              {(file) => (
                <article class="handover-file">
                  <h6 translate="no">{file.name}</h6>
                  <pre translate="no">{file.text}</pre>
                </article>
              )}
            </For>
          </Match>
        </Switch>
      </div>
      <Show when={props.actions}>
        <div class="handover-pack-actions">{props.actions}</div>
      </Show>
    </section>
  );
}
