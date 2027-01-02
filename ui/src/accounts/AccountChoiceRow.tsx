import { For, Show, createUniqueId } from "solid-js";
import { LiftHoldLink } from "../core/parts";
import type {
  Common_Account,
  Common_AccountPlanAutomaticAccount,
  Common_AccountPlanGate as Gate,
  Common_AccountPlanLimits as Limits,
} from "../ipc/wire.generated";
import { ProjectLimitRow } from "../overview/ProjectLimitRow";
import { Dropdown } from "../shell/Dropdown";
import { MoreMenu } from "../shell/MoreMenu";
import { followInApp, settingsHref } from "../shell/section-list";
import { strings } from "../strings";
import { needsSignIn } from "../usage/refresh";
import { windowName } from "../usage/texts";
import type { LimitsAccount } from "../usage/usage-source";
import type { ChosenAccount } from "./account-choice";
import { accountPlanReason, planReason } from "./AccountPlanStatus";
import { accountSettingsId } from "./settings-link";
import { reportedKind } from "./clients";
import {
  askedAccounts,
  lastNoWithoutCurrentAnswer,
  payerUnseen,
  programChargeLine,
  signedInByToken,
} from "./extra-charges";
import {
  limitLeavesOut,
  notCounted,
  rowNote,
  unmeasured,
  unmeasuredName,
  zeroLimitNote,
} from "./unmeasured";

const text = strings.accounts.plan;
const words = strings.accounts.choice;
const limits = strings.usage.limits;

/** A percent that may stay empty: no limit then. */
function PercentInput(props: {
  label: string;
  value: number | null;
  change: (value: number | null) => void;
  disabled: boolean;
  /** The first field takes the focus when the form opens. */
  first?: boolean;
}) {
  const id = createUniqueId();
  return (
    <div class="account-choice-percent">
      <label for={id}>{props.label}</label>
      <span class="account-plan-value">
        <input
          id={id}
          ref={(element) => {
            if (props.first) queueMicrotask(() => element.focus());
          }}
          type="number"
          min="0"
          max="100"
          step="1"
          disabled={props.disabled}
          value={props.value ?? ""}
          onInput={({ currentTarget }) => {
            if (currentTarget.validity.valid)
              props.change(
                currentTarget.value === "" ? null : currentTarget.valueAsNumber,
              );
          }}
        />
        <span aria-hidden="true">%</span>
      </span>
    </div>
  );
}

/** One account of «На каких аккаунтах работает проект»: the project's row with a tick and a limit. */
export function AccountChoiceRow(props: {
  account: Common_Account;
  draftOnly?: boolean;
  projectId: string | undefined;
  limits: LimitsAccount | undefined;
  noReading: boolean;
  reading: boolean;
  readFailed: boolean;
  visibleRefresh?: boolean | undefined;
  working: readonly string[] | undefined;
  hidden: boolean;
  /** The person ticks accounts here; else the list is only to read. */
  choosing: boolean;
  chosen: ChosenAccount | undefined;
  /** What stands before any choice was made: nothing is picked by adehq there. */
  now: boolean;
  /** Until when the account is on hold. */
  heldUntil: string | undefined;
  /** The core's answer about the choice as it stands. */
  status: Limits | undefined;
  /** Its last one about the account itself, also while the next is awaited. */
  known: Limits | undefined;
  automatic: Common_AccountPlanAutomaticAccount | undefined;
  disabled: boolean;
  limitOpen: boolean;
  onToggle: () => void;
  onChange: (part: Partial<ChosenAccount>) => void;
  onLimit: (open: boolean) => void;
  up: (() => void) | undefined;
  down: (() => void) | undefined;
}) {
  const formId = createUniqueId();
  const account = () => props.account;
  const subscription = () => account().kind === "subscription";
  const windows = () => account().limits?.windows ?? [];
  const period = (name: string) => {
    if (name === "seven_day") return text.weekWindow;
    if (name === "five_hour") return text.shortWindow;
    const reading = props.limits?.reading;
    const known = reading && "windows" in reading ? reading.windows : [];
    const window = known.find((one) => one.name === name);
    if (window) {
      const label = windowName(window, known);
      // «5 часов» for every client: Codex names its windows in its own way.
      return window.class === "five_hour"
        ? label.replace(limits.classes.five_hour, text.shortWindow)
        : label;
    }
    // The page has no reading yet: the length says it, the client's name is an id.
    const minutes = windows().find((one) => one.name === name)?.window_minutes;
    if (minutes === 300) return text.shortWindow;
    return minutes === 10_080 ? text.weekWindow : limits.names.other;
  };
  const hasFiveHours = () =>
    windows().some(
      ({ name, window_minutes }) =>
        window_minutes === 300 ||
        (window_minutes === null && name === "five_hour"),
    );
  const spareWindows = () => {
    const names = windows().map(({ name }) => name);
    const selected = props.chosen?.maximum?.window;
    return [
      ...new Set([
        ...(names.length ? names : ["seven_day"]),
        ...(selected ? [selected] : []),
      ]),
    ].map((value) => ({ value, label: period(value) }));
  };
  const spareWindow = () =>
    props.chosen?.maximum?.window ??
    (
      spareWindows().find(({ value }) => value === "seven_day") ??
      spareWindows()[0]!
    ).value;
  const limited = () => {
    const row = props.chosen;
    if (!row) return false;
    return (row.spare ? row.maximum : (row.week ?? row.five)) !== null;
  };

  /** The core's answer about this very limit; an edited one waits for its own. */
  const answered = (kind: Gate["kind"], percent: number, window?: string) =>
    props.draftOnly
      ? undefined
      : props.status?.gates.find(
          (gate) =>
            gate.kind === kind &&
            gate.limit_percent === percent &&
            (!window || (gate.gate.window ?? window) === window) &&
            !notCounted(gate),
        )?.gate;
  const share = (
    kind: "project_share" | "five_hour_share",
    percent: number | null,
    name: string,
  ) => {
    if (percent === null) return [];
    const gate = answered(kind, percent);
    if (gate?.state === "at")
      return [strings.accounts.gate.shareReached(percent, gate.resets_at)];
    if (gate?.state === "unknown")
      return [strings.accounts.gate.shareUnknown(percent)];
    return [words.limitIs(percent, name.toLowerCase())];
  };
  const leftOut = () =>
    !!props.heldUntil ||
    signedOut() ||
    props.automatic?.charge_note === "unchecked" ||
    (!props.automatic &&
      !!lastNoWithoutCurrentAnswer(account())?.check_failed) ||
    !!chargeExclusion();
  const limitLines = () => {
    const row = props.chosen;
    // A reason against the account stands alone: when a spare one is taken is no news then.
    if (!row || (!props.draftOnly && row.spare && leftOut())) return [];
    if (!row.spare)
      return [
        ...share("project_share", row.week, text.weekWindow),
        ...share("five_hour_share", row.five, text.shortWindow),
      ];
    if (!row.maximum) return [words.spareNote];
    const { max_percent, window } = row.maximum;
    const gate = answered("overflow_maximum", max_percent, window);
    const name = period(window).toLowerCase();
    return [
      words.spareNote,
      gate?.state === "at"
        ? words.spareOver(max_percent, name, gate.resets_at)
        : words.spareIs(max_percent, name),
      ...(gate?.state === "unknown" ? [text.noWindow] : []),
    ];
  };
  const ceilingLine = () => {
    const gate = props.known?.gates.find(({ kind }) => kind === "ceiling");
    if (!gate || gate.limit_percent === null) return null;
    if (gate.gate.state === "at")
      return strings.accounts.gate.ceilingReached(
        gate.limit_percent,
        gate.gate.resets_at,
      );
    return gate.gate.state === "unknown"
      ? strings.accounts.gate.ceilingUnknown(gate.limit_percent)
      : null;
  };

  const saysSignedOut = () => !!props.limits && needsSignIn(props.limits);
  const signedOut = () => {
    const gone = ["signed_out", "expired"];
    return (
      saysSignedOut() ||
      gone.includes(account().sign_in.state) ||
      gone.includes(props.known?.unavailable ?? "")
    );
  };
  const signInHref = () =>
    `${settingsHref("accounts")}#${accountSettingsId(account().id)}`;
  const uncheckedChargeLine = () =>
    lastNoWithoutCurrentAnswer(account()) ? null : words.unchecked;
  const chargeReadingLine = () => {
    const last = lastNoWithoutCurrentAnswer(account());
    if (!last || !props.automatic) return programChargeLine(account());
    const line =
      props.automatic.reason === null && !last.check_failed
        ? words.checkAgainAtStart(last.checked_at)
        : words.needsNewCheck(last.checked_at);
    return last.check_failed
      ? `${line} ${strings.accounts.extraCharges.checkFailed}`
      : line;
  };
  /** Why adehq does not take the account by itself, whatever is left there. */
  const chargeExclusion = () => {
    if (!subscription()) return words.key;
    if (props.now || signedOut()) return null;
    if (reportedKind(account().sign_in) === "api_key") return words.signedByKey;
    if (props.automatic) {
      const { reason, charge_note } = props.automatic;
      switch (charge_note) {
        case "possible":
          return words.possible;
        case "token":
          return words.byToken;
        case "payer_unseen":
          return words.payerUnseen(strings.accounts.clients[account().client]);
        case "unchecked":
          return uncheckedChargeLine();
        default:
          return reason && reason !== "project_paused"
            ? accountPlanReason(reason, account().client)
            : null;
      }
    }
    if (askedAccounts([account()]).length > 0) {
      if (account().overage === "possible") return words.possible;
      if (signedInByToken(account())) return words.byToken;
      if (account().client !== "antigravity" && payerUnseen(account()))
        return words.payerUnseen(strings.accounts.clients[account().client]);
      if (account().overage === "unknown") return uncheckedChargeLine();
    }
    return props.known?.unavailable === "metered"
      ? planReason("metered")
      : null;
  };
  const unmeasuredLines = () => {
    if (!unmeasured(account())) return [];
    const row = props.chosen;
    const shares = row?.spare ? [] : [row?.week, row?.five];
    const lines = [
      rowNote(account(), shares),
      shares.includes(0) ? zeroLimitNote([account()]) : null,
      row?.spare && limitLeavesOut([row.maximum?.max_percent])
        ? strings.accounts.unmeasured.maximum(unmeasuredName(account().client))
        : null,
    ].filter((line) => line !== null);
    return rowNote(account(), shares) ? lines : [words.unmeasured, ...lines];
  };

  const setMaximum = (percent: number | null) =>
    props.onChange({
      maximum:
        percent === null
          ? null
          : { max_percent: percent, window: spareWindow() },
    });

  return (
    <ProjectLimitRow
      account={{
        account_id: account().id,
        client: account().client,
        label: account().label,
      }}
      limits={props.limits}
      projectId={props.projectId ?? ""}
      working={props.working}
      hidden={props.hidden}
      reading={props.reading}
      readFailed={props.readFailed}
      visibleRefresh={props.visibleRefresh}
      noReading={props.noReading}
      before={
        <Show when={props.choosing}>
          <span class="account-choice-before">
            <label class="account-choice-tick">
              <input
                type="checkbox"
                aria-label={account().label}
                checked={!!props.chosen}
                disabled={props.disabled}
                onChange={() => props.onToggle()}
              />
            </label>
            <span
              class="account-plan-grip"
              data-off={props.chosen && !props.disabled ? undefined : ""}
              draggable={props.chosen && !props.disabled ? "true" : "false"}
              title={text.drag}
              aria-hidden="true"
            >
              ⠿
            </span>
          </span>
        </Show>
      }
      after={
        <Show when={props.choosing && props.chosen}>
          {(chosen) => (
            <span class="account-choice-after">
              <Show when={chosen().spare}>
                <span class="ov-badge">{words.spare}</span>
              </Show>
              <Show when={subscription() || limited()}>
                <button
                  type="button"
                  class="ov-button quiet"
                  disabled={props.disabled}
                  aria-expanded={props.limitOpen ? "true" : "false"}
                  aria-controls={props.limitOpen ? formId : undefined}
                  aria-label={`${words.setLimit} · ${account().label}`}
                  onClick={() => props.onLimit(!props.limitOpen)}
                >
                  {words.setLimit}
                </button>
              </Show>
              <Show when={!props.draftOnly}>
                <MoreMenu
                  class="account-plan-menu"
                  label={`${text.actions} · ${account().label}`}
                >
                  <button
                    type="button"
                    disabled={props.disabled || !props.up}
                    onClick={() => props.up?.()}
                  >
                    {text.up}
                  </button>
                  <button
                    type="button"
                    disabled={props.disabled || !props.down}
                    onClick={() => props.down?.()}
                  >
                    {text.down}
                  </button>
                  <button
                    type="button"
                    disabled={props.disabled}
                    onClick={() => props.onChange({ spare: !chosen().spare })}
                  >
                    {chosen().spare ? words.makeMain : words.makeSpare}
                  </button>
                </MoreMenu>
              </Show>
            </span>
          )}
        </Show>
      }
    >
      <Show when={!props.draftOnly}>
        <Show when={props.heldUntil}>
          {(until) => (
            <p>
              {words.held(until())} <LiftHoldLink />
            </p>
          )}
        </Show>
        <Show when={signedOut()}>
          <p>
            <Show when={props.noReading || !saysSignedOut()}>
              {text.signedOut}
              {" · "}
            </Show>
            <a
              href={signInHref()}
              onClick={(event) => followInApp(event, signInHref())}
            >
              {text.signIn}
            </a>
          </p>
        </Show>
        <Show when={ceilingLine()}>{(line) => <p>{line()}</p>}</Show>
        <Show when={props.automatic?.reason === "project_paused"}>
          <p class="muted">{text.paused}</p>
        </Show>
        <Show when={chargeExclusion()}>
          {(line) => <p class="muted">{line()}</p>}
        </Show>
        <Show when={subscription() && !signedOut() && chargeReadingLine()}>
          {(line) => <p class="muted">{line()}</p>}
        </Show>
        <For each={unmeasuredLines()}>
          {(line) => <p class="muted">{line}</p>}
        </For>
      </Show>
      <For each={limitLines()}>{(line) => <p class="muted">{line}</p>}</For>
      <Show when={props.limitOpen && props.chosen}>
        {(chosen) => (
          <div
            class="account-choice-limit"
            id={formId}
            role="group"
            aria-label={`${words.setLimit} · ${account().label}`}
          >
            <Show
              when={chosen().spare}
              fallback={
                <>
                  <PercentInput
                    first
                    label={words.limitWeek}
                    value={chosen().week}
                    disabled={props.disabled}
                    change={(week) => props.onChange({ week })}
                  />
                  <Show when={hasFiveHours() || chosen().five !== null}>
                    <PercentInput
                      label={words.limitFive}
                      value={chosen().five}
                      disabled={props.disabled}
                      change={(five) => props.onChange({ five })}
                    />
                  </Show>
                </>
              }
            >
              <PercentInput
                first
                label={words.limitSpare}
                value={chosen().maximum?.max_percent ?? null}
                disabled={props.disabled}
                change={setMaximum}
              />
              <Show when={chosen().maximum && spareWindows().length > 1}>
                <Dropdown
                  label={text.window}
                  value={spareWindow()}
                  disabled={props.disabled}
                  options={spareWindows()}
                  onChange={(window) => {
                    const maximum = chosen().maximum;
                    if (maximum)
                      props.onChange({ maximum: { ...maximum, window } });
                  }}
                />
              </Show>
            </Show>
            <p class="muted">{words.limitNote}</p>
            <Show when={limited()}>
              <button
                type="button"
                class="ov-button quiet"
                disabled={props.disabled}
                onClick={() => {
                  props.onChange(
                    chosen().spare
                      ? { maximum: null }
                      : { week: null, five: null },
                  );
                  props.onLimit(false);
                }}
              >
                {words.dropLimit}
              </button>
            </Show>
          </div>
        )}
      </Show>
    </ProjectLimitRow>
  );
}
