import { defineConfig } from "@playwright/test";
import config from "../ui/playwright.config";

export default defineConfig({
  ...config,
  testDir: "../ui/e2e",
  outputDir: "../artifacts/browser",
  projects: config.projects?.map((project) => ({ ...project, grepInvert: undefined })),
});
