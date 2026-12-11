import { fileURLToPath } from "node:url";
import solid from "@solidjs/vite-plugin";
import { defineConfig } from "vitest/config";
import { guardLocalTests } from "../scripts/local-test-guard.mjs";

export default defineConfig(({ mode }) => {
  // ADE-86: Vitest refuses on the owner's workstation; build and preview load this file too.
  if (mode === "test" || process.env.VITEST) guardLocalTests("vitest");
  return {
    root: fileURLToPath(new URL(".", import.meta.url)),
    base: "./",
    define: {
      ADE_BUILD_RENDERER: JSON.stringify(
        process.env.ADE_RENDERER === "dom" ? "dom" : "",
      ),
    },
    plugins: [solid()],
    test: { include: ["src/**/*.test.ts"] },
    build:
      mode === "phone-app"
        ? {
            lib: {
              entry: fileURLToPath(
                new URL("./src/phone/app.tsx", import.meta.url),
              ),
              formats: ["es"],
              fileName: () => "app.js",
              cssFileName: "app",
            },
          }
        : mode === "phone-loader"
          ? {
              rolldownOptions: {
                input: fileURLToPath(new URL("./phone.html", import.meta.url)),
              },
            }
          : undefined,
  };
});
