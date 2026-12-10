// «Агенты» on the real source: the project's live roles from the core, the
// same terminals the role tabs in «Терминалы» read. The table is the roster's
// (ADE-73); what a team adds (new members, shares, task links) waits for S3.
import { For, Show, createMemo, createUniqueId } from "solid-js";
import { ClientName } from "../clients/ClientMark";
import type { Common_Terminal } from "../ipc/wire.generated";
import { strings } from "../strings";
import { agentShort } from "../team/parts";
import { ChevronRight } from "../team/icons";
import { roleStateLabel } from "./RoleTabHeader";
import type { ProjectTerminalActions } from "./ProjectTerminals";

const text = strings.team;
const role = strings.terminal.role;

/** The roster's short client names, as the team's table has them. */
const teamClient = {
  claude_code: "claude",
  codex: "codex",
  qwen_code: "qwen",
  antigravity: "antigravity",
} as const;

type Tone = "ok" | "warn" | "danger" | "muted";

function tone(terminal: Common_Terminal): Tone {
  if (terminal.state === "lost") return "danger";
  switch (terminal.agent?.state) {
    case "running":
      return "ok";
    case "starting":
    case "waiting_approval":
    case "at_limit":
      return "warn";
    default:
      return "muted";
  }
}

function folder(path: string): string {
  return (
    path
      .split(/[\\/]+/)
      .filter(Boolean)
      .at(-1) ?? path
  );
}

function RoleRow(props: {
  controls: ProjectTerminalActions;
  terminal: Common_Terminal;
  onOpen: (terminalId: string) => void;
}) {
  const nameId = createUniqueId();
  const detailsId = createUniqueId();
  const agent = () => props.terminal.agent!;
  const bound = () =>
    props.terminal.accounts?.find(
      (binding) => binding.client === agent().client,
    )?.account_id;
  // The label the registry gives now. On a disconnect the accounts go away
  // for a moment while the terminal keeps its binding: the row then keeps the
  // last label it showed for that binding, and says the label is unknown
  // (never «нет аккаунта») when it has none to keep.
  let last: { id: string; label: string } | undefined;
  const account = createMemo(() => {
    const id = bound();
    if (!id) return undefined;
    const label = props.controls
      .accounts()
      ?.list()
      .find((item) => item.id === id)?.label;
    if (label) last = { id, label };
    return label ?? (last?.id === id ? last.label : role.unknown);
  });
  return (
    <button
      type="button"
      class="agent-row"
      data-opener={`roster:${props.terminal.id}`}
      data-state={agent().state}
      aria-labelledby={nameId}
      aria-describedby={detailsId}
      onClick={() => props.onOpen(props.terminal.id)}
    >
      <span
        class="agent-mark"
        data-tone={tone(props.terminal)}
        aria-hidden="true"
      >
        {agentShort(props.terminal.title)}
      </span>
      <span id={nameId} class="agent-row-name">
        {props.terminal.title}
      </span>
      <span id={detailsId} class="agent-row-details">
        <span class="agent-row-model">
          <ClientName client={agent().client}>
            {text.clientModel(
              text.clients[teamClient[agent().client]],
              agent().model ?? role.default,
            )}
          </ClientName>
        </span>
        <span
          class="agent-row-account"
          data-missing={bound() ? undefined : ""}
          translate="no"
        >
          {account() ?? text.noAccount}
        </span>
        <span class="agent-row-state">
          <span class="agent-state" data-tone={tone(props.terminal)}>
            <span class="state-dot" aria-hidden="true" />
            <span>{roleStateLabel(props.terminal)}</span>
          </span>
        </span>
        <span class="agent-row-task" translate="no">
          {folder(props.terminal.cwd)}
        </span>
      </span>
      <span class="agent-row-open">
        <ChevronRight />
      </span>
    </button>
  );
}

export function CoreRoster(props: {
  controls: ProjectTerminalActions;
  /** Brings the role's terminal into view. */
  onOpen: (terminalId: string) => void;
}) {
  const titleId = createUniqueId();
  const columns = text.roster.columns;
  const roles = () => props.controls.terminals().filter((item) => item.agent);
  return (
    <section class="team-section" aria-labelledby={titleId}>
      <div class="team-section-head">
        <h3 id={titleId} tabindex="-1" data-view-title>
          {text.roster.title}
        </h3>
        <span class="count">{strings.number(roles().length)}</span>
      </div>
      <Show
        when={roles().length > 0}
        fallback={
          <div class="region-empty">
            <p class="empty-title">{text.roster.live.empty}</p>
            <p class="muted">{text.roster.live.emptyText}</p>
          </div>
        }
      >
        <div class="roster-table" data-live="">
          <div class="roster-columns" aria-hidden="true">
            <span class="roster-column-name">{columns.agent}</span>
            <span>{columns.model}</span>
            <span>{columns.account}</span>
            <span>{columns.state}</span>
            <span>{text.roster.live.folder}</span>
          </div>
          <ul class="roster" aria-label={text.roster.title}>
            <For each={roles()} keyed={(item) => item.id}>
              {(item) => (
                <li class="roster-item">
                  <RoleRow
                    controls={props.controls}
                    terminal={item()}
                    onOpen={props.onOpen}
                  />
                </li>
              )}
            </For>
          </ul>
        </div>
      </Show>
    </section>
  );
}
