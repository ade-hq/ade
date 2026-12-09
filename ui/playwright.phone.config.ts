import { readFileSync } from "node:fs";
import { defineConfig } from "@playwright/test";

const config = JSON.parse(readFileSync(".tmp/phone-e2e.json", "utf8")) as {
  origin: string;
};

export default defineConfig({
  testDir: "./e2e-phone",
  outputDir: "../artifacts/phone/browser",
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
