// App settings and empty states for the other rail pages.
import { For, Show } from "solid-js";
import { language, languages, setLanguage, strings } from "../strings";
import type { RailEntry } from "./sections";

const text = strings.shell;

export function SectionPage(props: { entry: RailEntry }) {
  return (
    <section class="section-page" aria-labelledby="section-title">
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
        <div class="language-setting">
          <label>
            <span>{text.language.label}</span>
            <select
              value={language()}
              onChange={(event) => setLanguage(event.currentTarget.value)}
            >
              <For each={languages}>
                {(code) => (
                  <option
                    value={code}
                    lang={code}
                    selected={language() === code}
                  >
                    {text.language.names[code]}
                  </option>
                )}
              </For>
            </select>
          </label>
          <p class="muted">{text.sectionText.settings}</p>
        </div>
      </Show>
    </section>
  );
}
