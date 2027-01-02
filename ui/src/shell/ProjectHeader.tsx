// The project page's header: icon, name with its state, where it lives, and
// the branch its folder is on.
import type { JSX } from "@solidjs/web";
import { Show, onSettled } from "solid-js";
import {
  isActiveProject,
  noBranchWords,
  ProjectIcon,
  ProjectStateLine,
  projectStateText,
  useFolderHead,
  usePaused,
  useRunning,
} from "../components/ProjectsRail";
import { OpenInIde } from "../core/Editor";
import { useAway } from "../core/parts";
import type { Project } from "../data/projects-source";
import { strings } from "../strings";
import { InfoIcon, MoreIcon } from "./icons";
import { MoreMenu } from "./MoreMenu";
import { COMPACT_TERMINALS, createMedia } from "./phone";
import { useNotice } from "./notice";
import { showPlaceholderControls } from "./placeholder-controls";
import { measureSticky } from "./sticky";

const text = strings.shell;

function StateBadge(props: { project: Project }) {
  // ADE-266 (a): the same count as the agent's tab and the projects row.
  const running = useRunning();
  const away = useAway();
  const paused = usePaused();
  const active = () => isActiveProject(props.project, running(props.project));
  const tone = () =>
    props.project.state === "not_a_repository"
      ? "danger"
      : props.project.state !== "ok" || paused(props.project)
        ? "warn"
        : active()
          ? "ok"
          : "idle";
  return (
    <span class="state-badge" data-tone={tone()}>
      <span class="state-dot" aria-hidden="true" />
      <Show
        when={props.project.state === "ok"}
        fallback={strings.projects.state[props.project.state]}
      >
        {away()
          ? text.badge.away
          : paused(props.project)
            ? text.badge.paused
            : active()
              ? text.badge.active
              : text.badge.idle}
      </Show>
    </span>
  );
}

export function ProjectHeader(props: {
  project: Project;
  terminals?: boolean;
  run?: JSX.Element;
  editorFolder?: string;
}) {
  const notice = useNotice();
  const compactView = createMedia(COMPACT_TERMINALS);
  const compact = () => props.terminals && compactView();
  const running = useRunning();
  const folderOf = useFolderHead();
  const branch = () => {
    // «Папка не найдена» beside it says it already.
    if (props.project.state === "missing") return "";
    const head = folderOf(props.project);
    return head.kind === "branch"
      ? text.folder.branch(head.name)
      : noBranchWords(head);
  };
  // The line drops whole parts that do not fit; the tooltip has all of it.
  // ADE-73: the path is in the tooltips only, as on the project cards.
  const subtitle = () =>
    [
      props.project.path,
      projectStateText(props.project, running(props.project)),
      branch(),
    ]
      .filter(Boolean)
      .join(" · ");
  let head: HTMLDivElement | undefined;
  onSettled(() => {
    if (head) measureSticky(head, "--project-head-block-size");
  });
  const extra = () => (
    <div class="project-head-extra">
      <ProjectIcon name={props.project.name} large />
      <StateBadge project={props.project} />
      <p class="project-head-kind" title={subtitle()}>
        {/* Read with the line, as the tooltip shows it. */}
        <span class="visually-hidden" translate="no">
          {props.project.path} ·{" "}
        </span>
        {/* The space after each separator counts only on a phone, where
              the line is plain text and may break there. */}
        <span class="project-head-part">
          <ProjectStateLine project={props.project} />
        </span>
        <Show when={branch()}>
          <span class="project-head-part" translate="no">
            <span class="project-head-sep" aria-hidden="true">
              ·
            </span>{" "}
            {branch()}
          </span>
        </Show>
      </p>
      <Show when={props.editorFolder}>
        {(folder) => (
          <OpenInIde class="ov-button project-head-ide" folder={folder()} />
        )}
      </Show>
      <Show when={showPlaceholderControls}>
        <div class="project-head-actions">
          <button
            type="button"
            class="icon-button project-head-more"
            aria-label={text.header.more}
            onClick={() => notice.say(text.later.more)}
          >
            <MoreIcon />
          </button>
        </div>
      </Show>
    </div>
  );
  return (
    <div
      class="project-head"
      data-compact={compact() ? "" : undefined}
      data-editor={props.editorFolder ? "" : undefined}
      data-placeholder-controls={showPlaceholderControls ? "" : undefined}
    >
      <div class="project-head-main" ref={(element) => (head = element)}>
        <div class="project-head-title">
          <h2
            id="project-title"
            tabindex="-1"
            title={text.card.tooltip(props.project.name, props.project.path)}
          >
            {props.project.name}
          </h2>
          <StateBadge project={props.project} />
        </div>
        {props.run}
      </div>
      <Show when={compact()} fallback={extra()}>
        <MoreMenu
          class="project-details"
          label={text.header.details}
          icon={<InfoIcon />}
        >
          {extra()}
        </MoreMenu>
      </Show>
    </div>
  );
}
