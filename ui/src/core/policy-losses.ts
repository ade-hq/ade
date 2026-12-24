// What a person loses when adehq's rules take the place of their file.
import defaultPolicy from "../../../crates/ade-core/src/pick/default-policy.json";
import storedTables from "../../../crates/ade-core/src/pick/version-1-tables.json";
import { isPolicyObject, sameValue, type Policy } from "./PickRuleForm";

/** The values of a field that the file leaves out (docs/contracts/pick.md, Policy file). */
const defaults = {
  owner: {
    allow_fable: false,
    effort_ceiling: "xhigh",
    fable_effort_ceiling: "high",
    effort_by_client: {},
  },
  claude_reserve: {
    enabled: true,
    stay_kinds: ["design"],
    min_sample_hours: 12,
    weekly_floor_pct: 50,
  },
  fallback_kind: "critical",
};

export type PolicyLosses = {
  pausedProjects: string[];
  models: string[];
  limits: boolean;
  accounts: string[];
  reserve: boolean;
  fallback: boolean;
  kinds: string[];
  /** With rules other than the pause. */
  projects: string[];
};

const fields = (value: unknown): Policy => (isPolicyObject(value) ? value : {});

function holds(value: unknown) {
  if (Array.isArray(value)) return value.length > 0;
  if (isPolicyObject(value)) return Object.keys(value).length > 0;
  return value !== null && value !== undefined;
}

export function policyLosses(policy: Policy): PolicyLosses {
  const differs = (own: unknown, usual: Policy) =>
    Object.entries(fields(own)).some(
      ([key, value]) => !sameValue(value, usual[key]),
    );
  const projects = Object.entries(fields(policy.projects)).map(
    ([id, rule]) => [id, fields(rule)] as const,
  );
  const pauses: unknown[] = Array.isArray(policy.paused_models)
    ? policy.paused_models
    : [];
  const released: Policy = defaultPolicy.kinds;
  // A whole file of an earlier version has every table, also those nobody changed.
  const stored: Policy = policy.version === 2 ? {} : storedTables;
  return {
    pausedProjects: projects
      .filter(([, rule]) => rule.paused === true)
      .map(([id]) => id),
    models: pauses.flatMap((pause) => {
      const { model } = fields(pause);
      return typeof model === "string" ? [model] : [];
    }),
    limits: differs(policy.owner, defaults.owner),
    accounts: Object.keys(fields(policy.account_rules)),
    reserve: differs(policy.claude_reserve, defaults.claude_reserve),
    fallback:
      policy.fallback_kind !== undefined &&
      policy.fallback_kind !== defaults.fallback_kind,
    kinds: Object.entries(fields(policy.kinds))
      .filter(
        ([kind, rows]) =>
          !sameValue(rows, released[kind]) && !sameValue(rows, stored[kind]),
      )
      .map(([kind]) => kind),
    projects: projects
      .filter(([, rule]) =>
        Object.entries(rule).some(
          ([key, value]) => key !== "paused" && holds(value),
        ),
      )
      .map(([id]) => id),
  };
}
