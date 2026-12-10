import { readRegistry, type Registry } from "../registry";
import { strings } from "../strings";
import { railRegistry, renamedSections, type Section } from "./section-list";

type ActionKey = keyof typeof strings.shell.palette.actions;

type CommandEntry =
  | {
      id: ActionKey;
      titleKey: ActionKey;
      order: number;
      hideable: boolean;
      kind: "action";
    }
  | {
      id: `section:${Section}`;
      titleKey: keyof typeof strings.shell.sections;
      order: number;
      hideable: boolean;
      kind: "section";
      section: Section;
    };

export const commandRegistry: Registry<CommandEntry> = {
  version: 1,
  // A saved palette layout names sections by their ids before ADE-73.
  renamed: Object.fromEntries(
    Object.entries(renamedSections).map(([from, to]) => [
      `section:${from}`,
      `section:${to}` as const,
    ]),
  ),
  entries: [
    {
      id: "searchProjects",
      titleKey: "searchProjects",
      order: 0,
      hideable: true,
      kind: "action",
    },
    {
      id: "newProject",
      titleKey: "newProject",
      order: 1,
      hideable: true,
      kind: "action",
    },
    {
      id: "launchClaude",
      titleKey: "launchClaude",
      order: 2,
      hideable: true,
      kind: "action",
    },
    {
      id: "launchCodex",
      titleKey: "launchCodex",
      order: 3,
      hideable: true,
      kind: "action",
    },
    ...railRegistry.entries.map((entry): CommandEntry => ({
      id: `section:${entry.id}`,
      titleKey: entry.titleKey,
      order: entry.order + 4,
      hideable: true,
      kind: "section",
      section: entry.id,
    })),
  ],
};

export interface Command {
  id: CommandEntry["id"];
  title: () => string;
  available: () => boolean;
  run: () => void;
}

export function createCommands(
  sections: ReadonlySet<Section>,
  openSection: (section: Section) => void,
  actions: Record<
    ActionKey,
    Pick<Command, "available" | "run"> & Partial<Pick<Command, "title">>
  >,
): Command[] {
  return readRegistry("commands", commandRegistry).map((entry) => {
    if (entry.kind === "action")
      return {
        id: entry.id,
        ...actions[entry.id],
        title:
          actions[entry.id].title ??
          (() => strings.shell.palette.actions[entry.titleKey]),
      };
    return {
      id: entry.id,
      title: () => strings.shell.sections[entry.titleKey],
      available: () => sections.has(entry.section),
      run: () => openSection(entry.section),
    };
  });
}
