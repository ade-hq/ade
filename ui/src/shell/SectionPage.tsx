// The rail's pages: «Агенты» with every project's roles (ADE-182), «Лимиты»
// and «Ресурсы», «Настройки» in sections, and «Обзор» with what waits and,
// under it, what each project is doing now.
import { Match, Show, Switch } from "solid-js";
import type { JSX } from "@solidjs/web";
import { CurrentRestoreSummary } from "../core/RestoreSummary";
import { useCore } from "../core/parts";
import { strings } from "../strings";
import { GlobalRoster } from "../team/GlobalRoster";
import { LocalModelsPage } from "../usage/LocalModelsPage";
import { UsagePage } from "../usage/UsagePages";
import { ProjectSummary } from "../waiting/ProjectSummary";
import { useWaiting } from "../waiting/waiting";
import { WaitingOverview } from "../waiting/WaitingOverview";
import type { WaitingOpeners } from "../waiting/WaitingRows";
import type { RailEntry } from "./section-list";
import { SettingsPage } from "./Settings";

const text = strings.shell;

/** What a section will show, while it has nothing. */
function LaterNote(props: { said: string; title: string }) {
  return (
    <p class="section-empty">
      <span class="section-empty-title">{props.title}</span>
      <span>{props.said}</span>
    </p>
  );
}

export function SectionPage(props: {
  entry: RailEntry;
  /** Where a row of «Обзор» leads that opens another place. */
  open: WaitingOpeners;
  /** The developer tools for «Настройки», where the build has them. */
  developer?: JSX.Element;
  developerShown?: boolean;
}) {
  const core = useCore();
  const hasRestore = () =>
    props.entry.id === "overview" && Boolean(core?.restoreSummary().length);
  const title = () => text.sections[props.entry.titleKey];
  // «Обзор» lists what waits in every project.
  const list = useWaiting();
  const waiting = () => (props.entry.id === "overview" ? list : null);
  const usage = () => {
    const { id } = props.entry;
    return id === "limits" || id === "resources" ? id : null;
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
        <Match when={props.entry.id === "local-models"}>
          <LocalModelsPage title={title()} />
        </Match>
        <Match when={!usage()}>
          <h2 id="section-title" tabindex="-1">
            {hasRestore() ? strings.windowClose.attention : title()}
          </h2>
          <Show when={hasRestore()}>
            <CurrentRestoreSummary />
          </Show>
          <Show when={props.entry.id === "agents"}>
            <GlobalRoster />
          </Show>
          <Show when={props.entry.id === "settings"}>
            <SettingsPage
              developer={props.developer}
              developerShown={props.developerShown}
            />
          </Show>
          <Show when={waiting()}>
            {(known) => (
              <>
                <WaitingOverview
                  waiting={known()}
                  open={props.open}
                  empty={
                    <Show when={!hasRestore()}>
                      <Show
                        when={core}
                        fallback={
                          <LaterNote
                            title={text.sectionLater}
                            said={text.sectionText.overview}
                          />
                        }
                      >
                        <p class="section-empty waiting-none">
                          {strings.overview.waiting.empty}
                        </p>
                      </Show>
                    </Show>
                  }
                />
                <ProjectSummary waiting={known()} open={props.open} />
              </>
            )}
          </Show>
        </Match>
      </Switch>
    </section>
  );
}
