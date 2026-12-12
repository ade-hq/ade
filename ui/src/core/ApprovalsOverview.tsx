// The section «Обзор»: what waits for the owner in every project in one place
// (control.md section 10). Each project's pending approvals under its name,
// the project whose approval came last first.
import { For, Show, createMemo, createUniqueId } from "solid-js";
import type { ControlActions } from "../data/projects-source";
import type { Common_ControlApproval } from "../ipc/wire.generated";
import { strings } from "../strings";
import { pendingApprovals } from "./approvals";
import { ApprovalRows } from "./Approvals";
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
      />
    </section>
  );
}

export function ApprovalsOverview(props: { actions: ControlActions }) {
  const projectName = createProjectNames();
  const groups = createMemo(() => byProject(props.actions.approvals()));
  return (
    <div class="approvals-page" aria-label={strings.overview.waiting.title}>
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
