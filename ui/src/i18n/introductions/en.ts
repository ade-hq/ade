// The introductions each kind of role gets from ADE (projects.md 1.1 and 1.2).
// The core uses these texts for saved Russian defaults and former English PM and lead defaults.
import lines from "./en.json" with { type: "json" };

export const introductions = {
  pm: lines.pm.join("\n"),
  lead: lines.lead.join("\n"),
  worker: lines.worker.join("\n"),
  reviewer: lines.reviewer.join("\n"),
  agent: lines.agent.join("\n"),
  agentPlain: lines.agentPlain.join("\n"),
};
