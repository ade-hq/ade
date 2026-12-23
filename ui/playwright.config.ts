import { fileURLToPath } from "node:url";
import { defineConfig } from "@playwright/test";
import { guardLocalTests } from "../scripts/local-test-guard.mjs";

// ADE-86: Playwright refuses on the owner's workstation, before the config reads anything.
guardLocalTests("playwright");

const root = fileURLToPath(new URL("..", import.meta.url));
const port = 47200;

export default defineConfig({
  testDir: "./e2e",
  testMatch: [
    "account-holds.spec.ts",
    "account-plan.spec.ts",
    "account-skills.spec.ts",
    "client-icons.spec.ts",
    "import-plan.spec.ts",
    "install-client.spec.ts",
    "limit-reset.spec.ts",
    "opencode-accounts.spec.ts",
    "pick-policy.spec.ts",
    "profile-recovery.spec.ts",
    "qwen-accounts.spec.ts",
    "research-account-plan.spec.ts",
    "router-import.spec.ts",
    "s11-settings.spec.ts",
    "setup-checks.spec.ts",
    "store-diagnostics.spec.ts",
    "terminal.spec.ts",
  ],
  reporter:
    process.env.ADE_BROWSER_TIMINGS === "1"
      ? [
          [
            fileURLToPath(new URL("./browser-reporter.ts", import.meta.url)),
            { root },
          ],
        ]
      : undefined,
  outputDir: "../artifacts/browser",
  forbidOnly: true,
  workers: 1,
  use: {
    baseURL: `http://127.0.0.1:${port}`,
    colorScheme: "dark",
    locale: "ru-RU",
  },
  projects: [
    { name: "chromium", use: { browserName: "chromium" } },
    { name: "webkit", use: { browserName: "webkit" } },
  ],
  webServer: {
    command: `node node_modules/vite/bin/vite.js preview --config ui/vite.config.ts --host 127.0.0.1 --port ${port} --strictPort`,
    cwd: root,
    url: `http://127.0.0.1:${port}`,
    timeout: 15_000,
  },
});
