import { For, Show, createMemo } from "solid-js";
import type { JSX } from "@solidjs/web";
import { ClientMark } from "../clients/ClientMark";
import { strings } from "../strings";
import { StaleChip } from "../usage/parts";
import { needsSignIn } from "../usage/refresh";
import { readingText, windowName, type LimitWindow } from "../usage/texts";
import type { LimitsAccount } from "../usage/usage-source";
import { LimitRing } from "./LimitRing";
import { accountWindows, windowRing } from "./limit-rings";

const text = strings.overview.limits;
const usage = strings.usage.limits;

function WindowRing(props: {
  window: LimitWindow;
  among: readonly LimitWindow[];
}) {
  const ring = createMemo(() => windowRing(props.window, props.among));
  return (
    <LimitRing
      name={ring().name}
      percent={ring().percent}
      reached={ring().reached}
      resetsAt={ring().resetsAt}
      note={ring().note}
      end={ring().end}
      forecast={props.window.forecast}
      remaining
    />
  );
}

type LimitDetails = {
  account: Pick<LimitsAccount, "account_id" | "client" | "label">;
  limits?: LimitsAccount | undefined;
  projectId: string;
  working?: readonly string[] | undefined;
  groupHistory?: boolean | undefined;
  readFailed?: boolean | undefined;
};

export function projectLimitDetails(props: LimitDetails) {
  const reading = props.limits?.reading;
  const needsLogin = props.limits && needsSignIn(props.limits);
  const home = props.limits?.home;
  const windows =
    reading && !needsLogin && !home ? accountWindows(reading) : [];
  const project = props.limits?.projects.find(
    ({ project_id }) => project_id === props.projectId,
  );
  const working = props.working ?? [];
  const hasAgent = working.length > 0 || project?.relations.includes("bound");
  const projectNote = (() => {
    if (!props.limits) return null;
    if (!project?.relations.includes("used")) {
      return hasAgent || props.groupHistory ? null : text.noProjectUsage;
    }
    if (needsLogin || home) return null;
    const share = project.share;
    if (
      share?.attributed_percent === undefined ||
      !reading ||
      !("windows" in reading)
    )
      return null;
    const window = reading.windows.find(
      ({ name }) => name === share.gate.window,
    );
    return window
      ? text.projectUsed(
          strings.percentOf(share.attributed_percent),
          windowName(window, reading.windows),
        )
      : null;
  })();
  const readNote = (() => {
    if (needsLogin || home) return null;
    if (props.readFailed) return usage.readFailed;
    if (!reading || !("windows" in reading)) return null;
    if (reading.no_new_data) return usage.noNewData(reading.read_at);
    if (
      reading.state === "stale" &&
      props.account.client === "claude_code" &&
      hasAgent
    )
      return text.agentReports;
    return null;
  })();
  const workingNote = working.length
    ? text.working(strings.usage.list(working), working.length)
    : null;
  return {
    windows,
    needsLogin,
    projectNote,
    readNote,
    workingNote,
    // A status replacing the windows does not make a full preview tall.
    hasExtraLine:
      windows.length > 0 && Boolean(projectNote || readNote || workingNote),
  };
}

export function ProjectLimitRow(
  props: LimitDetails & {
    outsidePlan?: boolean | undefined;
    hidden?: boolean | undefined;
    defaultAccount?: boolean | undefined;
    reading?: boolean | undefined;
    before?: JSX.Element;
    after?: JSX.Element;
    children?: JSX.Element;
  },
) {
  const details = createMemo(() => projectLimitDetails(props));
  const reading = () => props.limits?.reading;
  const windows = () => details().windows;
  const status = () => {
    const current = reading();
    const home = props.limits?.home;
    if (home) return usage.home[home];
    if (details().needsLogin) return usage.why.signed_out;
    if (props.reading) return usage.reading;
    if (!current) return strings.usage.loading;
    return readingText(current, props.account.client)?.text ?? usage.noWindow;
  };

  return (
    <li
      class="ov-limit"
      data-account={props.account.account_id}
      hidden={props.hidden}
    >
      <div class="ov-limit-who">
        {props.before}
        <span class="ov-limit-identity">
          <ClientMark client={props.account.client} />
          <span
            class="ov-limit-name"
            translate="no"
            title={props.account.label}
          >
            {props.account.label}
          </span>
        </span>
        <span class="ov-limit-marks">
          <Show when={windows().length > 0 && reading()}>
            {(current) => <StaleChip reading={current()} />}
          </Show>
          <Show when={props.defaultAccount}>
            <span class="muted ov-limit-default">
              {text.defaultAccountMark}
            </span>
          </Show>
          <Show when={props.outsidePlan}>
            <span class="ov-limit-text muted">{text.outsidePlan}</span>
          </Show>
        </span>
        {props.after}
      </div>
      <Show
        when={windows().length > 0}
        fallback={<span class="ov-limit-text muted">{status()}</span>}
      >
        <div class="ov-limit-windows">
          <For each={windows()} keyed={(window) => window.name}>
            {(window) => <WindowRing window={window()} among={windows()} />}
          </For>
        </div>
      </Show>
      <Show when={details().readNote}>
        {(note) => (
          <span class="ov-limit-text muted" role="status">
            {note()}
          </span>
        )}
      </Show>
      <Show when={details().projectNote}>
        {(line) => <span class="ov-limit-text muted">{line()}</span>}
      </Show>
      <Show when={details().workingNote}>
        {(line) => <span class="ov-limit-text">{line()}</span>}
      </Show>
      {props.children}
    </li>
  );
}
