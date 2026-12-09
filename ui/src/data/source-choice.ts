// Which source the window shows, from the `data` query parameter. The browser
// stand shows the demo datasets only. The desktop window, and a browser the
// core's LAN listener served (core-ipc.md 4.7), show the owner's own projects
// from the core by default ("core") and keep every demo dataset a click away,
// so a reload keeps the choice in all of them.
import { demoDatasets, type DemoDataset } from "./demo-fixtures";

export type DataChoice = "core" | DemoDataset;

const param = "data";

/** What the switch offers: a page with a core adds its own projects first. */
export function dataChoices(withCore: boolean): readonly DataChoice[] {
  return withCore ? ["core", ...demoDatasets] : demoDatasets;
}

function fallback(withCore: boolean): DataChoice {
  return withCore ? "core" : "demo";
}

export function readDataChoice(search: string, withCore: boolean): DataChoice {
  const value = new URLSearchParams(search).get(param);
  return (
    demoDatasets.find((dataset) => dataset === value) ?? fallback(withCore)
  );
}

/** The current address with another choice and no open project. */
export function dataChoiceUrl(
  choice: DataChoice,
  href: string,
  withCore: boolean,
): string {
  const url = new URL(href);
  url.search = "";
  if (choice !== fallback(withCore)) url.searchParams.set(param, choice);
  return url.toString();
}
