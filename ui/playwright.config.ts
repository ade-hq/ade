import { fileURLToPath } from "node:url";
import { defineConfig } from "@playwright/test";
import { guardLocalTests } from "../scripts/local-test-guard.mjs";

// ADE-86: Playwright refuses on the owner's workstation, before the config reads anything.
guardLocalTests("playwright");

const root = fileURLToPath(new URL("..", import.meta.url));
const port = 47200;

export default defineConfig({
  testDir: "./e2e",
  shard: { current: 1, total: 2 },
  testMatch: [
    "account-plan.spec.ts",
    "add-role.spec.ts",
    "agent-markdown.spec.ts",
    "agent-requests.spec.ts",
    "approvals.spec.ts",
    "core-build.spec.ts",
    "created-worktree.spec.ts",
    "design-refs.spec.ts",
    "global-roster.spec.ts",
    "handover.spec.ts",
    "import-plan.spec.ts",
    "import-rules.spec.ts",
    "meetings.spec.ts",
    "new-project.spec.ts",
    "palette.spec.ts",
    "profile-recovery.spec.ts",
    "qwen-accounts.spec.ts",
    "role-tab.spec.ts",
    "roles.spec.ts",
    "router-import.spec.ts",
    "start-account.spec.ts",
    "team.spec.ts",
    "team-tasks.spec.ts",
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
