// The demo implementation of ProjectsSource. The dataset comes from the
// `data` query parameter, so a reload keeps the one the switch chose.
import type {
  OverviewSource,
  ProjectOverview,
} from "../overview/overview-source";
import { createDemoControl } from "./demo-control";
import {
  demoData,
  demoDatasets,
  demoOverviews,
  type DemoDataset,
} from "./demo-fixtures";
import type { ProjectsSource } from "./projects-source";

export { demoDatasets, type DemoDataset };

const datasetParam = "data";

function isDemoDataset(value: string | null): value is DemoDataset {
  return demoDatasets.some((dataset) => dataset === value);
}

export function readDemoDataset(search: string): DemoDataset {
  const value = new URLSearchParams(search).get(datasetParam);
  return isDemoDataset(value) ? value : "demo";
}

/** The current address with another dataset and no open project. */
export function demoDatasetUrl(dataset: DemoDataset, href: string): string {
  const url = new URL(href);
  url.search = "";
  if (dataset !== "demo") url.searchParams.set(datasetParam, dataset);
  return url.toString();
}

export function createDemoSource(dataset: DemoDataset): ProjectsSource {
  const data = demoData(dataset);
  return {
    control: createDemoControl(dataset),
    listProjects: () => Promise.resolve(data.projects),
    listWorktrees: (projectId) => {
      const worktrees = data.worktrees.get(projectId);
      return worktrees
        ? Promise.resolve(worktrees)
        : Promise.reject(new Error(`Unknown project ${projectId}`));
    },
  };
}

/**
 * The demo overview of every dataset's projects, keyed by project id, so it
 * needs no dataset of its own. Built on first use; an unknown project fails
 * the same way `listWorktrees` does.
 */
export function createDemoOverviewSource(): OverviewSource {
  let byProject: ReadonlyMap<string, ProjectOverview> | null = null;
  return {
    getOverview: (projectId) => {
      byProject ??= demoOverviews();
      const overview = byProject.get(projectId);
      return overview
        ? Promise.resolve(
            projectId === "demo-lotos" &&
              new URLSearchParams(location.search).has("ade973_no_deploy")
              ? { ...overview, deploy: null }
              : overview,
          )
        : Promise.reject(new Error(`Unknown project ${projectId}`));
    },
  };
}
