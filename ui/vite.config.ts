import { fileURLToPath } from "node:url";
import solid from "@solidjs/vite-plugin";
import { defineConfig } from "vitest/config";

export default defineConfig({
  root: fileURLToPath(new URL(".", import.meta.url)),
  base: "./",
  define: {
    ADE_BUILD_RENDERER: JSON.stringify(
      process.env.ADE_RENDERER === "dom" ? "dom" : "",
    ),
  },
  plugins: [solid()],
  test: { include: ["src/**/*.test.ts"] },
});
