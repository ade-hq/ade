import { defineConfig } from "@playwright/test";

// The second browser of the desktop e2e's LAN run (scripts/desktop-e2e.sh).
// It has no web server of its own: it opens the address the desktop window
// shows, at phone size.
export default defineConfig({
  testDir: ".",
  outputDir: "../../artifacts/desktop-e2e/lan-browser",
  forbidOnly: true,
  workers: 1,
  timeout: 250_000,
  use: {
    browserName: "chromium",
    colorScheme: "dark",
    locale: "ru-RU",
    viewport: { width: 390, height: 844 },
  },
});
