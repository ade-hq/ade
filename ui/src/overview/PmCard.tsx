// «ПМ (агент)»: the project's PM from the team session, with its client and
// model (the picker changes it in the session, as «Агенты» does), state and
// account, the way to its dialogue, the team's size with a link to «Агенты»,
// and the agents that hold work up (stopped, stuck, at a limit, no account).
import { For, Show, createSignal, createUniqueId, onSettled } from "solid-js";
import {
  ChatIcon,
  ChevronDown,
  ChevronRight,
  SparkIcon,
  UsersIcon,
} from "../shell/icons";
import { ClientMark } from "../clients/ClientMark";
import { teamClientIcon } from "../clients/marks";
import { useNotice } from "../shell/notice";
import { strings } from "../strings";
import { agentStateText, agentTone } from "../team/parts";
import { clientModel, type TeamSession } from "../team/session";
import type { Agent } from "../team/team-source";
import { Card, NoData, PlaceLink } from "./parts";
import { blockedCounts, projectPm } from "./team-view";

const text = strings.overview.pm;

function ModelPicker(props: { session: TeamSession; agent: Agent }) {
  const notice = useNotice();
  const menuId = createUniqueId();
  const [open, setOpen] = createSignal(false);
  let trigger: HTMLButtonElement | undefined;
  let menu: HTMLDivElement | undefined;
  const models = () => props.session.team.models[props.agent.client];

  const close = () => {
    setOpen(false);
    trigger?.focus();
  };

  const choose = (model: string) => {
    if (model !== props.agent.model) {
      props.session.setModel(props.agent.id, model);
      notice.say(text.modelChanged(model));
    }
    close();
  };

  return (
    <div
      class="ov-picker"
      onFocusOut={(event) => {
        const next = event.relatedTarget;
        if (!(next instanceof Node) || !event.currentTarget.contains(next))
          setOpen(false);
      }}
      onKeyDown={(event) => {
        if (event.key !== "Escape" || !open()) return;
        event.stopPropagation();
        close();
      }}
    >
      <button
        type="button"
        class="ov-picker-button"
        aria-label={text.modelLabel(clientModel(props.agent))}
        aria-expanded={open() ? "true" : "false"}
        aria-controls={menuId}
        ref={(element) => (trigger = element)}
        onClick={() => {
          const opening = !open();
          setOpen(opening);
          if (opening)
            onSettled(() =>
              menu
                ?.querySelector<HTMLElement>('[aria-pressed="true"], button')
                ?.focus(),
            );
        }}
      >
        <ClientMark client={teamClientIcon[props.agent.client]} />
        <span class="ov-picker-value">{clientModel(props.agent)}</span>
        <ChevronDown />
      </button>
      <Show when={open()}>
        <div
          id={menuId}
          class="ov-picker-menu"
          role="group"
          aria-label={text.model}
          ref={(element) => (menu = element)}
        >
          <For each={models()}>
            {(model) => (
              <button
                type="button"
                aria-pressed={model === props.agent.model ? "true" : "false"}
                onClick={() => choose(model)}
              >
                {model}
              </button>
            )}
          </For>
        </div>
      </Show>
    </div>
  );
}

function PmBody(props: {
  session: TeamSession;
  agent: Agent;
  onDialog: () => void;
}) {
  return (
    <div class="ov-pm-body">
      <span class="ov-pm-avatar" aria-hidden="true">
        <SparkIcon />
      </span>
      <div class="ov-pm-text">
        <ModelPicker session={props.session} agent={props.agent} />
        <p class="ov-pm-state" data-tone={agentTone[props.agent.state]}>
          <span class="state-dot" aria-hidden="true" />
          <span>{agentStateText(props.agent)}</span>
          <span
            class="ov-pm-account"
            translate="no"
            title={props.agent.account ?? undefined}
          >
            {props.agent.account === null
              ? strings.team.noAccount
              : strings.team.cards.account(props.agent.account)}
          </span>
        </p>
      </div>
      {/* The flags sit beside «Диалог» on a phone, under the PM when wide. */}
      <div class="ov-pm-actions">
        <button
          type="button"
          class="ov-button"
          onClick={() => props.onDialog()}
        >
          <ChatIcon />
          {text.dialog}
        </button>
        <TeamFlags session={props.session} />
      </div>
    </div>
  );
}

/** Agents that hold work up, by state; nothing when all are moving. */
function TeamFlags(props: { session: TeamSession }) {
  const flags = () => blockedCounts(props.session.team);
  return (
    <Show when={flags().length > 0}>
      <ul class="ov-flags" aria-label={text.flags}>
        <For each={flags()}>
          {(flag) => (
            <li class="ov-flag" data-tone={agentTone[flag.state]}>
              <span class="state-dot" aria-hidden="true" />
              {strings.team.cards.stateCount(
                strings.team.agentState[flag.state],
                flag.count,
              )}
            </li>
          )}
        </For>
      </ul>
    </Show>
  );
}

export function PmCard(props: {
  session: TeamSession | null;
  teamHref: string;
  onTeam: () => void;
  onDialog: (session: TeamSession) => void;
}) {
  return (
    <Card
      area="pm"
      title={text.title}
      qualifier={text.qualifier}
      head={
        <Show
          when={props.session}
          fallback={<span class="ov-head-note">{strings.page.team.empty}</span>}
        >
          {(session) => (
            <PlaceLink
              class="ov-link"
              href={props.teamHref}
              onOpen={props.onTeam}
            >
              <UsersIcon />
              {text.team(session().team.agents.length)}
              <ChevronRight />
            </PlaceLink>
          )}
        </Show>
      }
    >
      <Show
        when={props.session}
        keyed
        fallback={<NoData title={strings.page.pm.empty} text={text.noTeam} />}
      >
        {(session) => (
          <>
            <Show
              when={projectPm(session.team)}
              keyed
              fallback={
                <NoData title={strings.page.pm.empty} text={text.noPm} />
              }
            >
              {(agent) => (
                <PmBody
                  session={session}
                  agent={agent}
                  onDialog={() => props.onDialog(session)}
                />
              )}
            </Show>
            <Show when={!projectPm(session.team)}>
              <TeamFlags session={session} />
            </Show>
          </>
        )}
      </Show>
    </Card>
  );
}
