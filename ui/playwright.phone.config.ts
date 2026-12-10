import { readFileSync } from "node:fs";
import { defineConfig } from "@playwright/test";

const config = JSON.parse(readFileSync(".tmp/phone-e2e.json", "utf8")) as {
  origin: string;
  realCore?: boolean;
  /** ADE-57: the accounts screen; ADE-65: single-agent mode; ADE-72: size owner. Each against its own real core. */
  suite?: "accounts" | "single-agent" | "size-owner";
};
const suite = config.suite ?? (config.realCore ? "real-core" : "connection");

export default defineConfig({
  testDir: "./e2e-phone",
  testMatch: `${suite}.spec.ts`,
  outputDir:
    suite === "connection"
      ? "../artifacts/phone/browser"
      : `../artifacts/phone/${suite}`,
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
