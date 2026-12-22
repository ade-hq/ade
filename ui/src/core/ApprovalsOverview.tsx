// The pending approvals of every project, as «Обзор» lists them (control.md
// section 10): oldest first, consecutive ones of a project under its name.
// The name is on every row, so the heading over a run is for a screen reader
// and for the focus: when a project's last approval goes, focus moves to the
// next project, else to the one before, else to the page's heading.
import { For, createMemo, createUniqueId } from "solid-js";
import type { ControlActions } from "../data/projects-source";
import type { Common_ControlApproval } from "../ipc/wire.generated";
import { strings } from "../strings";
import { ApprovalRows } from "./ApprovalRows";
import "./control.css";

const text = strings.control.waiting;

interface ApprovalRun {
  key: string;
  projectId: string | null;
  approvals: Common_ControlApproval[];
}

function byProject(approvals: readonly Common_ControlApproval[]) {
  const runs: ApprovalRun[] = [];
  const seen = new Map<string | null, number>();
  for (const approval of approvals) {
    const projectId = approval.project_id;
    const last = runs.at(-1);
    if (last?.projectId === projectId) {
      last.approvals.push(approval);
      continue;
    }
    const turn = seen.get(projectId) ?? 0;
    seen.set(projectId, turn + 1);
    runs.push({
      key: `${projectId ?? ""}:${String(turn)}`,
      projectId,
      approvals: [approval],
    });
  }
  return runs;
}

/** The next project's heading once this one has gone, else the page's. */
function afterGroup(block: Element | null) {
  const next = block?.nextElementSibling;
  const previous = block?.previousElementSibling;
  const page = block?.closest(".section-page");
  return () => {
    const group = [next, previous].find(
      (element) =>
        element?.isConnected && element.matches(".approvals-project"),
    );
    return (
      group?.querySelector<HTMLElement>("h4") ??
      (page?.isConnected
        ? page.ownerDocument.getElementById("section-title")
        : null)
    );
  };
}

function ProjectGroup(props: {
  run: ApprovalRun;
  actions: ControlActions;
  name: string;
}) {
  const heading = createUniqueId();
  return (
    <section
      class="approvals-project"
      aria-labelledby={heading}
      data-project={props.run.projectId ?? ""}
    >
      <h4 id={heading}>
        <span>{props.name}</span>{" "}
        <span class="count">{strings.number(props.run.approvals.length)}</span>
      </h4>
      <ApprovalRows
        approvals={props.run.approvals}
        actions={props.actions}
        initial={5}
        afterLast={afterGroup}
        project={props.name}
      />
    </section>
  );
}

export function ApprovalsOverview(props: {
  actions: ControlActions;
  /** Pending ones only, the oldest first. */
  approvals: readonly Common_ControlApproval[];
  projectName: (projectId: string) => string | undefined;
}) {
  const runs = createMemo(() => byProject(props.approvals));
  return (
    <div class="approvals-page">
      <For each={runs()} keyed={(run) => run.key}>
        {(run) => (
          <ProjectGroup
            run={run()}
            actions={props.actions}
            name={
              (run().projectId && props.projectName(run().projectId!)) ||
              text.noProject
            }
          />
        )}
      </For>
    </div>
  );
}
