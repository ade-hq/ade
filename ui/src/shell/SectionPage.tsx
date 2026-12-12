// The rail's pages: «Лимиты» and «Ресурсы», «Настройки» in sections, and an
// empty state for the sections that have no data yet.
import { Match, Show, Switch } from "solid-js";
import type { JSX } from "@solidjs/web";
import { CurrentRestoreSummary } from "../core/RestoreSummary";
import { useCore } from "../core/parts";
import { strings } from "../strings";
import { UsagePage } from "../usage/UsagePages";
import type { RailEntry } from "./section-list";
import { SettingsPage } from "./Settings";

const text = strings.shell;

export function SectionPage(props: {
  entry: RailEntry;
  /** The developer tools for «Настройки», where the build has them. */
  developer?: JSX.Element;
  developerShown?: boolean;
}) {
  const core = useCore();
  const hasRestore = () =>
    props.entry.id === "overview" && Boolean(core?.restoreSummary().length);
  const title = () => text.sections[props.entry.titleKey];
  const usage = () => {
    const { id } = props.entry;
    return id === "limits" || id === "resources" ? id : null;
  };
  /** What a section without data yet will show. */
  const later = () => {
    const { id } = props.entry;
    return id === "agents" || id === "overview" ? text.sectionText[id] : null;
  };
  return (
    <section
      class="section-page"
      data-section={props.entry.id}
      aria-labelledby="section-title"
    >
      <Switch>
        {/* Their title shares its line with the scope and the read time. */}
        <Match when={usage()} keyed>
          {(id) => <UsagePage section={id} title={title()} />}
        </Match>
        <Match when={hasRestore()}>
          <h2 id="section-title" tabindex="-1">
            {strings.windowClose.attention}
          </h2>
          <CurrentRestoreSummary />
        </Match>
        <Match when={!usage()}>
          <h2 id="section-title" tabindex="-1">
            {title()}
          </h2>
          <Show when={props.entry.id === "settings"}>
            <SettingsPage
              developer={props.developer}
              developerShown={props.developerShown}
            />
          </Show>
          <Show when={later()}>
            {(said) => (
              <p class="section-empty">
                <span class="section-empty-title">{text.sectionLater}</span>
                <span>{said()}</span>
              </p>
            )}
          </Show>
        </Match>
      </Switch>
    </section>
  );
}
