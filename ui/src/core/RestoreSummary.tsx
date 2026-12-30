import { For, Show, createUniqueId } from "solid-js";
import type { Session_RestoreEntry } from "../ipc/wire.generated";
import { ChevronRight } from "../shell/icons";
import { language, strings } from "../strings";
import { clientNames } from "../terminal/agents";
import { useControlActions } from "./ApprovalRows";
import { adehqReturns } from "./comes-back";
import { useCore } from "./parts";

const text = strings.windowClose;
export type RestoreCounts = Record<
  "continued" | "interrupted" | "waiting_limit" | "started_new" | "skipped",
  number
> & { limit_unknown?: number };

export function countRestores(
  entries: readonly Session_RestoreEntry[],
): RestoreCounts {
  const counts: Required<RestoreCounts> = {
    continued: 0,
    interrupted: 0,
    waiting_limit: 0,
    limit_unknown: 0,
    started_new: 0,
    skipped: 0,
  };
  for (const { state } of entries) {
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

/** `returns`: adehq starts this agent again by itself. */
export function restoreOutcome(
  entry: Session_RestoreEntry,
  returns = false,
): string {
  const next = restoreResetTime(entry.next_check_at);
  const check = next ? `. ${text.nextCheck(next)}` : "";
  switch (entry.state) {
    case "continued":
      return text.continued;
    case "interrupted":
      return text.interrupted;
    case "waiting_limit":
      return (
        text.waiting(
          entry.account_label,
          restoreResetTime(entry.resets_at),
          !returns && !next,
        ) + check
      );
    case "limit_unknown":
      return text.limitUnknown(entry.account_label, !next) + check;
    case "started_new":
      return text.startedNew(clientNames[entry.client]);
    case "removed":
      return text.removed;
    case "unavailable":
      return text.unavailable;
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
  returns?: (entry: Session_RestoreEntry) => boolean;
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
                <span class="settings-link-hint muted">
                  {restoreOutcome(entry, props.returns?.(entry))}
                </span>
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
  const control = useControlActions();
  return (
    <Show when={core && core.restoreSummary().length > 0 ? core : null}>
      {(actions) => (
        <RestoreSummary
          entries={actions().restoreSummary()}
          returns={(entry) =>
            adehqReturns(
              actions().terminal(entry.terminal_id),
              control()?.recovery(entry.role_id),
            )
          }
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

export function RestoreTabNote(props: { entry: Session_RestoreEntry }) {
  return (
    <p class="restore-tab-note muted" role="status">
      {restoreOutcome(props.entry)}
    </p>
  );
}
