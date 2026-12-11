// ADE-86: `vitest` from the repository root finds this file. The guard sits in the config it
// re-exports, which fixes its own root at ui/, so a run from here finds the same tests as one from
// ui/. `vite build` and `vite dev` read vite.config.*, never this file.
export { default } from "./ui/vite.config.ts";
