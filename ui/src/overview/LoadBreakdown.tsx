import { For, Show, createMemo } from "solid-js";
import type { JSX } from "@solidjs/web";
import type {
  Events_machine_load,
  Events_process_load,
  Events_project_load,
  Events_terminal_load,
} from "../ipc/wire.generated";
import { ClientMark } from "../clients/ClientMark";
import { useAway } from "../core/parts";
import type { ClientIconId } from "../clients/marks";
import { strings } from "../strings";
import { agents } from "../terminal/agents";
import { ListPreview, NoData, noValue } from "./parts";

const text = strings.overview.load;
const machineText = text.machineMeasurements;
const gibibyte = 1024 ** 3;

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
  machineRam?: number | "below-tenth" | null;
  includedInRemainder?: boolean;
  /** The agent client a terminal row runs, marked before its name. */
  client?: ClientIconId;
}) {
  const away = useAway();
  const cpu = () => props.load.cpu_hundredths;
  const cpuText = () => {
    const value = cpu();
    if (value === null) return noCpu(away());
    return props.machineRam === undefined
      ? text.processCpu(value)
      : machineText.cpuAmount(value);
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
      <td
        class="ov-load-rss"
        data-rss={props.load.rss_bytes}
        data-ram-state={
          props.includedInRemainder
            ? "included"
            : props.machineRam === null
              ? "unavailable"
              : undefined
        }
      >
        {props.machineRam === undefined
          ? text.processRam(props.load.rss_bytes)
          : props.machineRam === null
            ? noValue
            : props.machineRam === "below-tenth"
              ? "<" + machineText.ramAmount(1)
              : machineText.ramAmount(props.machineRam)}
      </td>
    </tr>
  );
}

function LoadTable(props: {
  id?: string;
  label: string;
  children: JSX.Element;
  machine?: boolean;
  footer?: JSX.Element;
}) {
  return (
    <table
      id={props.id}
      class={
        props.machine ? "ov-load-table ov-load-table-machine" : "ov-load-table"
      }
      aria-label={props.label}
    >
      <thead>
        <tr>
          <th scope="col">
            {props.machine ? machineText.itemColumn : undefined}
          </th>
          <th scope="col">
            {props.machine ? machineText.cpuColumn : text.cpu}
          </th>
          <th scope="col">
            {props.machine ? machineText.ramColumn : text.ram}
          </th>
        </tr>
      </thead>
      <tbody>{props.children}</tbody>
      <Show when={props.footer}>
        <tfoot>{props.footer}</tfoot>
      </Show>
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

function isIdle(project: Events_project_load) {
  return project.load.cpu_hundredths === 0 && project.load.rss_bytes === 0;
}

function ramTenths(bytes: number) {
  return Math.floor((bytes * 10) / gibibyte);
}

export function MachineBreakdown(props: {
  machine: Extract<Events_machine_load, { state: "ready" }>;
}) {
  const away = useAway();
  const sample = () => props.machine.attribution;
  const sorted = createMemo(() => [...(sample()?.projects ?? [])].sort(byLoad));
  const active = createMemo(() =>
    sorted().filter((project) => !isIdle(project)),
  );
  const idle = createMemo(() => sorted().filter(isIdle));
  const total = () =>
    Math.round((props.machine.ram_used_bytes * 10) / gibibyte);
  const ramAttribution = () => sample()?.ram_attribution;
  const memory = (bytes: number | undefined) =>
    bytes === undefined ? null : ramTenths(bytes);
  const projectMemory = (id: string) => {
    const bytes = ramAttribution()?.projects[id];
    return bytes !== undefined && bytes > 0 && ramTenths(bytes) === 0
      ? ("below-tenth" as const)
      : memory(bytes);
  };
  const ramRemaining = createMemo(() => {
    const ram = ramAttribution();
    if (!ram) return null;
    const owned = Object.values(ram.projects)
      .concat(ram.adehq_bytes ?? 0, ram.unassigned_bytes ?? 0)
      .reduce((sum, bytes) => sum + ramTenths(bytes), 0);
    return total() - owned;
  });

  return (
    <Show
      when={sample()}
      fallback={<NoData text={text.attributionUnavailable} />}
    >
      {(attribution) => (
        <section class="ov-machine-breakdown">
          <h3>{machineText.breakdown}</h3>
          <LoadTable
            machine
            label={machineText.breakdown}
            footer={
              <tr class="ov-machine-total">
                <th scope="row">{machineText.total}</th>
                <td>{props.machine.cpu_percent ?? noCpu(away())}</td>
                <td>{machineText.ramAmount(total())}</td>
              </tr>
            }
          >
            <For each={active()}>
              {(project) => (
                <LoadRow
                  class="ov-load-machine-project"
                  label={project.name}
                  load={project.load}
                  machineRam={projectMemory(project.project_id)}
                />
              )}
            </For>
            <Show
              when={
                attribution().unassigned.rss_bytes > 0 ||
                (attribution().unassigned.cpu_hundredths ?? 0) > 0
              }
            >
              <LoadRow
                label={text.unassigned}
                load={attribution().unassigned}
                machineRam={memory(ramAttribution()?.unassigned_bytes)}
                includedInRemainder={
                  !!ramAttribution() &&
                  ramAttribution()?.unassigned_bytes === undefined
                }
              />
            </Show>
            <Show when={attribution().adehq}>
              {(load) => (
                <LoadRow
                  label={text.adehq}
                  load={load()}
                  machineRam={memory(ramAttribution()?.adehq_bytes)}
                  includedInRemainder={
                    !!ramAttribution() &&
                    ramAttribution()?.adehq_bytes === undefined
                  }
                />
              )}
            </Show>
            <LoadRow
              label={machineText.rest}
              load={attribution().other}
              machineRam={ramRemaining()}
            />
          </LoadTable>
          <Show when={ramRemaining() !== null}>
            <p class="muted">{machineText.approximate}</p>
          </Show>
          <Show when={idle().length > 0}>
            <details class="ov-machine-idle">
              <summary>{machineText.idle(idle().length)}</summary>
              <LoadTable machine label={machineText.idle(idle().length)}>
                <For each={idle()}>
                  {(project) => (
                    <LoadRow
                      label={project.name}
                      load={project.load}
                      machineRam={projectMemory(project.project_id)}
                    />
                  )}
                </For>
              </LoadTable>
            </details>
          </Show>
        </section>
      )}
    </Show>
  );
}
