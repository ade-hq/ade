import { For, Show, createMemo } from "solid-js";
import type { JSX } from "@solidjs/web";
import { ClientMark } from "../clients/ClientMark";
import { strings } from "../strings";
import { StaleChip } from "../usage/parts";
import { limitRenewalLine, visibleLimitReason } from "../usage/renewal-copy";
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
    />
  );
}

export function projectLimitWindows(limits?: LimitsAccount) {
  return limits?.reading && !limits.home && !needsSignIn(limits)
    ? accountWindows(limits.reading)
    : [];
}

export function ProjectLimitRow(props: {
  account: Pick<LimitsAccount, "account_id" | "client" | "label">;
  limits?: LimitsAccount | undefined;
  projectId: string;
  working?: readonly string[] | undefined;
  outsidePlan?: boolean | undefined;
  hidden?: boolean | undefined;
  defaultAccount?: boolean | undefined;
  groupHistory?: boolean | undefined;
  reading?: boolean | undefined;
  readFailed?: boolean | undefined;
  visibleRefresh?: boolean | undefined;
  /** Nothing is read here, so the row says neither what is left nor what was used. */
  noReading?: boolean | undefined;
  before?: JSX.Element;
  after?: JSX.Element;
  children?: JSX.Element;
}) {
  const reading = () => props.limits?.reading;
  const needsLogin = () => props.limits && needsSignIn(props.limits);
  const windows = createMemo(() => projectLimitWindows(props.limits));
  const project = () =>
    props.limits?.projects.find(
      ({ project_id }) => project_id === props.projectId,
    );
  const working = () => props.working ?? [];
  const hasAgent = () =>
    working().length > 0 || project()?.relations.includes("bound");
  const projectShare = () => {
    if (!props.limits || props.noReading) return null;
    if (!project()?.relations.includes("used")) {
      return hasAgent() || props.groupHistory ? null : text.noProjectUsage;
    }
    if (needsLogin() || props.limits.home) return null;
    const share = project()?.share;
    const current = reading();
    if (
      share?.attributed_percent === undefined ||
      share.limit_percent === null ||
      share.gate.state === "unknown" ||
      !current ||
      !("windows" in current)
    )
      return null;
    const window = current.windows.find(
      ({ name }) => name === share.gate.window,
    );
    return window
      ? strings.quota.projectUsed(
          share.attributed_percent,
          share.limit_percent,
          windowName(window, current.windows),
        )
      : null;
  };
  const status = () => {
    const current = reading();
    const home = props.limits?.home;
    if (home) return usage.home[home];
    if (needsLogin()) return usage.why.signed_out;
    if (props.reading) return usage.reading;
    if (!current) return strings.usage.loading;
    return (
      (props.visibleRefresh &&
      "why" in current &&
      current.why &&
      current.why !== "no_reading"
        ? visibleLimitReason(current.why)
        : readingText(current, props.account.client)?.text) ?? usage.noWindow
    );
  };
  const readNote = () => {
    if (props.noReading || needsLogin() || props.limits?.home) return null;
    if (props.visibleRefresh) return limitRenewalLine(props.limits);
    if (props.readFailed) return usage.readFailed;
    const current = reading();
    if (!current || !("windows" in current)) return null;
    if (current.no_new_data) return usage.noNewData(current.read_at);
    if (
      current.state === "stale" &&
      props.account.client === "claude_code" &&
      hasAgent()
    )
      return text.agentReports;
    return null;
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
          <Show
            when={!props.visibleRefresh && windows().length > 0 && reading()}
          >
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
        fallback={
          <Show when={!props.noReading}>
            <span class="ov-limit-text muted">{status()}</span>
          </Show>
        }
      >
        <div class="ov-limit-windows">
          <For each={windows()} keyed={(window) => window.name}>
            {(window) => <WindowRing window={window()} among={windows()} />}
          </For>
        </div>
      </Show>
      <Show when={readNote()}>
        {(note) => (
          <span class="ov-limit-text muted" role="status">
            {note()}
          </span>
        )}
      </Show>
      <Show when={projectShare()}>
        {(line) => <span class="ov-limit-text muted">{line()}</span>}
      </Show>
      <Show when={working().length > 0}>
        <span class="ov-limit-text">
          {text.working(strings.usage.list(working()), working().length)}
        </span>
      </Show>
      {props.children}
    </li>
  );
}
