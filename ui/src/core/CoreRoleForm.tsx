import { Show, createSignal, createUniqueId, onSettled } from "solid-js";
import { createModelOptions, ModelPicker } from "../clients/ModelPicker";
import { ClientMark } from "../clients/ClientMark";
import { newOpId } from "../ipc/client";
import type { Common_AccountClient } from "../ipc/wire.generated";
import { Dropdown } from "../shell/Dropdown";
import { strings } from "../strings";
import { RoleForm } from "../team/RoleForm";
import type { RoleMember } from "../team/roles";
import { clientNames } from "../terminal/agents";
import { ErrorMessage, Progress } from "./parts";
import type { ProjectTerminalActions } from "./ProjectTerminals";

// Match the clients the core can launch as managed roles.
const clients: readonly Common_AccountClient[] = [
  "claude_code",
  "codex",
  "qwen_code",
  "antigravity",
];

export type RoleLaunchDefaults = {
  client: Common_AccountClient;
  model?: string;
  effort?: string;
  account_id?: string;
};

export function canStartRole(client: Common_AccountClient) {
  return clients.includes(client);
}

export function CoreRoleForm(props: {
  controls: ProjectTerminalActions;
  team: readonly RoleMember[];
  defaults?: RoleLaunchDefaults;
  onClose: () => void;
}) {
  const text = strings.terminal.single;
  const title = createUniqueId();
  const clientId = createUniqueId();
  const accountId = createUniqueId();
  const [client, setClient] = createSignal<Common_AccountClient>(
    props.defaults?.client ?? "claude_code",
  );
  const [account, setAccount] = createSignal(props.defaults?.account_id ?? "");
  const [model, setModel] = createSignal(props.defaults?.model ?? "");
  const [effort, setEffort] = createSignal(props.defaults?.effort ?? "");
  const accounts = () =>
    (props.controls.accounts()?.list() ?? []).filter(
      (entry) => entry.client === client(),
    );
  const selectedAccount = () =>
    accounts().find((entry) => entry.id === account())?.id ?? "";
  const busy = () => props.controls.busy();
  const options = createModelOptions(props.controls.accounts, () => ({
    client: client(),
    project_id: props.controls.projectId(),
    account_id: selectedAccount() || undefined,
  }));
  // Keep the key if a start reply is lost and the owner retries this form.
  let key: string | undefined;
  let heading: HTMLHeadingElement | undefined;
  onSettled(() => heading?.focus());

  return (
    <div class="core-role-form">
      <h4 id={title} tabindex="-1" ref={(element) => (heading = element)}>
        {strings.team.roleForm.title}
      </h4>
      <RoleForm
        place="live"
        labelledBy={title}
        team={props.team}
        busy={busy()}
        onCancel={props.onClose}
        onSubmit={({ area, name }) => {
          key ??= `role-${area}-${newOpId()}`;
          const id = selectedAccount();
          const chosenModel = model().trim();
          const chosenEffort = effort();
          props.controls.mutateRole(
            "agent.start",
            {
              project_id: props.controls.projectId(),
              role: { key, title: name },
              client: client(),
              cwd: { kind: "project" },
              ...(id ? { account_id: id } : {}),
              ...(chosenModel ? { model: chosenModel } : {}),
              ...(chosenEffort ? { effort: chosenEffort } : {}),
            },
            () => props.onClose(),
          );
        }}
      >
        <div class="single-agent-fields">
          <div class="single-agent-field">
            <label for={clientId}>{text.client}</label>
            <Dropdown
              id={clientId}
              label={text.client}
              value={client()}
              disabled={busy()}
              options={clients.map((value) => ({
                value,
                label: clientNames[value],
                icon: () => <ClientMark client={value} />,
              }))}
              onChange={(value) => {
                setClient(value);
                setAccount("");
                setModel("");
                setEffort("");
              }}
            />
          </div>
          <div class="single-agent-field">
            <label for={accountId}>{text.account}</label>
            <Dropdown
              id={accountId}
              label={text.account}
              value={selectedAccount()}
              disabled={busy()}
              options={[
                { value: "", label: text.launchOrder },
                ...accounts().map((entry) => ({
                  value: entry.id,
                  label: entry.label,
                })),
              ]}
              onChange={setAccount}
            />
          </div>
          <ModelPicker
            live={options}
            model={model()}
            effort={effort()}
            disabled={busy()}
            onModel={(value) => {
              setModel(value);
              setEffort("");
            }}
            onEffort={setEffort}
          />
        </div>
      </RoleForm>
      <Show when={props.controls.action.running()}>
        <Progress
          action={props.controls.action}
          what={strings.team.roster.live.starting}
        />
      </Show>
      <Show when={props.controls.action.error()}>
        {(error) => <ErrorMessage error={error()} />}
      </Show>
    </div>
  );
}
