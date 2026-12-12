// The section «Обзор»: what waits for the owner in every project in one place
// (control.md section 10). Each project's pending approvals under its name,
// the project whose approval came last first. When a project's last approval
// goes, focus moves to the next project, else to the one before, else to the
// page's heading.
import { For, Show, createMemo, createUniqueId } from "solid-js";
import type { ControlActions } from "../data/projects-source";
import type { Common_ControlApproval } from "../ipc/wire.generated";
import { strings } from "../strings";
import { pendingApprovals } from "./approvals";
import { ApprovalRows, KeptConsents } from "./ApprovalRows";
import { createProjectNames } from "./CliSessions";
import "./control.css";

const text = strings.control.waiting;

interface ProjectApprovals {
  projectId: string | null;
  approvals: Common_ControlApproval[];
}

function byProject(
  approvals: readonly Common_ControlApproval[],
): ProjectApprovals[] {
  const groups = new Map<string | null, Common_ControlApproval[]>();
  // Newest first, so the first group is the one asked last.
  for (const approval of pendingApprovals(approvals)) {
    const list = groups.get(approval.project_id) ?? [];
    list.push(approval);
    groups.set(approval.project_id, list);
  }
  return [...groups].map(([projectId, list]) => ({
    projectId,
    approvals: list,
  }));
}

/** The next project's heading once this one has gone, else the page's. */
function afterGroup(block: Element | null) {
  const next = block?.nextElementSibling;
  const previous = block?.previousElementSibling;
  const page = block?.closest(".approvals-page");
  return () => {
    const group = [next, previous].find(
      (element) =>
        element?.isConnected && element.matches(".approvals-project"),
    );
    return (
      group?.querySelector<HTMLElement>("h3") ??
      (page?.isConnected
        ? page.ownerDocument.getElementById("section-title")
        : null)
    );
  };
}

function ProjectGroup(props: {
  group: ProjectApprovals;
  actions: ControlActions;
  name: string;
}) {
  const heading = createUniqueId();
  return (
    <section
      class="approvals-project"
      aria-labelledby={heading}
      data-project={props.group.projectId ?? ""}
    >
      <h3 id={heading}>
        <span>{props.name}</span>
        <span class="count">
          {strings.number(props.group.approvals.length)}
        </span>
      </h3>
      <ApprovalRows
        approvals={props.group.approvals}
        actions={props.actions}
        initial={5}
        afterLast={afterGroup}
      />
    </section>
  );
}

export function ApprovalsOverview(props: { actions: ControlActions }) {
  const projectName = createProjectNames();
  const groups = createMemo(() => byProject(props.actions.approvals()));
  return (
    <div class="approvals-page">
      <KeptConsents
        projectName={(projectId) => projectName(projectId) ?? text.noProject}
      />
      <Show
        when={groups().length > 0}
        fallback={
          <p class="ov-empty">
            <span class="ov-empty-title">{strings.overview.waiting.empty}</span>
            <span class="muted">{strings.overview.waiting.emptyText}</span>
          </p>
        }
      >
        <For each={groups()} keyed={(group) => group.projectId ?? ""}>
          {(group) => (
            <ProjectGroup
              group={group()}
              actions={props.actions}
              name={
                (group().projectId && projectName(group().projectId!)) ||
                text.noProject
              }
            />
          )}
        </For>
      </Show>
    </div>
  );
}
