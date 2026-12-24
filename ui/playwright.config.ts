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
    "opencode-accounts.spec.ts",
    "answer-language.spec.ts",
    "role-permission.spec.ts",
    "new-roles-permission.spec.ts",
    "router-import.spec.ts",
    "import-rules.spec.ts",
    "qwen-accounts.spec.ts",
    "install-client.spec.ts",
    "account-hooks.spec.ts",
    "start-account.spec.ts",
    "role-tab.spec.ts",
    "handover.spec.ts",
    "client-prompts.spec.ts",
    "waiting.spec.ts",
    "agent-waits.spec.ts",
    "roles.spec.ts",
    "add-role.spec.ts",
    "global-roster.spec.ts",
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
