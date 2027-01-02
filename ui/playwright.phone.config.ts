import { readFileSync } from "node:fs";
import { defineConfig } from "@playwright/test";
import { guardLocalTests } from "../scripts/local-test-guard.mjs";

// ADE-86: Playwright refuses on the owner's workstation, before the config reads anything.
guardLocalTests("playwright");

const config = JSON.parse(readFileSync(".tmp/phone-e2e.json", "utf8")) as {
  origin: string;
  realCore?: boolean;
  /** ADE-57: the accounts screen; ADE-65: single-agent mode; ADE-72: size owner. Each against its own real core. */
  suite?:
    | "accounts"
    | "single-agent"
    | "size-owner"
    | "owner-pages"
    | "return"
    | "windows"
    | "attachments";
};
const suite = config.suite ?? (config.realCore ? "real-core" : "connection");
const carrier = suite === "attachments";

export default defineConfig({
  testDir: "./e2e-phone",
  testMatch: `${suite}.spec.ts`,
  ...(carrier
    ? {
        grep: /ADE-1263 phone LAN open$/,
        repeatEach: 40,
        retries: 0,
        reporter: "./e2e-phone/phone-open-reporter.ts",
      }
    : {}),
  outputDir:
    suite === "connection"
      ? "../artifacts/phone/browser"
      : `../artifacts/phone/${carrier ? "ade-1263" : suite}`,
  forbidOnly: true,
  workers: 1,
  timeout: 45_000,
  use: {
    baseURL: config.origin,
    locale: "en-US",
    colorScheme: "dark",
    trace: carrier ? "off" : "retain-on-failure",
  },
  projects: [
    { name: "chromium", use: { browserName: "chromium" } },
    { name: "webkit", use: { browserName: "webkit" } },
  ],
});
