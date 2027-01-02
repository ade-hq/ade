// One palette row (ADE-281): mark, label with the query's part bold, the
// target beside it, and the state or the reason under it. The option's name
// is its label alone; the target, detail and reason describe it. It is a
// button, as the palette's options were before, so a script that presses a
// button by its name still finds it.
import { For, Show, createMemo, createUniqueId } from "solid-js";
import type { JSX } from "@solidjs/web";
import { shortcutLabel } from "../../actions/keys";
import type { ActionId, Platform } from "../../actions/types";
import { ClientMark } from "../../clients/ClientMark";
import { strings } from "../../strings";
import {
  AgentsIcon,
  ChatIcon,
  KeyIcon,
  PlayIcon,
  RestartIcon,
  SparkIcon,
  StopIcon,
  SwapIcon,
  TasksIcon,
} from "../../team/icons";
import {
  BellIcon,
  ChevronRight,
  FolderIcon,
  GearIcon,
  GridIcon,
  InboxIcon,
  InfoIcon,
  MemoryIcon,
  MoreIcon,
  OpenIcon,
  PlayIcon as RunIcon,
  PlusIcon,
  StopIcon as RunStopIcon,
  TerminalIcon,
  UsersIcon,
} from "../icons";
import { projectTabRegistry } from "../../team/ProjectTabs";
import { pointerMoved } from "../pointer-moved";
import { railRegistry } from "../section-list";
import type { Row } from "./results";

const icons: Record<ActionId, () => JSX.Element> = {
  "nav.section": GridIcon,
  "nav.settingsPage": GearIcon,
  "nav.setting": GearIcon,
  "project.open": FolderIcon,
  "project.tab": GridIcon,
  "project.new": PlusIcon,
  "project.addExisting": FolderIcon,
  "project.sandbox": PlusIcon,
  "project.remove": FolderIcon,
  "project.run": RunIcon,
  "project.openInEditor": OpenIcon,
  "terminal.new": PlusIcon,
  "terminal.launchClient": TerminalIcon,
  "terminal.respawn": PlayIcon,
  "terminal.close": StopIcon,
  "role.open": AgentsIcon,
  "role.terminal": TerminalIcon,
  "role.dialogue": ChatIcon,
  "role.modeTerminal": TerminalIcon,
  "role.modeDialogue": ChatIcon,
  "role.start": PlayIcon,
  "role.stop": StopIcon,
  "role.resume": PlayIcon,
  "role.restart": RestartIcon,
  "role.changeModel": SparkIcon,
  "role.changeAccount": KeyIcon,
  "role.replace": SwapIcon,
  "role.changeSet": UsersIcon,
  "role.compaction": MemoryIcon,
  "role.recovery": GearIcon,
  "role.remove": StopIcon,
  "task.open": TasksIcon,
  "mail.open": InboxIcon,
  "account.add": KeyIcon,
  "notices.open": BellIcon,
  "palette.clearRecent": RestartIcon,
};

const runStopIcon = () => <RunStopIcon />;

/**
 * A tab's or a section's own icon, as its tab bar and the rail draw it
 * (ADE-281), and the stop of a run that «Запустить» would end.
 */
function placeIcon(row: Row): (() => JSX.Element) | undefined {
  const target = row.target;
  if (row.id === "project.tab" && target?.kind === "tab")
    return projectTabRegistry.entries.find((tab) => tab.id === target.tab)
      ?.icon;
  if (row.id === "nav.section" && target?.kind === "section")
    return railRegistry.entries.find((entry) => entry.id === target.section)
      ?.icon;
  // While its run goes, «Запустить» stops it.
  if (
    row.id === "project.run" &&
    row.state.kind === "ready" &&
    row.state.detail === strings.actions.details.runLive
  )
    return runStopIcon;
  return undefined;
}

/** The label with the parts the query matched in bold. */
function Marked(props: { row: Row }) {
  const parts = createMemo(
    () => {
      const { label, marks } = props.row;
      const out: { text: string; strong: boolean }[] = [];
      let at = 0;
      for (const [start, end] of marks) {
        if (start < at) continue;
        if (start > at)
          out.push({ text: label.slice(at, start), strong: false });
        out.push({ text: label.slice(start, end), strong: true });
        at = end;
      }
      if (at < label.length) out.push({ text: label.slice(at), strong: false });
      return out;
    },
    {
      // A press can land on a highlighted part inside the option.
      equals: (previous, next) =>
        previous.length === next.length &&
        previous.every(
          (part, at) =>
            part.text === next[at]?.text && part.strong === next[at]?.strong,
        ),
    },
  );
  return (
    <For each={parts()}>
      {(part) => (part.strong ? <strong>{part.text}</strong> : part.text)}
    </For>
  );
}

export function PaletteRow(props: {
  row: Row;
  id: string;
  selected: boolean;
  platform: Platform;
  /** Shortcut hints: none on the phone. */
  hints: boolean;
  onChoose: () => void;
  onHover: () => void;
  onActions: () => void;
}) {
  const chipId = createUniqueId();
  const lineId = createUniqueId();
  const disabled = () => props.row.state.kind !== "ready";
  const quiet = () => {
    const state = props.row.state;
    return state.kind === "unavailable" && state.quiet === true;
  };
  const line = () => {
    const state = props.row.state;
    return state.kind === "ready" ? (state.detail ?? "") : state.reason;
  };
  const icon = () => {
    const row = props.row;
    if (row.kind === "more" || row.kind === "all") return MoreIcon;
    if (row.kind === "note") return InfoIcon;
    return placeIcon(row) ?? (row.id ? icons[row.id] : undefined) ?? GridIcon;
  };
  const described = () =>
    [props.row.chip ? chipId : "", line() ? lineId : ""]
      .filter(Boolean)
      .join(" ") || undefined;
  return (
    <div role="none" class="palette-row">
      <button
        type="button"
        role="option"
        id={props.id}
        class="command-option"
        tabindex="-1"
        data-kind={props.row.kind}
        aria-selected={props.selected ? "true" : "false"}
        aria-disabled={disabled() ? "true" : undefined}
        aria-label={props.row.label}
        aria-describedby={described()}
        onClick={() => props.onChoose()}
        onPointerMove={() => {
          if (pointerMoved() && !props.selected) props.onHover();
        }}
      >
        <span class="palette-mark" aria-hidden="true">
          <Show
            when={props.row.client}
            fallback={
              <Show when={icon()} keyed>
                {(draw) => draw()}
              </Show>
            }
          >
            {(client) => <ClientMark client={client()} />}
          </Show>
        </span>
        <span class="palette-text">
          <span class="palette-line">
            <span class="palette-label">
              <Marked row={props.row} />
            </span>
            <Show when={props.row.chip}>
              <span class="palette-chip" id={chipId}>
                {props.row.chip}
              </span>
            </Show>
          </span>
          <Show when={line()}>
            <span
              class={disabled() ? "palette-reason" : "palette-detail"}
              data-quiet={quiet() ? "" : undefined}
              id={lineId}
            >
              {line()}
            </span>
          </Show>
        </span>
        <span class="palette-end" aria-hidden="true">
          <Show when={props.hints && props.row.shortcut}>
            {(shortcut) => (
              // Drawn from the attribute, so the option's text stays its label.
              <kbd data-keys={shortcutLabel(shortcut(), props.platform)} />
            )}
          </Show>
          <Show when={props.row.noun}>
            <ChevronRight />
          </Show>
        </span>
      </button>
      <Show when={props.row.noun && props.row.kind === "action"}>
        <button
          type="button"
          class="icon-button palette-more"
          tabindex="-1"
          aria-label={strings.actions.actionsFor(props.row.label)}
          onClick={() => props.onActions()}
        >
          <MoreIcon />
        </button>
      </Show>
    </div>
  );
}
