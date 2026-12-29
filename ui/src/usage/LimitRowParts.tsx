import { For, Show } from "solid-js";
import { accountSettingsId } from "../accounts/AccountPlanStatus";
import { quotaTone } from "../i18n/quota";
import { followInApp, settingsHref } from "../shell/section-list";
import { strings } from "../strings";
import {
  accountAvailability,
  isSummaryWindow,
  limitReasons,
  remainingOf,
  tighterModels,
  type AccountAvailability,
  type LimitPeriod,
} from "./limit-row";
import { LimitWindowValue, limitWord } from "./LimitWindowValue";
import { visibleLimitReason } from "./renewal-copy";
import {
  windowGroup,
  windowLength,
  windowName,
  type LimitWindow,
} from "./texts";
import type { LimitsAccount } from "./usage-source";

const text = strings.usage.limits;

export function accountHref(account: LimitsAccount): string {
  return `${settingsHref("accounts")}#${accountSettingsId(account.account_id)}`;
}

export function AvailabilitySummary(props: {
  accounts: readonly LimitsAccount[];
}) {
  const availability = () =>
    props.accounts.map((account) => ({
      account,
      ...accountAvailability(account),
    }));
  const ready = () => availability().filter(({ blocked }) => !blocked).length;
  const next = () => {
    let first: { account: LimitsAccount; until: string } | undefined;
    for (const { account, until } of availability()) {
      if (until && (!first || Date.parse(until) < Date.parse(first.until)))
        first = { account, until };
    }
    return first;
  };
  return (
    <dl class="limits-overview">
      <div>
        <dt>{text.screen.ready}</dt>
        <dd data-ready={ready() > 0 ? "" : undefined}>
          {text.screen.count(ready(), props.accounts.length)}
        </dd>
      </div>
      <Show when={next()}>
        {(item) => (
          <div>
            <dt>{text.screen.next(item().account.label)}</dt>
            <dd>
              <time datetime={item().until}>
                {strings.usage.moment(item().until)}
              </time>
            </dd>
          </div>
        )}
      </Show>
    </dl>
  );
}

export function AccountNow(props: {
  account: LimitsAccount;
  availability: AccountAvailability;
  windows: readonly LimitWindow[];
  asOf: string;
}) {
  const reason = () => limitReasons(props.account)[0];
  const next = () => props.availability.until;
  const renewal = () => props.account.renewal;
  const failed = () => {
    const current = renewal();
    return current?.state === "failed" ? current : null;
  };
  const authFailure = () =>
    failed()?.why === "signed_out" ||
    failed()?.why === "claude_auth_unverified";
  const apiKey = () => props.account.kind === "api_key";
  const quotaStatusTone = () => {
    const left = props.availability.lowestRemaining;
    return left === null ? undefined : quotaTone(left);
  };
  const forecast = () => {
    const now = Date.parse(props.asOf);
    const estimates = props.windows.flatMap((window) => {
      const estimate = window.forecast;
      return isSummaryWindow(window) &&
        !windowGroup(window.name) &&
        remainingOf(window) !== null &&
        estimate?.verdict === "runs_out_before_reset" &&
        estimate.runs_out_at
        ? [Date.parse(estimate.runs_out_at) - now]
        : [];
    });
    const duration = Math.min(...estimates);
    return Number.isFinite(duration) && duration > 0
      ? windowLength(Math.max(1, Math.round(duration / 60_000)))
      : null;
  };
  const status = () => {
    const { account, availability } = props;
    if (account.home) return text.home[account.home];
    if (availability.signIn) return text.why.signed_out;
    if (availability.exhausted) {
      if (
        props.windows.some(
          ({ name, used_percent, reached }) =>
            name === "quota" && reached && used_percent === null,
        )
      )
        return text.quotaReached;
      const time = next();
      return time
        ? text.screen.usedUpUntil(strings.usage.moment(time))
        : text.screen.usedUp;
    }
    if (availability.blocked) return text.screen.noStarts;
    if (apiKey()) return strings.core.limitLeft.apiKey;
    const estimate = quotaStatusTone() === "warn" ? forecast() : null;
    if (estimate) return text.screen.lowFor(estimate);
    const left = availability.lowestRemaining;
    return (left === null ? undefined : limitWord(left)) ?? text.screen.canWork;
  };
  const statusWords = () =>
    status()
      .split(/(\s+)/u)
      .map((word) =>
        word.includes("-") ? (
          <span class="limits-status-word">{word}</span>
        ) : (
          word
        ),
      );
  const adjustment = () => {
    if (props.availability.blocked) return undefined;
    const restriction = reason();
    if (!restriction)
      return props.availability.someGroupsBlocked
        ? text.screen.someModels
        : undefined;
    switch (restriction.reason) {
      case "high_risk_margin":
        return text.screen.important;
      case "weekly_pace":
        return text.screen.otherModel;
      case "claude_week_spare":
        return text.screen.otherAccount;
      default:
        return restriction.some_models ? text.screen.someModels : undefined;
    }
  };
  return (
    <div class="limits-now">
      <strong
        data-account-status
        data-tone={
          props.availability.blocked
            ? "danger"
            : apiKey()
              ? undefined
              : (quotaStatusTone() ?? "ok")
        }
      >
        {statusWords()}
      </strong>
      <Show when={!props.availability.exhausted && next()}>
        {(time) => <span class="muted">{text.screen.until(time())}</span>}
      </Show>
      <Show when={adjustment()}>
        {(line) => (
          <span class="muted" data-slowed>
            {line()}
            <Show when={reason()?.until}>
              {(end) => <> {text.until(end())}.</>}
            </Show>
          </span>
        )}
      </Show>
      <Show
        when={
          !apiKey() &&
          !props.availability.known &&
          !props.availability.blocked &&
          !failed()
        }
      >
        <span class="muted">{text.screen.unknownLimit}</span>
      </Show>
      <Show when={failed()}>
        {(failure) => (
          <span
            class="limits-renewal"
            role="status"
            data-blocked={
              authFailure() && props.availability.signIn ? "" : undefined
            }
          >
            {text.renewalFailed(failure().since)}.{" "}
            {visibleLimitReason(failure().why)}
          </span>
        )}
      </Show>
      <Show when={props.availability.signIn || authFailure()}>
        <a
          class="ov-link"
          href={accountHref(props.account)}
          onClick={(event) => followInApp(event, accountHref(props.account))}
        >
          {strings.accounts.signInButton}
        </a>
      </Show>
    </div>
  );
}

export function LimitPeriodCell(props: {
  period: LimitPeriod;
  account: LimitsAccount;
  windows: readonly LimitWindow[];
  availability: AccountAvailability;
  showLabel?: boolean;
}) {
  const apiKey = () => props.account.kind === "api_key";
  const windows = () =>
    apiKey()
      ? []
      : props.windows.filter(
          (window) => window.class === props.period && isSummaryWindow(window),
        );
  const absent = () => {
    if (apiKey()) return true;
    const { reading } = props.account;
    if (props.availability.signIn || props.account.home) return false;
    if (reading.state === "none") return reading.why === "opencode_no_windows";
    return (
      "windows" in reading &&
      (reading.completeness === "complete" ||
        (reading.completeness === "unknown" &&
          props.windows.some(isSummaryWindow)))
    );
  };
  return (
    <div class="limits-period" data-period={props.period}>
      <Show when={props.showLabel}>
        <span class="limits-period-name">{text.screen[props.period]}</span>
      </Show>
      <div class="limits-period-windows">
        <Show
          when={windows().length}
          fallback={
            <span class="muted">
              {absent() ? text.screen.absent : text.screen.noData}
            </span>
          }
        >
          <For each={windows()} keyed={(window) => window.name}>
            {(window) => (
              <div class="usage-window-cell" data-window={window().name}>
                <Show
                  when={
                    windowGroup(window().name) ??
                    (windows().length > 1
                      ? windowName(window(), props.windows)
                      : undefined)
                  }
                >
                  {(name) => <span class="usage-window-name">{name()}</span>}
                </Show>
                <LimitWindowValue
                  window={window()}
                  muted={
                    props.availability.blocked &&
                    !props.availability.windowsStopped.has(window().name)
                  }
                />
                <Show when={!windowGroup(window().name)}>
                  <For
                    each={tighterModels(
                      props.windows,
                      window(),
                      props.availability,
                    )}
                    keyed={(model) => model.name}
                  >
                    {(model) => (
                      <div
                        class="limits-model-summary"
                        data-model-summary={model().name}
                      >
                        <span class="usage-window-name">
                          {model().model ?? windowName(model(), props.windows)}
                        </span>
                        <LimitWindowValue window={model()} compact />
                      </div>
                    )}
                  </For>
                </Show>
              </div>
            )}
          </For>
        </Show>
      </div>
    </div>
  );
}
