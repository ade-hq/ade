import { defineConfig } from "@playwright/test";
import { guardLocalTests } from "./scripts/local-test-guard.mjs";
import config from "./ui/playwright.config";

// ADE-86: `playwright test` from the repository root finds this file. It guards first, then runs
// the browser suite of ui/playwright.config.ts with its folders made relative to the root.
guardLocalTests("playwright");

export default defineConfig({
  ...config,
  testDir: "./ui/e2e",
  outputDir: "./artifacts/browser",
});
