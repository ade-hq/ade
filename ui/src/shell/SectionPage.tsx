// App settings and empty states for the other rail pages.
import { For, Show } from "solid-js";
import { AccountsSettings } from "../accounts/AccountsSettings";
import { NotificationSettings } from "../core/NotificationSettings";
import { ProjectsRootSettings } from "../core/ProjectsRootSettings";
import { LanSettings } from "../lan/LanSettings";
import { language, languages, setLanguage, strings } from "../strings";
import { screenReaderMode, setScreenReaderMode } from "../terminal/preferences";
import type { RailEntry } from "./section-list";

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
        <ProjectsRootSettings />
        <AccountsSettings />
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
        <label class="terminal-screen-reader">
          <span>{strings.terminal.screenReader}</span>
          <input
            type="checkbox"
            role="switch"
            checked={screenReaderMode()}
            onChange={(event) =>
              setScreenReaderMode(event.currentTarget.checked)
            }
          />
        </label>
        <NotificationSettings />
        <LanSettings />
      </Show>
    </section>
  );
}
