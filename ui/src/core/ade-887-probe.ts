/** The unmerged ADE-887 branch compiles all rule removals into one browser build. */
export const removes = (rule: string) =>
  sessionStorage.getItem("ade.887.removal") === rule;
