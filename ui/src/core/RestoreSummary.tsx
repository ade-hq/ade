import { For, Show, createUniqueId } from "solid-js";
import type { Session_RestoreEntry } from "../ipc/wire.generated";
import { ChevronRight } from "../shell/icons";
import { language, strings } from "../strings";
import { clientNames } from "../terminal/agents";
import { useCore } from "./parts";

const text = strings.windowClose;
export type RestoreCounts = Record<
  "continued" | "interrupted" | "waiting_limit" | "started_new" | "skipped",
  number
> & {
  /** Their client is asked who pays. */
  checking?: number;
  /** Their client did not say who pays, or adehq has another reason not to start them. */
  silent?: number;
};

/** adehq did not start the agent, although its session is whole, and says why. */
export const stands = (entry: Session_RestoreEntry) =>
  entry.state === "unavailable" && Boolean(entry.reason);

export function countRestores(
  entries: readonly Session_RestoreEntry[],
): RestoreCounts {
  const counts: RestoreCounts = {
    continued: 0,
    interrupted: 0,
    waiting_limit: 0,
    started_new: 0,
    skipped: 0,
    checking: 0,
    silent: 0,
  };
  for (const entry of entries) {
    const { state } = entry;
    if (state === "checking_payer")
      counts.checking = (counts.checking ?? 0) + 1;
    else if (
      state === "payer_silent" ||
      state === "payer_hidden" ||
      stands(entry)
    )
      counts.silent = (counts.silent ?? 0) + 1;
    else
      counts[
        state === "removed" || state === "unavailable" ? "skipped" : state
      ]++;
  }
  return counts;
}

export function restoreResetTime(at: string | null | undefined): string | null {
  const date = at ? new Date(at) : null;
  return date && Number.isFinite(date.getTime())
    ? new Intl.DateTimeFormat(language(), {
        dateStyle: "short",
        timeStyle: "short",
      }).format(date)
    : null;
}

function unavailable(entry: Session_RestoreEntry): string {
  switch (entry.reason) {
    case "key":
      return text.keyPays;
    case "limits_unknown":
      return text.limitsUnknown(entry.account_label);
    case "signed_out":
      return text.signedOut(entry.account_label);
    default:
      return text.unavailable;
  }
}

/**
 * Where a file or a variable hides who pays, the sentence that names it says both. That the agent has
 * not started stands above the rows of the summary, and beside the button in the tab.
 */
function payerHidden(entry: Session_RestoreEntry): string {
  const named = entry.paid_elsewhere;
  return named?.path || named?.variable
    ? strings.waiting.payer.unknown(named)
    : text.payerHidden(entry.account_label);
}

/** What the summary and the agent's tab say of it. */
function outcome(entry: Session_RestoreEntry): string {
  switch (entry.state) {
    case "continued":
      return text.continued;
    case "interrupted":
      return text.interrupted;
    case "waiting_limit":
      return text.waiting(
        entry.account_label,
        restoreResetTime(entry.resets_at),
      );
    case "started_new":
      return text.startedNew(clientNames[entry.client]);
    case "removed":
      return text.removed;
    case "unavailable":
      return unavailable(entry);
    case "checking_payer":
      return text.checkingPayer;
    case "payer_hidden":
      return payerHidden(entry);
    case "payer_silent":
      return text.payerSilent(clientNames[entry.client]);
  }
}

function terminalHref(entry: Session_RestoreEntry): string {
  return `?${new URLSearchParams({
    project: entry.project_id,
    tab: "terminals",
    terminal: entry.terminal_id,
  }).toString()}`;
}

export function RestoreSummary(props: {
  entries: readonly Session_RestoreEntry[];
  dismiss?: () => void;
}) {
  const title = createUniqueId();
  return (
    <section class="restore-summary settings-group" aria-labelledby={title}>
      <h3 id={title}>{text.summary}</h3>
      <p class="muted">{text.summaryCount(countRestores(props.entries))}</p>
      <ul>
        <For each={props.entries}>
          {(entry) => {
            const row = (
              <span class="settings-link-text">
                <span class="settings-link-title">{entry.title}</span>
                <span class="settings-link-hint muted">{outcome(entry)}</span>
              </span>
            );
            return (
              <li>
                <Show
                  when={entry.state !== "removed"}
                  fallback={<div class="restore-summary-static">{row}</div>}
                >
                  <a class="settings-link" href={terminalHref(entry)}>
                    {row}
                    <ChevronRight />
                  </a>
                </Show>
              </li>
            );
          }}
        </For>
      </ul>
      <Show when={props.dismiss}>
        {(dismiss) => (
          <button class="quiet" type="button" onClick={() => dismiss()()}>
            {text.dismissSummary}
          </button>
        )}
      </Show>
    </section>
  );
}

export function CurrentRestoreSummary() {
  const core = useCore();
  return (
    <Show when={core && core.restoreSummary().length > 0 ? core : null}>
      {(actions) => (
        <RestoreSummary
          entries={actions().restoreSummary()}
          dismiss={() =>
            void actions()
              .dismissRestoreSummary()
              .catch(() => undefined)
          }
        />
      )}
    </Show>
  );
}

/** `words`: what the tab knows better than the row, which tells of the opening. */
export function RestoreTabNote(props: {
  entry: Session_RestoreEntry;
  words?: string | undefined;
}) {
  return (
    <div class="restore-tab-note muted" role="status">
      <p>{props.words ?? outcome(props.entry)}</p>
    </div>
  );
}
