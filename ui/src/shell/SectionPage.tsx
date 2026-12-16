// The rail's pages: «Агенты» with every project's roles (ADE-182), «Лимиты»
// and «Ресурсы», «Настройки» in sections, and «Обзор» with what waits.
import { Match, Show, Switch } from "solid-js";
import type { JSX } from "@solidjs/web";
import { useControlActions } from "../core/ApprovalRows";
import { ApprovalsOverview } from "../core/ApprovalsOverview";
import { CurrentRestoreSummary } from "../core/RestoreSummary";
import { useCore } from "../core/parts";
import { strings } from "../strings";
import { GlobalRoster } from "../team/GlobalRoster";
import { LocalModelsPage } from "../usage/LocalModelsPage";
import { UsagePage } from "../usage/UsagePages";
import type { RailEntry } from "./section-list";
import { SettingsPage } from "./Settings";

const text = strings.shell;

/** What a section without data yet will show. */
function LaterNote(props: { said: string }) {
  return (
    <p class="section-empty">
      <span class="section-empty-title">{text.sectionLater}</span>
      <span>{props.said}</span>
    </p>
  );
}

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
  // control.md section 10: «Обзор» lists what waits in every project.
  const control = useControlActions();
  const waiting = () => (props.entry.id === "overview" ? control() : null);
  const usage = () => {
    const { id } = props.entry;
    return id === "limits" || id === "resources" ? id : null;
  };
  /** What «Обзор» shows without role control and a restore. */
  const later = () =>
    props.entry.id === "overview" && !waiting() && !hasRestore()
      ? text.sectionText.overview
      : null;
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
            {(actions) => (
              <ApprovalsOverview
                actions={actions()}
                empty={
                  <Show when={!hasRestore()}>
                    <LaterNote said={text.sectionText.overview} />
                  </Show>
                }
              />
            )}
          </Show>
          <Show when={later()}>{(said) => <LaterNote said={said()} />}</Show>
        </Match>
      </Switch>
    </section>
  );
}
