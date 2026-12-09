// Which app section is open lives in the address (`?section=<id>`), beside the
// open project, so a reload and the browser's back agree with the screen.
// Projects is the default and has no parameter. A section link changes only
// this parameter, so coming back to Projects finds the same project open.
import { createSignal, onSettled, type Accessor } from "solid-js";
import { readRegistry, type Registry } from "../registry";
import type { strings } from "../strings";
import {
  DatabaseIcon,
  FolderIcon,
  GearIcon,
  InboxIcon,
  LayersIcon,
  SparkIcon,
  UsersIcon,
} from "./icons";

/**
 * The rail's sections, as docs/product.md lists them, then the app's
 * settings, which the rail pins to its bottom.
 */
export const railRegistry = {
  version: 1,
  entries: [
    {
      id: "projects",
      titleKey: "projects",
      order: 0,
      hideable: false,
      icon: FolderIcon,
    },
    {
      id: "waiting",
      titleKey: "waiting",
      order: 1,
      hideable: true,
      icon: InboxIcon,
    },
    {
      id: "limits",
      titleKey: "limits",
      order: 2,
      hideable: true,
      icon: LayersIcon,
    },
    {
      id: "spend",
      titleKey: "spend",
      order: 3,
      hideable: true,
      icon: DatabaseIcon,
    },
    {
      id: "models",
      titleKey: "models",
      order: 4,
      hideable: true,
      icon: SparkIcon,
    },
    {
      id: "teams",
      titleKey: "teams",
      order: 5,
      hideable: true,
      icon: UsersIcon,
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

function sectionUrl(section: Section): URL {
  const url = new URL(location.href);
  if (section === "projects") url.searchParams.delete(sectionParam);
  else url.searchParams.set(sectionParam, section);
  url.hash = "";
  return url;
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
    const value = new URLSearchParams(location.search).get(sectionParam);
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
      if (next === readSection() || !entries.some((entry) => entry.id === next))
        return;
      history.pushState(null, "", sectionUrl(next));
      setSection(next);
    },
  };
}
