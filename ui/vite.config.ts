import { readFileSync } from "node:fs";
import { fileURLToPath } from "node:url";
import solid from "@solidjs/vite-plugin";
import type { Plugin } from "vite";
import { defineConfig } from "vitest/config";
import { guardLocalTests } from "../scripts/local-test-guard.mjs";

/**
 * ADE-204: puts `theme-boot.js` into each entry page, inline, so the theme is
 * in force before the first paint. The browser's own colour for the page comes
 * from the theme files.
 */
function themeBoot(): Plugin {
  const marker = "<!-- theme-boot -->";
  const read = (path: string) =>
    readFileSync(new URL(path, import.meta.url), "utf8");
  const canvas = (theme: string) => {
    const css = read(`./src/shell/themes/${theme}.css`);
    const found = /--canvas:\s*(#[0-9a-f]{6});/i.exec(css)?.[1];
    if (!found) throw new Error(`${theme}.css has no --canvas`);
    return found;
  };
  return {
    name: "ade-theme-boot",
    transformIndexHtml: {
      order: "pre",
      handler(html) {
        if (!html.includes(marker)) throw new Error(`No ${marker} in the page`);
        const script = read("./theme-boot.js")
          .replace("__CANVAS_DARK__", canvas("dark"))
          .replace("__CANVAS_LIGHT__", canvas("light"));
        return html.replace(marker, () => `<script>\n${script}</script>`);
      },
    },
  };
}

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
    plugins: [solid(), themeBoot()],
    test: { include: ["src/**/*.test.ts"] },
    build:
      mode === "phone-app"
        ? {
            minify: false,
            // app.css lies at the root of its build, beside `fonts`. Vite
            // counts the addresses in it from this folder, so with "assets"
            // they led out of the build, to no file (ADE-701).
            assetsDir: "",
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
