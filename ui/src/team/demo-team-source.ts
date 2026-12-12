// The demo implementation of TeamSource. A team belongs to a project of a demo
// dataset. The first call copies it and later calls return that copy, so the
// concept's controls change the copy on screen and it lasts while the app runs.
import {
  demoData,
  demoDatasets,
  type DemoDataset,
} from "../data/demo-fixtures";
import { demoStandingCosts } from "../data/demo-role-costs";
import { readDemoDataset } from "../data/demo-source";
import { demoTeams } from "../data/demo-team-fixtures";
import type {
  Account,
  MergePolicy,
  RoleOptions,
  Team,
  TeamSource,
} from "./team-source";

/**
 * The owner's accounts in a dataset: every account its teams run on, once.
 * A dataset without teams (no projects yet) still has the owner's accounts:
 * those of the main demo.
 */
function ownerOptions(dataset: DemoDataset): RoleOptions {
  const teams = Object.values(demoTeams[dataset] ?? {});
  const from = teams.length > 0 ? teams : Object.values(demoTeams.demo ?? {});
  const accounts = new Map<string, Account>();
  for (const team of from)
    for (const account of team.accounts)
      if (!accounts.has(account.name)) accounts.set(account.name, account);
  const first = from[0];
  return structuredClone({
    accounts: [...accounts.values()],
    models: first?.models ?? {
      claude: [],
      codex: [],
      antigravity: [],
      qwen: [],
    },
    costs: [...demoStandingCosts],
  });
}

export function createDemoTeamSource(): TeamSource {
  let byProject: Map<string, Team> | null = null;
  const teams = () => {
    if (byProject) return byProject;
    byProject = new Map();
    for (const dataset of demoDatasets) {
      const teamsByKey = demoTeams[dataset] ?? {};
      for (const project of demoData(dataset).projects) {
        const team = teamsByKey[project.key];
        if (team) byProject.set(project.id, team);
      }
    }
    return byProject;
  };
  // One copy per project: the page asks again whenever it mounts, and the
  // same copy keeps the same session (`project-team.ts`).
  const copies = new Map<string, Team>();
  // The demo's merge policy per project, as the core's defaults would be.
  const policies = new Map<string, MergePolicy>();
  const policyOf = (projectId: string): MergePolicy =>
    policies.get(projectId) ?? {
      independence: "vendor",
      maxRounds: 2,
      ci: { mode: "required", checks: ["gate"] },
      target: "main",
    };
  return {
    getPolicy: (projectId) =>
      Promise.resolve(structuredClone(policyOf(projectId))),
    setPolicy: (projectId, policy) => {
      policies.set(projectId, structuredClone(policy));
      return Promise.resolve(structuredClone(policy));
    },
    getTeam: (projectId) => {
      let copy = copies.get(projectId);
      if (!copy) {
        const team = teams().get(projectId);
        if (!team) return Promise.resolve(null);
        copy = structuredClone({ ...team, costs: [...demoStandingCosts] });
        copies.set(projectId, copy);
      }
      return Promise.resolve(copy);
    },
    getRoleOptions: () =>
      Promise.resolve(ownerOptions(readDemoDataset(location.search))),
  };
}
