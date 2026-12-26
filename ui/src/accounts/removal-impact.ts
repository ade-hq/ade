import { createEffect, createSignal, onCleanup } from "solid-js";
import type { AccountActions, CoreActions } from "../data/projects-source";
import { createPacer } from "../usage/refresh";
import { projectPlanHasNoAccounts } from "./empty-project-plan";

type Impact = {
  phase: "idle" | "waiting" | "checking" | "done";
  projects: readonly string[];
  incomplete: boolean;
};

const idle: Impact = { phase: "idle", projects: [], incomplete: false };

export function createRemovalImpact(
  core: CoreActions,
  actions: AccountActions,
  open: () => boolean,
  accountId: () => string,
) {
  const [impact, setImpact] = createSignal<Impact>(idle);
  let wanted: (() => Promise<void>) | undefined;
  const pacer = createPacer(0, async () => {
    await wanted?.();
  });
  onCleanup(() => pacer.stop());

  createEffect(open, (show) => {
    if (!show) {
      setImpact(idle);
      return;
    }
    const projects = core.cachedProjects();
    const before = actions.list();
    const after = before.filter(({ id }) => id !== accountId());
    const names: string[] = [];
    let active = true;
    let incomplete = projects == null;
    setImpact({ ...idle, phase: "waiting" });
    const checking = setTimeout(() => {
      setImpact({ ...idle, phase: "checking" });
    }, 500);
    const finish = () => {
      active = false;
      clearTimeout(checking);
      clearTimeout(timeout);
      setImpact({ phase: "done", projects: names, incomplete });
    };
    const timeout = setTimeout(() => {
      incomplete = true;
      finish();
    }, 5_000);
    wanted = async () => {
      for (const project of projects ?? []) {
        if (!active) return;
        if (project.sandbox) continue;
        if (!actions.planAvailable()) {
          if (!after.length) names.push(project.name);
          continue;
        }
        try {
          const saved = await actions.getPlan(project.id);
          if (!active) return;
          if (
            saved.mode === "legacy"
              ? !after.length
              : !projectPlanHasNoAccounts(saved, before) &&
                projectPlanHasNoAccounts(saved, after)
          )
            names.push(project.name);
        } catch {
          if (!active) return;
          incomplete = true;
        }
      }
      if (active) finish();
    };
    pacer.poke();
    return () => {
      active = false;
      wanted = undefined;
      clearTimeout(checking);
      clearTimeout(timeout);
    };
  });

  return impact;
}
