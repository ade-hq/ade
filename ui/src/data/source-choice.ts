// Which source the window shows, from the `data` query parameter. The browser
// shows the demo datasets only. The desktop window shows the owner's own
// projects from the core by default ("core") and keeps every demo dataset a
// click away, so a reload keeps the choice in both.
import { demoDatasets, type DemoDataset } from "./demo-fixtures";

export type DataChoice = "core" | DemoDataset;

const param = "data";

/** What the switch offers: the desktop window adds its own projects first. */
export function dataChoices(desktop: boolean): readonly DataChoice[] {
  return desktop ? ["core", ...demoDatasets] : demoDatasets;
}

function fallback(desktop: boolean): DataChoice {
  return desktop ? "core" : "demo";
}

export function readDataChoice(search: string, desktop: boolean): DataChoice {
  const value = new URLSearchParams(search).get(param);
  return demoDatasets.find((dataset) => dataset === value) ?? fallback(desktop);
}

/** The current address with another choice and no open project. */
export function dataChoiceUrl(
  choice: DataChoice,
  href: string,
  desktop: boolean,
): string {
  const url = new URL(href);
  url.search = "";
  if (choice !== fallback(desktop)) url.searchParams.set(param, choice);
  return url.toString();
}
