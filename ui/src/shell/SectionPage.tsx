// The rail's pages: «Настройки» in sections, and an empty state for the
// sections that have no data yet.
import { Show } from "solid-js";
import type { JSX } from "@solidjs/web";
import { strings } from "../strings";
import type { RailEntry } from "./section-list";
import { SettingsPage } from "./Settings";

const text = strings.shell;

export function SectionPage(props: {
  entry: RailEntry;
  /** The developer tools for «Настройки», where the build has them. */
  developer?: JSX.Element;
  developerShown?: boolean;
}) {
  return (
    <section
      class="section-page"
      data-section={props.entry.id}
      aria-labelledby="section-title"
    >
      <h2 id="section-title" tabindex="-1">
        {text.sections[props.entry.titleKey]}
      </h2>
      <Show
        when={props.entry.id === "settings"}
        fallback={
          <p class="section-empty">
            <span class="section-empty-title">{text.sectionLater}</span>
            <span>{text.sectionText[props.entry.id]}</span>
          </p>
        }
      >
        <SettingsPage
          developer={props.developer}
          developerShown={props.developerShown}
        />
      </Show>
    </section>
  );
}
