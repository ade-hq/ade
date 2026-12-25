// «ПМ (агент)»: the project's PM from the team session, with its client and
// model (the picker changes it in the session, as «Агенты» does), state and
// account, the way to its dialogue, the team's size with a link to «Агенты»,
// and the agents that hold work up (stopped, stuck, at a limit, no account).
import { For, Show, createSignal, createUniqueId } from "solid-js";
import {
  ChatIcon,
  ChevronDown,
  ChevronRight,
  SparkIcon,
  TerminalIcon,
  UsersIcon,
} from "../shell/icons";
import { ClientMark } from "../clients/ClientMark";
import { teamClientIcon } from "../clients/marks";
import { ModelPicker, demoModelOptions } from "../clients/ModelPicker";
import { ClientName } from "../clients/ClientMark";
import { modelIdAttributes, modelName } from "../clients/model-name";
import {
  createRoleAccount,
  MissingPm,
  rosterTone,
  type CoreProjectRoster,
} from "../core/CoreRoster";
import type { ProjectTerminalActions } from "../core/ProjectTerminals";
import { useRoleRecovery } from "../core/RoleControl";
import { roleModel, rosterModel } from "../core/roster-model";
import { roleStateLabel } from "../core/RoleTabHeader";
import { useNotice } from "../shell/notice";
import { strings } from "../strings";
import { agentStateText, agentTone } from "../team/parts";
import { clientModel, type TeamSession } from "../team/session";
import type { Agent } from "../team/team-source";
import { Card, Empty, NoData, PlaceLink } from "./parts";
import { blockedCounts, projectPm } from "./team-view";

const text = strings.overview.pm;

function PmModel(props: { session: TeamSession; agent: Agent }) {
  const notice = useNotice();
  const panel = createUniqueId();
  const [open, setOpen] = createSignal(false);
  const [model, setModel] = createSignal("");
  const [effort, setEffort] = createSignal("");
  let trigger: HTMLButtonElement | undefined;
  const options = () =>
    demoModelOptions(
      props.agent.client,
      props.session.team.models[props.agent.client],
    );
  const close = () => {
    setOpen(false);
    trigger?.focus();
  };
  return (
    <div class="ov-picker">
      <button
        type="button"
        class="ov-picker-button"
        {...modelIdAttributes(props.agent.model)}
        aria-label={text.modelLabel(clientModel(props.agent))}
        aria-expanded={open() ? "true" : "false"}
        aria-controls={panel}
        ref={(element) => (trigger = element)}
        onClick={() => {
          setModel(props.agent.model);
          setEffort(props.agent.effort ?? "");
          setOpen(!open());
        }}
      >
        <ClientMark client={teamClientIcon[props.agent.client]} />
        <span class="ov-picker-value" title={clientModel(props.agent)}>
          {clientModel(props.agent)}
        </span>
        <ChevronDown />
      </button>
      <Show when={open()}>
        <form
          id={panel}
          class="core-form"
          onKeyDown={(event) => {
            if (event.key === "Escape" && !event.defaultPrevented) close();
          }}
          onSubmit={(event) => {
            event.preventDefault();
            const chosen = model().trim() || options().default_model;
            if (chosen) {
              props.session.setModel(props.agent.id, chosen, effort());
              notice.say(text.modelChanged(modelName(chosen)));
            }
            close();
          }}
        >
          <div class="single-agent-fields">
            <ModelPicker
              options={options()}
              model={model()}
              effort={effort()}
              onModel={setModel}
              onEffort={setEffort}
            />
          </div>
          <div class="core-form-actions">
            <button type="submit" class="primary">
              {strings.team.confirm.model.confirm}
            </button>
            <button type="button" class="quiet" onClick={close}>
              {strings.team.confirm.cancel}
            </button>
          </div>
        </form>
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
        <PmModel session={props.session} agent={props.agent} />
        <p class="ov-pm-state" data-tone={agentTone[props.agent.state]}>
          <span class="state-dot" aria-hidden="true" />
          <span>{agentStateText(props.agent)}</span>
          <span class="ov-pm-account">
            <span translate="no" title={props.agent.account ?? undefined}>
              {props.agent.account === null
                ? strings.team.noAccount
                : strings.team.cards.account(props.agent.account)}
            </span>
          </span>
        </p>
      </div>
      {/* The flags share the action's row when the card lays out in two columns. */}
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

export function CorePmCard(props: {
  roster: CoreProjectRoster;
  onAddPm?: () => void;
  controls: ProjectTerminalActions;
  sandbox?: true;
  teamHref: string;
  onTeam: () => void;
  onTerminal: (id: string, view: "dialogue" | "terminal") => void;
}) {
  const pm = props.roster.pm;
  const terminal = props.roster.pmTerminal;
  const model = () => terminal()?.agent ?? pm();
  const modelLabel = () => {
    const current = model();
    return current ? rosterModel(current) : "";
  };
  const modelTooltip = () => {
    const label = modelLabel();
    const id = roleModel(model());
    return id && !label.includes(id) ? `${label}\n${id}` : label;
  };
  const { account } = createRoleAccount(props.controls, terminal);
  const local = () => {
    const role = terminal()?.agent?.role_id;
    return Boolean(role && props.controls.savedModel(role).local);
  };
  const recovery = useRoleRecovery(() => terminal()?.agent?.role_id);
  return (
    <Card
      area="pm"
      title={text.title}
      qualifier={text.qualifier}
      head={
        <Show
          when={props.roster.count() > 0}
          fallback={<span class="ov-head-note">{strings.page.team.empty}</span>}
        >
          <PlaceLink
            class="ov-link"
            href={props.teamHref}
            onOpen={props.onTeam}
          >
            <UsersIcon />
            {text.team(props.roster.count())}
            <ChevronRight />
          </PlaceLink>
        </Show>
      }
    >
      <Show
        when={pm()}
        fallback={
          <Show
            when={props.roster.missingPm() && props.onAddPm}
            fallback={
              <Empty
                title={strings.page.pm.empty}
                text={props.roster.count() > 0 ? text.noPm : text.noTeam}
              />
            }
          >
            <MissingPm
              busy={props.controls.busy()}
              onAdd={() => props.onAddPm?.()}
            >
              <Empty title={strings.team.roster.missingPm} text="" />
            </MissingPm>
          </Show>
        }
      >
        {(role) => (
          <div
            class="ov-pm-body"
            data-terminal={props.sandbox ? "" : undefined}
          >
            <span class="ov-pm-avatar" aria-hidden="true">
              <SparkIcon />
            </span>
            <div class="ov-pm-text">
              <p class="ov-pm-model">
                <ClientName client={terminal()?.agent?.client ?? role().client}>
                  <span
                    class="ov-picker-value"
                    {...modelIdAttributes(roleModel(model()))}
                  >
                    <span class="ov-picker-label" title={modelTooltip()}>
                      {modelLabel()}
                    </span>
                  </span>
                </ClientName>
              </p>
              <Show
                when={terminal()}
                fallback={
                  <p class="ov-pm-state">{strings.team.roster.live.waiting}</p>
                }
              >
                {(current) => (
                  <p
                    class="ov-pm-state"
                    data-tone={rosterTone(current(), recovery())}
                  >
                    <span class="state-dot" aria-hidden="true" />
                    <span>{roleStateLabel(current(), recovery())}</span>
                    <span class="ov-pm-account">
                      <span translate="no">
                        {local()
                          ? strings.terminal.single.local.source
                          : (account() ?? strings.team.noAccount)}
                      </span>
                    </span>
                  </p>
                )}
              </Show>
            </div>
            <Show when={terminal()}>
              {(current) => (
                <div class="ov-pm-actions">
                  <button
                    type="button"
                    class="ov-button"
                    onClick={() =>
                      props.onTerminal(
                        current().id,
                        props.sandbox ? "terminal" : "dialogue",
                      )
                    }
                  >
                    {props.sandbox ? <TerminalIcon /> : <ChatIcon />}
                    {props.sandbox
                      ? strings.overview.waiting.openTerminal
                      : text.dialog}
                  </button>
                </div>
              )}
            </Show>
          </div>
        )}
      </Show>
    </Card>
  );
}
