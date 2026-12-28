// Which app section is open lives in the address (`?section=<id>`), beside the
// open project, so a reload and the browser's back agree with the screen.
// Projects is the default and has no parameter. A section link changes only
// this parameter, so coming back to Projects finds the same project open.
import { createSignal, onSettled, type Accessor } from "solid-js";
import { readRegistry, type Registry } from "../registry";
import type { strings } from "../strings";
import {
  dropUsageParams,
  moveLegacySpend,
  readUsagePlace,
  setUsageLanding,
} from "../usage/address";
import { keepRow } from "./list-place";
import {
  ChartIcon,
  ChipIcon,
  CubeIcon,
  FolderIcon,
  GearIcon,
  LayersIcon,
  ServerIcon,
} from "./icons";

/**
 * Ids of the rail before ADE-73, by the section that replaced each. Old links
 * and saved rail layouts both go through this.
 */
export const renamedSections = {
  waiting: "overview",
  teams: "agents",
  spend: "resources",
  models: "resources",
} as const;

/**
 * The rail's sections, as the chosen layout draws them (ADE-73, the v3
 * references): Projects, Agents, Overview, Limits, Resources, Local Models,
 * then Settings.
 */
export const railRegistry = {
  version: 1,
  renamed: renamedSections,
  entries: [
    {
      id: "projects",
      titleKey: "projects",
      order: 0,
      hideable: false,
      icon: FolderIcon,
    },
    {
      id: "agents",
      titleKey: "agents",
      order: 1,
      hideable: true,
      icon: CubeIcon,
    },
    {
      id: "overview",
      titleKey: "overview",
      order: 2,
      hideable: true,
      icon: ChartIcon,
    },
    {
      id: "limits",
      titleKey: "limits",
      order: 3,
      hideable: true,
      icon: LayersIcon,
    },
    {
      id: "resources",
      titleKey: "resources",
      order: 4,
      hideable: true,
      icon: ServerIcon,
    },
    {
      id: "local-models",
      titleKey: "localModels",
      order: 5,
      hideable: true,
      icon: ChipIcon,
    },
    {
      id: "settings",
      titleKey: "settings",
      order: 6,
      hideable: false,
      icon: GearIcon,
    },
  ],
} as const satisfies Registry<{
  id: string;
  titleKey: keyof typeof strings.shell.sections;
  order: number;
  hideable: boolean;
  icon: typeof FolderIcon;
}>;
export type RailEntry = (typeof railRegistry.entries)[number];
export type Section = RailEntry["id"];

const sectionParam = "section";

const renamed: Readonly<Record<string, Section>> = renamedSections;

export function sectionUrl(section: Section): URL {
  const url = new URL(location.href);
  if (section === "projects") url.searchParams.delete(sectionParam);
  else url.searchParams.set(sectionParam, section);
  // Настройки keeps its open section (`?settings=`) only while it is shown.
  if (section !== "settings") url.searchParams.delete("settings");
  url.searchParams.delete("account_key");
  // A rail link opens «Лимиты» and «Ресурсы» for all projects.
  setUsageLanding(url, section);
  url.hash = "";
  return url;
}

/** A link into one part of «Настройки» (`?section=settings&settings=…`). */
export function settingsHref(part: string): string {
  const url = sectionUrl("settings");
  url.searchParams.set("settings", part);
  return url.pathname + url.search;
}

/**
 * Follows such a link in place: the address changes and the views that read
 * it (the section, the part of «Настройки») read it again. A new tab or
 * window is left to the browser.
 */
export function followInApp(event: MouseEvent, href: string) {
  if (
    event.defaultPrevented ||
    event.button !== 0 ||
    event.metaKey ||
    event.ctrlKey ||
    event.shiftKey ||
    event.altKey
  )
    return;
  event.preventDefault();
  if (event.currentTarget instanceof Element) keepRow(event.currentTarget);
  openInApp(href);
}

export function openInApp(href: string) {
  history.pushState(null, "", href);
  window.dispatchEvent(new PopStateEvent("popstate"));
}

export interface Sections {
  entries: readonly RailEntry[];
  section: Accessor<Section>;
  /** Link target for a section, so it can be opened in a new tab. */
  href(section: Section): string;
  open(section: Section): void;
}

export function createSections(): Sections {
  const entries = readRegistry("rail", railRegistry);
  const readSection = (): Section => {
    const params = new URLSearchParams(location.search);
    const raw = params.get(sectionParam) ?? "";
    let value = renamed[raw] ?? raw;
    if (value === "resources" && params.get("view") === "local-models") {
      value = "local-models";
      const url = new URL(location.href);
      url.searchParams.set(sectionParam, value);
      dropUsageParams(url);
      history.replaceState(history.state, "", url);
    }
    if (value === "resources") {
      const url = new URL(location.href);
      if (moveLegacySpend(url)) {
        value = "limits";
        history.replaceState(history.state, "", url);
      }
    }
    return entries.find((entry) => entry.id === value)?.id ?? "projects";
  };
  const [section, setSection] = createSignal<Section>(readSection());

  onSettled(() => {
    const sync = () => setSection(readSection());
    window.addEventListener("popstate", sync);
    return () => window.removeEventListener("popstate", sync);
  });

  return {
    entries,
    section,
    href(next) {
      const url = sectionUrl(next);
      return url.pathname + url.search;
    },
    open(next) {
      if (!entries.some((entry) => entry.id === next)) return;
      if (next === readSection()) {
        const search = location.search;
        const by = next === "limits" ? readUsagePlace(search).by : null;
        // The Limits rail returns from a project or a breakdown to all limits.
        if (
          new URLSearchParams(search).has("scope") ||
          (by !== null && by !== "matrix")
        ) {
          history.pushState(null, "", sectionUrl(next));
          window.dispatchEvent(new PopStateEvent("popstate"));
        }
        return;
      }
      history.pushState(null, "", sectionUrl(next));
      setSection(next);
    },
  };
}
