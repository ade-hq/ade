import { useContext } from "solid-js";
import { CoreProjectRemoval } from "../core/SettingsPanel";
import { CoreWorktreeTab } from "../core/WorktreePanel";
import { ProjectsSourceContext, type Project } from "../data/projects-source";
import { CiTab } from "../overview/CiTab";
import { CodeTab } from "../overview/CodeTab";
import { createOverviewLinks } from "../overview/links";
import { Overview } from "../overview/Overview";
import { OverviewSourceContext } from "../overview/overview-source";
import { SettingsTab } from "../overview/SettingsTab";
import { TabSlot } from "../overview/TabSlot";
import { WorktreeTab } from "../overview/WorktreeTab";
import { ProjectHeader } from "../shell/ProjectHeader";
import { strings } from "../strings";
import { createProjectTeam } from "../team/project-team";
import { ProjectTabBar, createProjectTabs } from "../team/ProjectTabs";
import { TeamPanels, type TeamTarget } from "../team/TeamWork";
import { ChevronLeft } from "./icons";

const text = strings.page;

export function BackButton(props: { onBack: () => void }) {
  return (
    <button type="button" class="back" onClick={() => props.onBack()}>
      <ChevronLeft />
      {text.back}
    </button>
  );
}

export function ProjectPage(props: { project: Project; onBack: () => void }) {
  // The overview's PM, «Ждёт вас» and limits, «Задачи» and «Агенты» read one team.
  const team = createProjectTeam(() => props.project.id);
  const ci = useContext(OverviewSourceContext).watchCi?.(
    () => props.project.id,
  );
  const tabs = createProjectTabs();
  // The team panels hand over how to open a task or an agent in them.
  let openTeam: ((target: TeamTarget) => void) | undefined;
  const links = createOverviewLinks(tabs, (target) => openTeam?.(target));
  // On the real source the Worktree and Settings tabs act through the core.
  const core = useContext(ProjectsSourceContext).core;

  return (
    <article class="project-page" aria-labelledby="project-title">
      <BackButton onBack={props.onBack} />
      <ProjectHeader project={props.project} />

      <ProjectTabBar tabs={tabs} />

      <div
        role="tabpanel"
        id={tabs.ids("overview").panel}
        aria-labelledby={tabs.ids("overview").tab}
        class="project-panel project-panel-overview"
        hidden={tabs.selected() !== "overview"}
      >
        <Overview
          project={props.project}
          team={team}
          links={links}
          ci={ci?.()}
        />
      </div>

      <TeamPanels
        team={team}
        ids={tabs.ids}
        selected={tabs.selected()}
        onTab={(tab) => tabs.select(tab)}
        onLink={(open) => (openTeam = open)}
      />
      <TabSlot tab="code" tabs={tabs}>
        <CodeTab project={props.project} />
      </TabSlot>
      <TabSlot tab="worktree" tabs={tabs}>
        {core ? (
          <CoreWorktreeTab
            core={core}
            project={props.project}
            open={tabs.selected() === "worktree"}
          />
        ) : (
          <WorktreeTab project={props.project} />
        )}
      </TabSlot>
      <TabSlot tab="ci" tabs={tabs}>
        <CiTab project={props.project} ci={ci?.()} />
      </TabSlot>
      <TabSlot tab="settings" tabs={tabs}>
        <SettingsTab
          project={props.project}
          remove={
            core ? (
              <CoreProjectRemoval
                core={core}
                project={props.project}
                onRemoved={props.onBack}
              />
            ) : undefined
          }
        />
      </TabSlot>
    </article>
  );
}
