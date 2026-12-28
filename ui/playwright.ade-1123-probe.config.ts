import base from "./playwright.config";

export default {
  ...base,
  outputDir: "../artifacts/ade-1123-page",
  testMatch: "**/codex-task-starts.spec.ts",
  // The probe checks the new file in both engines. The product suite keeps its tags.
  projects: base.projects?.map((project) => ({
    ...project,
    grepInvert: undefined,
  })),
};
