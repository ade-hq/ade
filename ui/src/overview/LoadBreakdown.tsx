import { For, Show } from "solid-js";
import type { JSX } from "@solidjs/web";
import type {
  Events_load_attribution,
  Events_process_load,
  Events_project_load,
  Events_terminal_load,
} from "../ipc/wire.generated";
import { ClientMark } from "../clients/ClientMark";
import { useAway } from "../core/parts";
import type { ClientIconId } from "../clients/marks";
import { strings } from "../strings";
import { agents } from "../terminal/agents";
import { ListPreview, NoData } from "./parts";

const text = strings.overview.load;

/**
 * For a share of the processor that is not known: the first reading has none yet.
 * Without a connection there is no second one, and nothing is measured (ADE-748).
 */
export const noCpu = (away: boolean) =>
  away ? strings.overview.noData : text.pendingCpu;

function byLoad(
  a: { load: Events_process_load },
  b: { load: Events_process_load },
) {
  return (
    (b.load.cpu_hundredths ?? 0) - (a.load.cpu_hundredths ?? 0) ||
    b.load.rss_bytes - a.load.rss_bytes
  );
}

function LoadRow(props: {
  label: string;
  load: Events_process_load;
  class?: string;
  /** The agent client a terminal row runs, marked before its name. */
  client?: ClientIconId;
}) {
  const away = useAway();
  const cpu = () => props.load.cpu_hundredths;
  const cpuText = () => {
    const value = cpu();
    return value === null ? noCpu(away()) : text.processCpu(value);
  };
  return (
    <tr class={props.class}>
      <th scope="row" title={props.label}>
        <span class="client-inline">
          <Show when={props.client}>
            {(client) => <ClientMark client={client()} />}
          </Show>
          {props.label}
        </span>
      </th>
      <td class="ov-load-cpu" data-cpu={cpu() ?? undefined}>
        {cpuText()}
      </td>
      <td class="ov-load-rss" data-rss={props.load.rss_bytes}>
        {text.processRam(props.load.rss_bytes)}
      </td>
    </tr>
  );
}

function LoadTable(props: {
  id?: string;
  label: string;
  children: JSX.Element;
}) {
  return (
    <table id={props.id} class="ov-load-table" aria-label={props.label}>
      <thead>
        <tr>
          <td />
          <th scope="col">{text.cpu}</th>
          <th scope="col">{text.ram}</th>
        </tr>
      </thead>
      <tbody>{props.children}</tbody>
    </table>
  );
}

function terminalLabel(terminal: Events_terminal_load) {
  const agent =
    terminal.agent === "claude"
      ? "Claude Code"
      : terminal.agent === "codex"
        ? "Codex"
        : null;
  const name = terminal.title || agent || text.terminal;
  const label = agent && agent !== name ? `${name} · ${agent}` : name;
  return strings.terminal.option(label, terminal.position);
}

export function ProjectBreakdown(props: { project: Events_project_load }) {
  const terminals = () => [...props.project.terminals].sort(byLoad);
  return (
    <>
      <ListPreview count={props.project.terminals.length} initial={2}>
        {(limit, id) => (
          <LoadTable id={id} label={text.title}>
            <LoadRow
              class="ov-load-project"
              label={props.project.name}
              load={props.project.load}
            />
            <For each={terminals().slice(0, limit())}>
              {(terminal) => (
                <LoadRow
                  class="ov-load-terminal"
                  label={terminalLabel(terminal)}
                  load={terminal.load}
                  client={
                    terminal.agent ? agents[terminal.agent].client : undefined
                  }
                />
              )}
            </For>
          </LoadTable>
        )}
      </ListPreview>
      <Show when={!props.project.terminals.length}>
        <p class="ov-empty muted">{text.noTerminals}</p>
      </Show>
    </>
  );
}

export function MachineBreakdown(props: {
  attribution?: Events_load_attribution;
}) {
  return (
    <Show
      when={props.attribution}
      fallback={<NoData text={text.attributionUnavailable} />}
    >
      {(sample) => (
        <LoadTable label={text.projects}>
          <For each={[...sample().projects].sort(byLoad)}>
            {(project) => (
              <LoadRow
                class="ov-load-machine-project"
                label={project.name}
                load={project.load}
              />
            )}
          </For>
          <Show
            when={
              sample().unassigned.rss_bytes > 0 ||
              (sample().unassigned.cpu_hundredths ?? 0) > 0
            }
          >
            <LoadRow label={text.unassigned} load={sample().unassigned} />
          </Show>
          <Show when={sample().adehq}>
            {(load) => <LoadRow label={text.adehq} load={load()} />}
          </Show>
          <LoadRow label={text.other} load={sample().other} />
        </LoadTable>
      )}
    </Show>
  );
}
