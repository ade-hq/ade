import { Show, createSignal, createUniqueId, useContext } from "solid-js";
import type { JSX } from "@solidjs/web";
import { useAway } from "../core/parts";
import type {
  Events_machine_load,
  Events_process_load,
} from "../ipc/wire.generated";
import { ChipIcon, DatabaseIcon, GpuIcon, MemoryIcon } from "../shell/icons";
import { strings } from "../strings";
import { MachineBreakdown, noCpu, ProjectBreakdown } from "./LoadBreakdown";
import { OverviewSourceContext, type LoadSample } from "./overview-source";
import { Bar, NoData, RowBlock, noValue, usageTone } from "./parts";

const text = strings.overview.load;
const machineText = text.machineMeasurements;

function Meter(props: {
  icon: JSX.Element;
  label: string;
  value: string;
  share: number | null;
  note?: string;
  projectDisk?: boolean;
}) {
  return (
    <li
      class={props.projectDisk ? "ov-meter ov-meter-project-disk" : "ov-meter"}
    >
      <span class="ov-meter-label">
        {props.icon}
        {props.label}
      </span>{" "}
      <span class="ov-meter-value" title={props.value}>
        {props.value}
      </span>
      <Show when={props.share !== null}>
        <Bar value={props.share ?? 0} tone={usageTone(props.share ?? 0)} />
      </Show>
      <Show when={props.note}>
        <span class="ov-meter-note">{props.note}</span>
      </Show>
    </li>
  );
}

function capacityShare(used: number, total: number) {
  return total > 0 ? (100 * used) / total : null;
}

/** The computer's meters, here and in «Ресурсы». */
export function MachineMeters(props: { machine?: Events_machine_load }) {
  const away = useAway();
  const ready = () =>
    props.machine?.state === "ready" ? props.machine : undefined;
  const message = () => {
    // ADE-648: the core measures the computer; without it there is no reading.
    if (away()) return strings.usage.problems.offline;
    const state = props.machine?.state;
    if (state === "sampling" || state === "unsupported") return text[state];
    return text.unavailable;
  };
  return (
    <Show when={ready()} fallback={<NoData text={message()} />}>
      {(load) => {
        const occupiedDisk = () =>
          Math.max(0, load().disk_total_bytes - load().disk_available_bytes);
        return (
          <ul class="ov-meters ov-meters-machine">
            <Meter
              icon={<ChipIcon />}
              label={machineText.cpu}
              value={
                load().cpu_percent === null
                  ? noCpu(away())
                  : machineText.occupied(
                      strings.percentOf(load().cpu_percent ?? 0),
                    )
              }
              share={load().cpu_percent}
            />
            <Meter
              icon={<MemoryIcon />}
              label={machineText.ram}
              value={machineText.capacity(
                load().ram_used_bytes,
                load().ram_total_bytes,
              )}
              share={capacityShare(
                load().ram_used_bytes,
                load().ram_total_bytes,
              )}
            />
            <Meter
              projectDisk
              icon={<DatabaseIcon />}
              label={machineText.disk}
              value={machineText.capacity(
                occupiedDisk(),
                load().disk_total_bytes,
              )}
              share={capacityShare(occupiedDisk(), load().disk_total_bytes)}
              note={machineText.free(load().disk_available_bytes)}
            />
          </ul>
        );
      }}
    </Show>
  );
}

/** The row's line in the demo: «CPU 34 % · RAM 5,1 / 16 ГБ · GPU 8 %». */
function sampleSummary(load: LoadSample | null): string {
  if (!load) return noValue;
  return [
    `${text.cpu} ${strings.percentOf(load.cpu)}`,
    `${text.ram} ${text.ramValue(load.ramUsedGb, load.ramTotalGb)}`,
    `${text.gpu} ${load.gpu === null ? text.noGpu : machineText.occupied(strings.percentOf(load.gpu))}`,
  ].join(" · ");
}

/** The row's line with a core: the project's own processes, «CPU 3 % · RAM 412 МиБ». */
export function processSummary(
  { cpu_hundredths: cpu, rss_bytes }: Events_process_load,
  away: boolean,
): string {
  return [
    `${text.cpu} ${cpu === null ? noCpu(away) : text.processCpu(cpu)}`,
    `${text.ram} ${text.processRam(rss_bytes)}`,
  ].join(" · ");
}

export function LoadCard(props: {
  projectId: string;
  load: LoadSample | null;
  open: boolean;
}) {
  let dialog: HTMLDialogElement | undefined;
  const dialogTitle = createUniqueId();
  const [dialogOpen, setDialogOpen] = createSignal(false);
  const [expanded, setExpanded] = createSignal(false);
  const machine = useContext(OverviewSourceContext).watchMachine?.(
    () => props.open || dialogOpen(),
  );
  const away = useAway();
  const ready = () => {
    const load = machine?.();
    return load?.state === "ready" ? load : undefined;
  };
  const project = () =>
    ready()?.attribution?.projects.find(
      (row) => row.project_id === props.projectId,
    );
  const summary = () => {
    if (!machine) return sampleSummary(props.load);
    const row = project();
    if (!row) return noValue;
    return processSummary(row.load, away());
  };
  return (
    <RowBlock
      area="load"
      icon={<ChipIcon />}
      title={text.title}
      qualifier={machine ? text.project : text.qualifier}
      summary={summary()}
      expanded={expanded()}
      onToggle={() => setExpanded((open) => !open)}
      outside={
        machine && (
          <dialog
            class="core-dialog ov-machine-dialog"
            aria-labelledby={dialogTitle}
            ref={(element) => (dialog = element)}
            onClose={() => setDialogOpen(false)}
          >
            <div class="ov-machine-head">
              <h2 id={dialogTitle}>{text.machine}</h2>
              <form method="dialog">
                <button type="submit" class="ov-button quiet">
                  {text.close}
                </button>
              </form>
            </div>
            <MachineMeters machine={machine()} />
            <Show when={ready()}>
              {(machine) => <MachineBreakdown machine={machine()} />}
            </Show>
          </dialog>
        )
      }
      end={
        machine && (
          <button
            type="button"
            class="ov-button quiet"
            aria-haspopup="dialog"
            aria-label={text.machine}
            onClick={() => {
              if (!dialog) return;
              dialog.showModal();
              setDialogOpen(true);
            }}
          >
            <span class="ov-load-machine-full" aria-hidden="true">
              {text.machine}
            </span>
            <span class="ov-load-machine-brief" aria-hidden="true">
              {text.machineBrief}
            </span>
          </button>
        )
      }
    >
      {machine ? (
        <>
          <Show
            when={project()}
            fallback={
              <NoData
                text={
                  away()
                    ? strings.usage.problems.offline
                    : ready()
                      ? text.attributionUnavailable
                      : machine()?.state === "unsupported"
                        ? text.unsupported
                        : machine()?.state === "unavailable"
                          ? text.unavailable
                          : text.sampling
                }
              />
            }
          >
            {(row) => <ProjectBreakdown project={row()} />}
          </Show>
        </>
      ) : (
        <Show
          when={props.load}
          keyed
          fallback={<NoData text={text.noDataText} />}
        >
          {(load) => (
            <ul class="ov-meters">
              <Meter
                icon={<ChipIcon />}
                label={text.cpu}
                value={machineText.occupied(strings.percentOf(load.cpu))}
                share={load.cpu}
              />
              <Meter
                icon={<MemoryIcon />}
                label={text.ram}
                value={machineText.occupied(
                  text.ramValue(load.ramUsedGb, load.ramTotalGb),
                )}
                share={capacityShare(load.ramUsedGb, load.ramTotalGb)}
              />
              <Meter
                icon={<GpuIcon />}
                label={text.gpu}
                value={
                  load.gpu === null
                    ? text.noGpu
                    : machineText.occupied(strings.percentOf(load.gpu))
                }
                share={load.gpu}
              />
            </ul>
          )}
        </Show>
      )}
    </RowBlock>
  );
}
