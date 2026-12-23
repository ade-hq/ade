// ADE-413: how a role's hook status (hook-status.ts, adapters.md 6.1) shows:
// one short line in the role's header, one chip beside its name in a roster.
// Only the kinds whose place is `problem` come here.
import {
  For,
  Show,
  createEffect,
  createMemo,
  createSignal,
  createUniqueId,
} from "solid-js";
import { accountSettingsId } from "../accounts/AccountPlanStatus";
import type {
  Common_AccountClient,
  Common_Terminal,
} from "../ipc/wire.generated";
import { followInApp, settingsHref } from "../shell/section-list";
import { strings } from "../strings";
import { clientNames } from "../terminal/agents";
import {
  HOOK_REPORT_BOUND_MS,
  hookStatus,
  type HookStatus,
  type HookStatusKind,
} from "./hook-status";
import "./control.css";

const text = strings.terminal.role.hookStatus;

/** What the person misses, why, and what to do; none for the quiet kinds. */
function problemText(kind: HookStatusKind, client: Common_AccountClient) {
  const name = clientNames[client];
  switch (kind) {
    case "off":
      // Only Claude Code's note always means its settings (hook-status.ts).
      return client === "claude_code" ? text.offInSettings : text.off(name);
    case "too_old":
      return text.tooOld(name);
    case "not_approved":
      return text.notApproved;
    case "not_recognised":
      return text.notRecognised;
    case "reported_unmatched":
      return text.unmatched;
    case "silent":
      return text.silent;
    default:
      return undefined;
  }
}

/** When a role that still waits for its first report becomes `silent`. */
export function hookReportDue(
  status: HookStatus,
  terminal: Common_Terminal,
): number | undefined {
  if (status.kind !== "waiting" || !terminal.agent) return undefined;
  return Date.parse(terminal.agent.state_since) + HOOK_REPORT_BOUND_MS;
}

/**
 * The role was launched without ADE's hooks, so no report can confirm the
 * launch: the hook status names that cause and what to do, and stands in for
 * «Запуск не подтверждён», which could only guess.
 */
export function explainsLaunch(terminal: Common_Terminal): boolean {
  const { kind } = hookStatus({ terminal, now: 0, launchNoticeShown: false });
  return kind === "off" || kind === "too_old";
}

export function HookStatusLine(props: {
  kind: HookStatusKind;
  client: Common_AccountClient;
  accountId?: string;
}) {
  const causesId = createUniqueId();
  const [open, setOpen] = createSignal(false);
  const accountHref = () => {
    const href = settingsHref("accounts");
    return props.accountId
      ? `${href}#${accountSettingsId(props.accountId)}`
      : href;
  };
  return (
    <div class="role-tab-limit hook-status" data-hook-status={props.kind}>
      <p role="status">{problemText(props.kind, props.client)}</p>
      <Show when={props.kind === "not_approved"}>
        <a
          href={accountHref()}
          onClick={(event) => followInApp(event, accountHref())}
        >
          {text.openAccount}
        </a>
      </Show>
      <Show when={props.kind === "silent"}>
        <button
          type="button"
          class="quiet"
          aria-expanded={open() ? "true" : "false"}
          aria-controls={causesId}
          onClick={() => setOpen(!open())}
        >
          {text.causes}
        </button>
        <ul id={causesId} hidden={!open()}>
          <For each={text.causeList(clientNames[props.client])}>
            {(cause) => <li>{cause}</li>}
          </For>
        </ul>
      </Show>
    </div>
  );
}

/** The roster's chip; the whole text is its tooltip and the role's header. */
export function HookStatusChip(props: {
  terminal: Common_Terminal;
  /** This view shows «Запуск не подтверждён» for the role's generation. */
  launchNoticeShown: boolean;
}) {
  const [now, setNow] = createSignal(Date.now());
  const status = createMemo(() =>
    hookStatus({
      terminal: props.terminal,
      now: now(),
      launchNoticeShown: props.launchNoticeShown,
    }),
  );
  createEffect(
    () => {
      const due = hookReportDue(status(), props.terminal);
      return due !== undefined && due > now() ? due : undefined;
    },
    (due) => {
      if (due === undefined) return;
      const timer = setTimeout(
        () => setNow(Date.now()),
        Math.max(0, due - Date.now()),
      );
      return () => clearTimeout(timer);
    },
  );
  return (
    <Show when={status().place === "problem"}>
      <span
        class="hook-status-chip"
        data-hook-status={status().kind}
        title={
          props.terminal.agent &&
          problemText(status().kind, props.terminal.agent.client)
        }
      >
        {status().kind === "not_approved" ? text.chipRequests : text.chipWork}
      </span>
    </Show>
  );
}
