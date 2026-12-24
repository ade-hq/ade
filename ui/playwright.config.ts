import { fileURLToPath } from "node:url";
import { defineConfig } from "@playwright/test";
import { guardLocalTests } from "../scripts/local-test-guard.mjs";

// ADE-86: Playwright refuses on the owner's workstation, before the config reads anything.
guardLocalTests("playwright");

const root = fileURLToPath(new URL("..", import.meta.url));
// Below 32768: Linux gives the ports from there on to outgoing connections, and one of those can
// hold the preview's. The core's LAN tests take theirs from 20000 on.
const port = 14720;

export default defineConfig({
  testDir: "./e2e",
  // A probe: the new case alone.
  testMatch: "role-tab.spec.ts",
  grep: /a refused read of the accounts/,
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
  // A case with the tag of one engine is not in the other's list.
  projects: [
    {
      name: "chromium",
      grepInvert: /@webkit\b/,
      use: { browserName: "chromium" },
    },
    {
      name: "webkit",
      grepInvert: /@chromium\b/,
      use: { browserName: "webkit" },
    },
  ],
  webServer: {
    command: `node node_modules/vite/bin/vite.js preview --config ui/vite.config.ts --host 127.0.0.1 --port ${port} --strictPort`,
    cwd: root,
    url: `http://127.0.0.1:${port}`,
    timeout: 15_000,
  },
});
