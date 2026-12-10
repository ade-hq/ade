import { For, Show, createMemo, createSignal, createUniqueId } from "solid-js";
import type { Common_Terminal } from "../ipc/wire.generated";
import { strings } from "../strings";
import type { ProjectTerminalActions } from "./ProjectTerminals";

const text = strings.terminal.role;
const clients = {
  claude_code: "Claude Code",
  codex: "Codex",
  qwen_code: "Qwen Code",
  antigravity: "Antigravity CLI",
};

export function RoleTabHeader(props: {
  terminal: Common_Terminal;
  controls: ProjectTerminalActions;
  sandbox?: true;
}) {
  const heading = createUniqueId();
  const [settings, setSettings] = createSignal(false);
  const [removing, setRemoving] = createSignal(false);
  const agent = () => props.terminal.agent!;
  const accounts = createMemo(async () => {
    const client = props.controls.client();
    if (props.sandbox || !client?.welcome.features.includes("accounts"))
      return [];
    const result = await client
      .request("account.list", { client: agent().client })
      .catch(() => null);
    return result?.accounts ?? [];
  });
  const currentAccount = () => props.terminal.accounts?.[0]?.account_id;
  const accountLabel = () =>
    accounts().find((account) => account.id === currentAccount())?.label ??
    text.unknown;
  const busyReason = () =>
    !props.controls.client()
      ? text.disconnected
      : props.controls.busy()
        ? text.busy
        : props.terminal.state === "starting"
          ? text.starting
          : undefined;
  const resumeReason = () => {
    const busy = busyReason();
    if (busy) return busy;
    const { session, notes } = agent();
    if (notes.includes("lease_held")) return text.leaseHeld;
    if (session.verification === "pending") return text.pending;
    if (session.verification === "unverified") return text.unverified;
    if (!session.resumable) return text.missing;
  };
  const stopReason = () =>
    busyReason() ??
    (props.terminal.state === "running" ? undefined : text.stopped);
  const target = () => ({
    role_id: agent().role_id,
    expect_generation: props.terminal.generation,
  });
  const relaunch = (session: "new" | "resume") =>
    props.controls.mutateRole("agent.relaunch", { ...target(), session });
  const total = () => {
    if (agent().notes.includes("usage_unreadable")) return text.usageIncomplete;
    const usage = agent().usage;
    return usage
      ? strings.number(
          usage.input_tokens +
            usage.output_tokens +
            usage.cache_read_tokens +
            usage.cache_write_tokens,
        )
      : text.unknown;
  };

  return (
    <section class="role-tab-header" aria-labelledby={heading}>
      <div class="role-tab-title">
        <h5 id={heading}>{props.terminal.title}</h5>
        <span>
          {props.sandbox
            ? strings.core.sandbox.client
            : clients[agent().client]}
        </span>
        <span class="role-tab-state">
          {props.terminal.state === "lost"
            ? text.lost
            : text.state[agent().state]}
        </span>
      </div>
      <dl class="role-tab-facts">
        <Show when={!props.sandbox}>
          <div>
            <dt>{text.account}</dt>
            <dd>{accountLabel()}</dd>
          </div>
        </Show>
        <div>
          <dt>{text.model}</dt>
          <dd>{agent().model ?? text.default}</dd>
        </div>
        <div>
          <dt>{text.effort}</dt>
          <dd>{agent().effort ?? text.default}</dd>
        </div>
        <div>
          <dt>{text.limit}</dt>
          <dd>{agent().limit ? text.limitReached : text.unknown}</dd>
        </div>
        <div>
          <dt>{text.usage}</dt>
          <dd>{total()}</dd>
        </div>
      </dl>
      <div class="role-tab-actions">
        <RoleAction
          label={text.resume}
          reason={resumeReason()}
          run={() => relaunch("resume")}
          primary
        />
        <RoleAction
          label={text.newSession}
          reason={busyReason()}
          run={() => relaunch("new")}
        />
        <Show when={!props.sandbox}>
          <RoleAction
            label={text.restart}
            reason={busyReason()}
            run={() => setSettings(!settings())}
            expanded={settings()}
          />
          <RoleAction label={text.replace} reason={text.replaceUnavailable} />
        </Show>
        <RoleAction
          label={text.stop}
          reason={stopReason()}
          run={() => props.controls.mutateRole("agent.stop", target())}
        />
        <Show when={!props.sandbox}>
          <RoleAction
            label={text.remove}
            reason={busyReason()}
            run={() => setRemoving(!removing())}
            expanded={removing()}
          />
        </Show>
      </div>
      <Show when={settings()}>
        <form
          class="core-form role-tab-settings"
          onSubmit={(event) => {
            event.preventDefault();
            const values = new FormData(event.currentTarget);
            const account = String(values.get("account") ?? "");
            const model = String(values.get("model") ?? "").trim();
            const effort = String(values.get("effort") ?? "").trim();
            props.controls.mutateRole("agent.relaunch", {
              ...target(),
              session: "new",
              account_id: account || undefined,
              model: model || undefined,
              effort: effort || undefined,
            });
            setSettings(false);
          }}
        >
          <label>
            {text.model}
            <input name="model" value={agent().model ?? ""} maxlength={200} />
          </label>
          <label>
            {text.effort}
            <input name="effort" value={agent().effort ?? ""} maxlength={200} />
          </label>
          <Show when={accounts().length > 0}>
            <label>
              {text.account}
              <select name="account">
                <option value="">{text.keepAccount}</option>
                <For each={accounts()}>
                  {(account) => (
                    <option value={account.id}>{account.label}</option>
                  )}
                </For>
              </select>
            </label>
          </Show>
          <button
            type="submit"
            class="primary"
            disabled={Boolean(busyReason())}
          >
            {text.applyRestart}
          </button>
        </form>
      </Show>
      <Show when={removing()}>
        <div class="core-confirm">
          <p>{text.removeConfirm}</p>
          <button
            type="button"
            class="danger"
            disabled={Boolean(busyReason())}
            onClick={() => {
              props.controls.mutateRole("role.remove", {
                role_id: agent().role_id,
              });
              setRemoving(false);
            }}
          >
            {text.remove}
          </button>
          <button
            type="button"
            class="quiet"
            onClick={() => setRemoving(false)}
          >
            {text.cancel}
          </button>
        </div>
      </Show>
    </section>
  );
}

function RoleAction(props: {
  label: string;
  reason?: string;
  run?: () => void;
  primary?: boolean;
  expanded?: boolean;
}) {
  const reason = createUniqueId();
  return (
    <div class="role-tab-action">
      <button
        type="button"
        class={props.primary ? "primary" : "quiet"}
        disabled={Boolean(props.reason)}
        aria-describedby={props.reason ? reason : undefined}
        aria-expanded={
          props.expanded === undefined
            ? undefined
            : props.expanded
              ? "true"
              : "false"
        }
        onClick={props.run}
      >
        {props.label}
      </button>
      <Show when={props.reason}>
        <small id={reason}>{props.reason}</small>
      </Show>
    </div>
  );
}
