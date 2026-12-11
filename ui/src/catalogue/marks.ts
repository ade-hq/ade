// The role tab's "restart to apply" marks for the ADE-101 mock, from the demo
// store and the active language.
import { strings } from "../strings";
import type { ApplyMarks } from "../team/AgentView";
import { applyMarks } from "./demo";

const text = strings.catalogue.apply;

export function demoApplyMarks(projectKey: string): ApplyMarks {
  const marks = applyMarks(projectKey);
  return {
    mark: (agentId) => {
      const mark = marks.mark(agentId);
      if (!mark) return null;
      return mark.kind === "restart"
        ? { text: text.restart(mark.server), restart: true }
        : { text: text.account(mark.account, mark.running), restart: false };
    },
    restarted: marks.restarted,
  };
}
