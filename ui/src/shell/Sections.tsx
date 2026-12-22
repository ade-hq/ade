// The app's sections: a rail on a wide window, a drawer from the menu button
// on narrower ones. Both hold the same links, the system state and the owner.
import { For, Show, createEffect, useContext } from "solid-js";
import { CoreSystemState } from "../core/CoreStatus";
import { ProjectsSourceContext } from "../data/projects-source";
import { strings } from "../strings";
import { useWaiting } from "../waiting/waiting";
import { ChevronDown } from "./icons";
import { useNotice } from "./notice";
import { showPlaceholderControls } from "./placeholder-controls";
import type { RailEntry, Section } from "./section-list";

const text = strings.shell;

/** A plain left click opens in place; any other click is the browser's. */
export function opensInPlace(event: MouseEvent): boolean {
  return (
    !event.defaultPrevented &&
    event.button === 0 &&
    !event.metaKey &&
    !event.ctrlKey &&
    !event.shiftKey &&
    !event.altKey
  );
}

/**
 * How much waits, beside «Обзор» and outside its link, whose name stays the
 * section's. A list that did not answer marks the count, so that it is never
 * taken for all there is; nothing shows only once every list said so.
 */
function WaitingCount() {
  const waiting = useWaiting();
  const said = () => {
    const state = waiting?.state();
    if (!waiting || !state || state === "away") return null;
    const total = waiting.total();
    if (state === "failed")
      return {
        state,
        shown: total > 0 ? `${strings.number(total)} !` : "!",
        read: strings.waiting.countFailed(total),
      };
    if (total > 0)
      return {
        state,
        shown: strings.number(total),
        read: strings.waiting.count(total),
      };
    return state === "loading"
      ? { state, shown: "…", read: strings.waiting.loading }
      : null;
  };
  return (
    <Show when={said()}>
      {(count) => (
        <span
          class="section-count"
          data-state={count().state}
          title={count().read}
        >
          <span aria-hidden="true">{count().shown}</span>
          <span class="visually-hidden">{count().read}</span>
        </span>
      )}
    </Show>
  );
}

function SectionsNav(props: SectionsProps) {
  const link = ({ id: section, titleKey, icon: SectionIcon }: RailEntry) => {
    return (
      <li data-rail-end={section === "settings" ? "" : undefined}>
        <a
          class="section-link"
          data-wrap-label={section === "local-models" ? "" : undefined}
          href={props.href(section)}
          aria-current={props.current === section ? "page" : undefined}
          onClick={(event) => {
            if (!opensInPlace(event)) return;
            event.preventDefault();
            props.onOpen(section);
          }}
        >
          <SectionIcon />
          <span>{text.sections[titleKey]}</span>
        </a>
        <Show when={section === "overview"}>
          <WaitingCount />
        </Show>
      </li>
    );
  };
  return (
    <nav class="sections-nav" aria-label={text.sectionsLabel}>
      <ul>
        <For each={props.entries}>{link}</For>
      </ul>
    </nav>
  );
}

function SystemFooter() {
  const notice = useNotice();
  // The real source shows the core's state and no demo owner (ADE-10o).
  const core = useContext(ProjectsSourceContext).core;
  if (core)
    return (
      <div class="sections-footer">
        <CoreSystemState core={core} />
      </div>
    );
  return (
    <div class="sections-footer">
      <p class="system-state">
        <span class="state-dot" aria-hidden="true" />
        {text.system}
      </p>
      <Show when={showPlaceholderControls}>
        <button
          type="button"
          class="user-row"
          onClick={() => notice.say(text.later.profile)}
        >
          <span class="user-avatar" aria-hidden="true">
            {text.user.slice(0, 1)}
          </span>
          <span class="user-text">
            <span class="user-name">{text.user}</span>
            <span class="user-hint">{text.userHint}</span>
          </span>
          <ChevronDown />
        </button>
      </Show>
    </div>
  );
}

export interface SectionsProps {
  entries: readonly RailEntry[];
  current: Section;
  href: (section: Section) => string;
  onOpen: (section: Section) => void;
}

/** The rail on a wide window; hidden by CSS where the drawer takes over. */
export function SectionsRail(props: SectionsProps) {
  return (
    <div class="sections">
      <SectionsNav
        entries={props.entries}
        current={props.current}
        href={props.href}
        onOpen={props.onOpen}
      />
      <SystemFooter />
    </div>
  );
}

/**
 * The same sections in a modal drawer. The native dialog keeps focus inside,
 * closes on Escape and gives focus back to the menu button.
 */
export function SectionsDrawer(
  props: SectionsProps & {
    id: string;
    open: boolean;
    onClose: () => void;
    returnFocus: () => HTMLElement | null;
  },
) {
  let dialog: HTMLDialogElement | undefined;

  createEffect(
    () => props.open,
    (open) => {
      if (!dialog) return;
      if (open && !dialog.open) dialog.showModal();
      if (!open && dialog.open) dialog.close();
    },
  );

  return (
    <dialog
      id={props.id}
      class="drawer"
      aria-label={text.menu}
      ref={(element) => (dialog = element)}
      onClose={() => {
        props.onClose();
        // Back to the menu button, unless a chosen section already took focus.
        const active = document.activeElement;
        if (!active || active === document.body || dialog?.contains(active))
          props.returnFocus()?.focus();
      }}
      onClick={(event) => {
        // A press on the backdrop lands on the dialog itself.
        if (event.target === event.currentTarget) dialog?.close();
      }}
    >
      <div class="drawer-body">
        <SectionsNav
          entries={props.entries}
          current={props.current}
          href={props.href}
          onOpen={(section) => {
            props.onOpen(section);
            dialog?.close();
          }}
        />
        <SystemFooter />
      </div>
    </dialog>
  );
}
