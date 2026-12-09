import { readFileSync } from "node:fs";
import { defineConfig } from "@playwright/test";

const config = JSON.parse(readFileSync(".tmp/phone-e2e.json", "utf8")) as {
  origin: string;
  realCore?: boolean;
};

export default defineConfig({
  testDir: "./e2e-phone",
  testMatch: config.realCore ? "real-core.spec.ts" : "connection.spec.ts",
  outputDir: config.realCore
    ? "../artifacts/phone/real-core"
    : "../artifacts/phone/browser",
  forbidOnly: true,
  workers: 1,
  timeout: 45_000,
  use: {
    baseURL: config.origin,
    locale: "en-US",
    colorScheme: "dark",
  },
  projects: [
    { name: "chromium", use: { browserName: "chromium" } },
    { name: "webkit", use: { browserName: "webkit" } },
  ],
});
